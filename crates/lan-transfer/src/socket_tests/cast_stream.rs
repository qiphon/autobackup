use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn screen_negotiates_binary_skips_duplicates_and_stops_waiting_on_revocation() {
    let fixture = Fixture::new();
    let (left, _) = fixture.device(2).await;
    let (right, device) = fixture.device(3).await;
    let viewer = left.sharing.as_ref().unwrap();
    let sender = right.sharing.as_ref().unwrap();
    viewer.connect(device, sender.pin().await).await.unwrap();
    let target = sender.connections().await.pop().unwrap().link;
    let source = viewer.connections().await.pop().unwrap().link;
    let client = viewer.client().unwrap();
    let get = || client.get(format!("{source}/screen"));
    let next = |after: u64| {
        get()
            .header("x-cast-format", "jpeg-v1")
            .header("x-cast-after", after)
            .send()
    };

    // The viewer can also read an old server that ignores its format request.
    sender.publish_screen(target.clone(), vec![1]).await;
    let old = next(0).await.unwrap();
    assert!(!old.headers().contains_key("x-cast-seq"));
    assert_eq!(old.bytes().await.unwrap().as_ref(), &[1]);

    let conversions = Arc::new(AtomicUsize::new(0));
    let counted = conversions.clone();
    sender
        .publish_jpeg(target.clone(), 2, vec![2], move || {
            counted.fetch_add(1, Ordering::Relaxed);
            Ok(vec![3])
        })
        .await;
    let frame = next(0).await.unwrap();
    assert_eq!(frame.headers()["x-cast-seq"], "2");
    assert_eq!(frame.bytes().await.unwrap().as_ref(), &[2]);
    assert_eq!(conversions.load(Ordering::Relaxed), 0);
    for _ in 0..2 {
        assert_eq!(
            get().send().await.unwrap().bytes().await.unwrap().as_ref(),
            &[3]
        );
    }
    assert_eq!(conversions.load(Ordering::Relaxed), 1);

    let pending = next(2);
    tokio::pin!(pending);
    let short = Duration::from_millis(20);
    assert!(timeout(short, &mut pending).await.is_err());
    sender.screen_pulse(&target).await;
    assert!(timeout(short, &mut pending).await.is_err());
    sender
        .publish_jpeg(target.clone(), 3, vec![3], || unreachable!())
        .await;
    assert_eq!(pending.await.unwrap().headers()["x-cast-seq"], "3");

    // A slow reader cannot accumulate a backlog.
    for seq in 4..=5 {
        sender
            .publish_jpeg(target.clone(), seq, vec![seq as u8], || unreachable!())
            .await;
    }
    let latest = next(3).await.unwrap();
    assert_eq!(latest.headers()["x-cast-seq"], "5");
    assert_eq!(latest.bytes().await.unwrap().as_ref(), &[5]);

    let idle = next(5).await.unwrap();
    assert_eq!(idle.status(), 204);
    assert_eq!(idle.headers()["x-cast-seq"], "5");
    assert!(
        idle.headers()["x-cast-age-ms"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 800
    );
    assert!(idle.bytes().await.unwrap().is_empty());
    sender.note_input();
    assert!(sender.screen_pulse(&target).await >= 2);

    let pending = next(5);
    tokio::pin!(pending);
    assert!(timeout(short, &mut pending).await.is_err());
    sender.clear_screen().await;
    assert_eq!(pending.await.unwrap().status(), 404);

    sender
        .publish_jpeg(target.clone(), 6, vec![6], || unreachable!())
        .await;
    let pending = next(6);
    tokio::pin!(pending);
    assert!(timeout(short, &mut pending).await.is_err());
    sender.disconnect(&target).await.unwrap();
    let denied = timeout(Duration::from_millis(500), pending)
        .await
        .unwrap()
        .unwrap();
    assert!(!denied.status().is_success());
}

#[tokio::test]
async fn browser_binary_and_legacy_frames_share_a_cursor_but_pulses_do_not_advance_it() {
    let fixture = Fixture::new();
    let (server, _) = fixture.device(3).await;
    let sharing = server.sharing.as_ref().unwrap();
    let room = &sharing.room;
    let http = reqwest::Client::builder()
        .no_proxy()
        .local_address(std::net::IpAddr::V4(Ipv4Addr::new(127, 77, 4, 2)))
        .build()
        .unwrap();
    let url = format!("http://{}/room/cast", sharing.browser_address());
    let ticket = http
        .post(&url)
        .header("x-room-code", &room.code)
        .header("accept", "application/json")
        .send()
        .await
        .unwrap()
        .json::<String>()
        .await
        .unwrap();
    let put = || http.put(&url).header("x-cast-key", &ticket);
    let jpeg = |body| put().header("content-type", "image/jpeg").body(body).send();
    assert_eq!(jpeg(vec![0xff]).await.unwrap().status(), 400);
    assert_eq!(
        jpeg(vec![0xff, 0xd8, 0xff, 0, 0, 0])
            .await
            .unwrap()
            .status(),
        204
    );
    let (seq, frame) = room.next_cast(false, None).await.unwrap();
    assert_eq!(frame.as_deref(), Some("/9j/AAAA"));
    let pending = room.next_cast(false, Some(seq));
    tokio::pin!(pending);
    let short = Duration::from_millis(20);
    assert!(timeout(short, &mut pending).await.is_err());
    assert_eq!(
        put()
            .header("x-cast-pulse", "1")
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(put().body("/9j/AAAA").send().await.unwrap().status(), 204);
    assert!(timeout(short, &mut pending).await.is_err());
    assert_eq!(put().body("/9j/BBBB").send().await.unwrap().status(), 204);
    let (next, image) = pending.await.unwrap();
    assert!(next > seq);
    assert_eq!(image.as_deref(), Some("/9j/BBBB"));
    let pending = room.next_cast(false, Some(next));
    tokio::pin!(pending);
    assert!(timeout(short, &mut pending).await.is_err());
    assert!(room.next_cast(true, None).await.is_none());
    assert!(pending.await.is_none());
    assert_eq!(
        put()
            .header("x-cast-pulse", "1")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
}
