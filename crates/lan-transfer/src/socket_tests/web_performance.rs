use super::*;

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .local_address(std::net::IpAddr::V4(Ipv4Addr::new(127, 77, 3, 2)))
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap()
}

#[tokio::test]
async fn room_checks_access_even_when_unchanged_and_recovers_a_stale_cursor() {
    let fixture = Fixture::new();
    let (session, _) = fixture.device(3).await;
    let sharing = session.sharing.as_ref().unwrap();
    let room = &sharing.room;
    let http = client();
    let url = format!("http://{}/room/events", sharing.browser_address());
    let read = |after: u64| http.get(&url).header("x-room-after", after);
    assert_eq!(read(0).send().await.unwrap().status(), 401);
    let get = |after| read(after).header("x-room-code", &room.code);
    assert_eq!(get(0).send().await.unwrap().status(), 204);
    for i in 0..101 {
        room.add("A".into(), i.to_string(), None).await.unwrap();
    }
    let res = get(100).send().await.unwrap();
    assert_eq!(res.headers()["x-room-delta"], "1");
    assert_eq!(res.headers()["x-room-revision"], "101");
    assert_eq!(res.json::<Vec<serde_json::Value>>().await.unwrap().len(), 1);
    assert_eq!(get(101).send().await.unwrap().status(), 204);
    for after in [0, 102] {
        let res = get(after).send().await.unwrap();
        assert!(!res.headers().contains_key("x-room-delta"));
        assert_eq!(
            res.json::<Vec<serde_json::Value>>().await.unwrap().len(),
            100
        );
    }
}

// Run with --ignored --nocapture, on both revisions. No external network required.
#[tokio::test]
#[ignore = "loopback benchmark with a synthetic 32 MiB file"]
async fn room_download_and_idle_traffic() {
    let fixture = Fixture::new();
    let (session, _) = fixture.device(3).await;
    let sharing = session.sharing.as_ref().unwrap();
    let room = &sharing.room;
    let http = client();
    let base = format!("http://{}", sharing.browser_address());
    let data: Vec<u8> = (0..32 * 1024 * 1024u32)
        .map(|n| (n.wrapping_mul(1140071481) >> 20) as u8)
        .collect();
    let id = room
        .begin_file(&fixture.0.join("cache"), "sample.dat", data.len() as u64)
        .await
        .unwrap();
    for (i, chunk) in data.chunks(256 * 1024).enumerate() {
        room.append_file(&id, (i * 256 * 1024) as u64, chunk)
            .await
            .unwrap();
    }
    room.finish_file(&id, false).await.unwrap();
    for round in 0..6 {
        let start = std::time::Instant::now();
        let res = http
            .post(format!("{base}/room/download/{id}"))
            .header("origin", &base)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("code={}", room.code))
            .send()
            .await
            .unwrap();
        let bytes = res.bytes().await.unwrap();
        let elapsed = start.elapsed();
        assert!(bytes.as_ref() == data.as_slice());
        println!(
            "round={round} elapsed_ms={:.2}",
            elapsed.as_secs_f64() * 1000.
        );
    }
    for _ in 0..100 {
        room.add("本机".into(), "图".repeat(100), None)
            .await
            .unwrap();
    }
    let mut cursor = None::<String>;
    let mut bytes = 0;
    for _ in 0..40 {
        let mut request = http
            .get(format!("{base}/room/events"))
            .header("x-room-code", &room.code);
        if let Some(after) = cursor {
            request = request.header("x-room-after", after);
        }
        let res = request.send().await.unwrap();
        assert!(res.status().is_success());
        cursor = res
            .headers()
            .get("x-room-revision")
            .map(|v| v.to_str().unwrap().to_owned());
        bytes += res.bytes().await.unwrap().len();
    }
    println!("responses=40 body_bytes={bytes}");
}

#[tokio::test]
async fn wireless_roam_needs_a_live_peer_and_honours_manual_disconnect() {
    let fixture = Fixture::new();
    let (left, _) = fixture.device(2).await;
    let (right, target) = fixture.device(3).await;
    let local = Ipv4Addr::new(127, 77, 4, 4);
    let a = left.sharing.as_ref().unwrap();
    let b = right.sharing.as_ref().unwrap();
    a.set_trust_file(fixture.0.join("left"));
    b.set_trust_file(fixture.0.join("right"));
    assert!(!a.trusted_network(local, &[]).await);
    assert!(approve_auto(a, b, target, true).await);
    let original = a.connections().await[0].link.clone();
    assert!(a.trusted_network(local, &[]).await);
    assert!(b.trusted_network(local, &[]).await);
    assert_eq!(a.connections().await[0].link, original);
    a.disconnect(&original).await.unwrap();
    assert!(!a.trusted_network(local, &[]).await);
    assert!(!b.trusted_network(local, &[]).await);
}

#[tokio::test]
async fn roaming_can_verify_a_restarted_device_but_rejects_a_same_name_impostor() {
    let fixture = Fixture::new();
    let (left, _) = fixture.device(2).await;
    let (right, target) = fixture.device(3).await;
    let a = left.sharing.as_ref().unwrap();
    let b = right.sharing.as_ref().unwrap();
    let local = Ipv4Addr::new(127, 77, 4, 4);
    a.set_trust_file(fixture.0.join("left"));
    b.set_trust_file(fixture.0.join("right"));
    assert!(approve_auto(a, b, target, true).await);
    let (other, hint) = fixture.device(3).await;
    drop(right);
    assert!(!a.trusted_network(local, std::slice::from_ref(&hint)).await);
    other
        .sharing
        .as_ref()
        .unwrap()
        .set_trust_file(fixture.0.join("right"));
    assert!(a.trusted_network(local, &[hint]).await);
}
