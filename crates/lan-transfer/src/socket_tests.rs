//! Run the actual client and Axum listeners on separate Linux loopback addresses.
//! No physical network or credentials are needed. Tokio's current-thread runtime
//! keeps the address exception scoped to this fixture, including spawned servers.
use super::*;
use sharing::Device;
use std::cell::Cell;

thread_local! { pub(super) static FIXTURE: Cell<bool> = const { Cell::new(false) }; }

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        assert!(!lan_ip(Ipv4Addr::new(127, 77, 0, 2)));
        FIXTURE.set(true);
        Self(std::env::temp_dir().join(Uuid::new_v4().simple().to_string()))
    }
    async fn device(&self, id: u8) -> (Session, Device) {
        let ip = Ipv4Addr::new(127, 77, 0, id);
        let name = format!("设备{id}");
        let session = Session::share(self.0.join(&name), ip, name.clone())
            .await
            .unwrap();
        let port = invite_url(&session.url).unwrap().port().unwrap();
        (session, Device { name, ip, port })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        FIXTURE.set(false);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn two_interfaces_pair_exchange_data_revoke_and_repair() {
    let fixture = Fixture::new();
    let (left, a) = fixture.device(2).await;
    let (right, b) = fixture.device(3).await;
    let sender = left.sharing.as_ref().unwrap();
    let receiver = right.sharing.as_ref().unwrap();
    let pin = receiver.pin().await;
    assert!(
        sender
            .connect(a.clone(), pin.clone())
            .await
            .unwrap_err()
            .contains("另一台")
    );
    let mut same_ip = a;
    same_ip.port = if same_ip.port == 51541 { 51542 } else { 51541 };
    assert!(
        sender
            .connect(same_ip, pin.clone())
            .await
            .unwrap_err()
            .contains("IP 相同")
    );
    let mut wrong = pin.clone();
    wrong.replace_range(..1, if pin.starts_with('a') { "b" } else { "a" });
    assert!(
        sender
            .connect(b.clone(), wrong)
            .await
            .unwrap_err()
            .contains("配对码错误")
    );
    assert!(receiver.connections().await.is_empty());
    sender.connect(b.clone(), pin.to_uppercase()).await.unwrap();
    assert_ne!(pin, receiver.pin().await);
    assert!(sender.connect(b.clone(), pin).await.is_err());
    let send = sender.connections().await.pop().unwrap().link;
    let back = receiver.connections().await.pop().unwrap().link;
    assert_eq!(
        sender.screen_key(&send).await.unwrap(),
        receiver.screen_key(&back).await.unwrap()
    );
    sender
        .send_clipboard(&send, "从手机发送".into())
        .await
        .unwrap();
    receiver
        .send_clipboard(&back, "Mac 回复".into())
        .await
        .unwrap();
    assert_eq!(
        sender.received_clipboard().await.as_deref(),
        Some("Mac 回复")
    );
    assert_eq!(
        receiver.received_clipboard().await.as_deref(),
        Some("从手机发送")
    );
    let http = sender.client().unwrap();
    let res = http
        .put(format!("{send}/files/sample.txt"))
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    assert_eq!(history(&fixture.0.join(&b.name)).await.unwrap()[0].bytes, 5);
    receiver.publish_screen(back.clone(), vec![7, 8, 9]).await;
    let frame = http.get(format!("{send}/screen")).send().await.unwrap();
    assert_eq!(frame.status(), 200);
    assert_eq!(frame.bytes().await.unwrap().as_ref(), &[7, 8, 9]);
    sender.disconnect(&send).await.unwrap();
    assert!(receiver.connections().await.is_empty());
    assert_eq!(
        http.get(format!("{send}/session"))
            .send()
            .await
            .unwrap()
            .status(),
        410
    );
    sender.connect(b, receiver.pin().await).await.unwrap();
    assert_ne!(sender.connections().await[0].link, send);
}

#[tokio::test]
async fn three_devices_keep_independent_sessions_and_handle_stopped_listener() {
    let fixture = Fixture::new();
    let (first, _) = fixture.device(2).await;
    let (second, b) = fixture.device(3).await;
    let (third, c) = fixture.device(4).await;
    let hub = first.sharing.as_ref().unwrap();
    hub.connect(b, second.sharing.as_ref().unwrap().pin().await)
        .await
        .unwrap();
    hub.connect(c.clone(), third.sharing.as_ref().unwrap().pin().await)
        .await
        .unwrap();
    let peers = hub.connections().await;
    assert_eq!(peers.len(), 2);
    let target = peers.iter().find(|p| p.name == c.name).unwrap();
    third
        .sharing
        .as_ref()
        .unwrap()
        .disconnect(&third.sharing.as_ref().unwrap().connections().await[0].link)
        .await
        .unwrap();
    assert!(
        hub.send_clipboard(&target.link, "stale".into())
            .await
            .is_err()
    );
    assert_eq!(hub.connections().await.len(), 1);
    drop(third);
    tokio::task::yield_now().await;
    assert!(hub.connect(c, "abcdef123456".into()).await.is_err());
    let other = hub.connections().await[0].link.clone();
    hub.send_clipboard(&other, "在线".into()).await.unwrap();
    assert_eq!(
        second
            .sharing
            .as_ref()
            .unwrap()
            .received_clipboard()
            .await
            .as_deref(),
        Some("在线")
    );
}

// TwinDesk shared/test/inputlane-kvm.js: every click and keystroke must see
// preceding movement exactly once. Here we exercise the real paired HTTP path.
#[tokio::test]
async fn input_requires_independent_consent_and_preserves_order() {
    use crate::input::InputEvent::*;
    let fixture = Fixture::new();
    let (left, _) = fixture.device(2).await;
    let (right, target) = fixture.device(3).await;
    let (third, _) = fixture.device(4).await;
    let sender = left.sharing.as_ref().unwrap();
    let receiver = right.sharing.as_ref().unwrap();
    let other = third.sharing.as_ref().unwrap();
    sender
        .connect(target.clone(), receiver.pin().await)
        .await
        .unwrap();
    let link = &sender.connections().await[0].link;
    let back = &receiver.connections().await[0].link;
    assert!(sender.send_input(link, &[Reset]).await.is_err());
    let mut inbox = receiver.allow_input(back).await.unwrap();
    other
        .connect(target.clone(), receiver.pin().await)
        .await
        .unwrap();
    assert!(
        other
            .send_input(&other.connections().await[0].link, &[Reset])
            .await
            .is_err()
    );
    assert!(
        !other
            .client()
            .unwrap()
            .get(format!("{link}/input"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(receiver.send_input(back, &[Reset]).await.is_err());
    let first = vec![
        Move { dx: 20, dy: 0 },
        Button {
            button: 0,
            down: true,
        },
        Move { dx: 20, dy: 10 },
    ];
    let last = vec![
        Button {
            button: 0,
            down: false,
        },
        Move { dx: -5, dy: 0 },
        Key {
            code: "KeyA".into(),
            down: true,
            mods: None,
            swap: false,
        },
        Reset,
    ];
    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                sender.send_input(link, &first).await.unwrap();
                sender.send_input(link, &last).await.unwrap();
            },
            async {
                for batch in [&first, &last] {
                    let delivery = inbox.recv().await.unwrap();
                    assert_eq!(&delivery.events, batch);
                    delivery.finish(true);
                }
            }
        );
    })
    .await
    .unwrap();
    drop(inbox);
    assert!(sender.send_input(link, &[Reset]).await.is_err());
    let mut renewed = receiver.allow_input(back).await.unwrap();
    sender.disconnect(link).await.unwrap();
    assert!(renewed.recv().await.is_none());
    sender.connect(target, receiver.pin().await).await.unwrap();
    assert!(
        sender
            .send_input(&sender.connections().await[0].link, &[Reset])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn input_rejects_replay_on_current_and_replaced_grants() {
    use crate::input::{InputEvent, seal};
    let fixture = Fixture::new();
    let (left, _) = fixture.device(2).await;
    let (right, target) = fixture.device(3).await;
    let sender = left.sharing.as_ref().unwrap();
    let receiver = right.sharing.as_ref().unwrap();
    sender.connect(target, receiver.pin().await).await.unwrap();
    let link = &sender.connections().await[0].link;
    let back = &receiver.connections().await[0].link;
    let mut inbox = receiver.allow_input(back).await.unwrap();
    let http = sender.client().unwrap();
    let url = format!("{link}/input");
    let challenge = http.get(&url).send().await.unwrap().bytes().await.unwrap();
    let packet = seal(
        &sender.screen_key(link).await.unwrap(),
        link,
        challenge.as_ref().try_into().unwrap(),
        &[InputEvent::Reset],
    )
    .unwrap();
    let replay = || http.put(&url).body(packet.clone()).send();
    let (result, ()) = timeout(Duration::from_secs(3), async {
        tokio::join!(replay(), async {
            inbox.recv().await.unwrap().finish(true);
        })
    })
    .await
    .unwrap();
    assert!(result.unwrap().status().is_success());
    assert!(!replay().await.unwrap().status().is_success());
    drop(inbox);
    let mut next = receiver.allow_input(back).await.unwrap();
    assert!(!replay().await.unwrap().status().is_success());
    assert!(next.try_recv().is_err());
    assert_eq!(
        http.put(&url)
            .body(vec![0; 131072])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
}

#[tokio::test]
async fn web_invitation_exchanges_text_and_files_without_exposing_history() {
    let fixture = Fixture::new();
    let ip = Ipv4Addr::new(127, 77, 0, 2);
    let session = Session::start(fixture.0.clone(), ip).await.unwrap();
    let app = session.web().unwrap();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = &session.url;
    let messages = format!("{url}/messages");
    let page = http.get(url).send().await.unwrap().text().await.unwrap();
    assert!(page.contains("网页分享"));
    assert!(!app.connected().await);
    for kind in ["chat", "clipboard"] {
        app.send(kind, " App 回复\n".into()).await.unwrap();
        let res = http
            .put(&messages)
            .json(&serde_json::json!({"kind":kind,"text":"网页发送"}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
    }
    let feed = http.get(&messages).send().await.unwrap();
    assert_eq!(feed.headers()["cache-control"], "no-store");
    let feed: Vec<serde_json::Value> = feed.json().await.unwrap();
    assert_eq!(feed.len(), 4);
    assert!(app.connected().await);
    assert_eq!(feed[0]["text"], " App 回复\n");
    assert_eq!(feed[0]["from"], "app");
    assert_eq!(feed[2]["kind"], "clipboard");
    let updates = app.messages(3).await;
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].text, "网页发送");
    assert_eq!(updates[0].from, "web");
    assert!(app.send("chat", " ".into()).await.is_err());
    assert!(app.send("clipboard", "a".repeat(65537)).await.is_err());
    for body in [
        serde_json::json!({"kind":"file","text":"fake"}),
        serde_json::json!({"kind":"chat","text":"fake","from":"app"}),
    ] {
        assert!(
            http.put(&messages)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
    }
    assert_eq!(
        http.put(format!("{url}/files/from-web"))
            .body("abc")
            .send()
            .await
            .unwrap()
            .status(),
        201
    );
    let received = history(&fixture.0).await.unwrap().pop().unwrap();
    let uploads = app.messages(4).await;
    assert_eq!(uploads[0].id, received.id);
    assert_eq!(
        http.get(format!("{url}/downloads/{}", received.id))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert!(app.begin("../test", 4).await.is_err());
    let id = app.begin("旅行 1.txt", 4).await.unwrap();
    let download = format!("{url}/downloads/{id}");
    app.append(&id, 0, b"ab").await.unwrap();
    assert_eq!(http.get(&download).send().await.unwrap().status(), 404);
    assert!(app.append(&id, 0, b"cd").await.is_err());
    app.append(&id, 2, b"cd").await.unwrap();
    let files: Vec<serde_json::Value> = http
        .get(format!("{messages}?after=5"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["id"], id);
    assert_eq!(files[0]["bytes"], 4);
    let file = http.get(&download).send().await.unwrap();
    assert!(
        file.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .ends_with("%E6%97%85%E8%A1%8C%201.txt")
    );
    assert_eq!(file.bytes().await.unwrap().as_ref(), b"abcd");
    assert_eq!(history(&fixture.0).await.unwrap().len(), 1);
    let (paired, _) = fixture.device(3).await;
    assert!(paired.web().is_none());
    assert_eq!(
        http.get(format!("{}/messages", paired.url))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        http.get(format!("{url}x/messages"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    session.stop.send(true).unwrap();
    let next = Session::start(fixture.0.clone(), ip).await.unwrap();
    assert!(next.web().unwrap().messages(0).await.is_empty());
    assert_eq!(
        http.get(format!("{}/downloads/{id}", next.url))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}

#[tokio::test]
async fn web_files_expire_with_their_message_or_session() {
    let fixture = Fixture::new();
    let session = Session::start(fixture.0.clone(), Ipv4Addr::new(127, 77, 0, 2))
        .await
        .unwrap();
    let app = session.web().unwrap();
    let empty = app.begin("empty", 0).await.unwrap();
    app.append(&empty, 0, &[]).await.unwrap();
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 1);
    for _ in 0..100 {
        app.send("chat", "消息".into()).await.unwrap();
    }
    assert_eq!(app.messages(0).await.len(), 100);
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 0);
    let id = app.begin("complete", 3).await.unwrap();
    app.append(&id, 0, b"abc").await.unwrap();
    app.begin("unfinished", 12).await.unwrap();
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 2);
    drop(app);
    session.stop.send(true).unwrap();
    assert!(session.web().is_none());
    timeout(Duration::from_secs(2), async {
        while std::fs::read_dir(&fixture.0).unwrap().count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
