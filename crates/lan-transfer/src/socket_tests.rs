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
