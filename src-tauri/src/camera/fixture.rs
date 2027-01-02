//! Exercise RTSP and ONVIF over loopback only. The SPS, PPS and IDR are an original
//! 64x48 solid colour frame encoded with x264 (baseline profile).
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

// Linux routes the entire 127/8 subnet over loopback. A non-default source
// makes dropping the adapter choice observable from the mock camera.
#[cfg(target_os = "linux")]
pub(super) const CLIENT_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
#[cfg(not(target_os = "linux"))]
pub(super) const CLIENT_IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

async fn describe(socket: TcpStream, tool: &str, extra: &str) -> BufReader<TcpStream> {
    let mut socket = BufReader::new(socket);
    let sdp = concat!(
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=Fixture\r\nt=0 0\r\na=control:*\r\n",
        "m=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n",
        "a=fmtp:96 packetization-mode=1;sprop-parameter-sets=Z0LACtkEewEQAAADABAAAAMBSPEiZIA=,aMuDyyA=\r\n",
        "a=control:trackID=1\r\n"
    );
    let sdp = sdp.replace("m=video", &format!("{tool}m=video"));
    let content = format!("Content-Type: application/sdp\r\n{extra}");
    reply(&mut socket, "DESCRIBE", &content, &sdp).await;
    socket
}
async fn handshake(socket: TcpStream, tool: &str, extra: &str) -> BufReader<TcpStream> {
    let mut socket = describe(socket, tool, extra).await;
    for (method, headers, body) in [
        (
            "SETUP",
            "Session: abc\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n",
            "",
        ),
        (
            "PLAY",
            "Session: abc\r\nRTP-Info: url=trackID=1;seq=617;rtptime=9000\r\n",
            "",
        ),
    ] {
        reply(&mut socket, method, headers, body).await;
    }
    socket
}
async fn reply(socket: &mut BufReader<TcpStream>, method: &str, headers: &str, body: &str) {
    let mut request = String::new();
    while !request.ends_with("\r\n\r\n") {
        assert_ne!(socket.read_line(&mut request).await.unwrap(), 0);
    }
    assert!(request.starts_with(method));
    let cseq = request
        .lines()
        .find(|s| s.to_ascii_lowercase().starts_with("cseq:"))
        .unwrap();
    let reply = format!(
        "RTSP/1.0 200 OK\r\n{cseq}\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(reply.as_bytes()).await.unwrap();
}

fn key_packet(sequence: u16, timestamp: u32) -> Vec<u8> {
    let idr = STANDARD
        .decode("ZYiEBLxGKAAJ4ccAARMo4AAnrycnJ111111114A=")
        .unwrap();
    let mut rtp = vec![
        b'$',
        0,
        0,
        12 + idr.len() as u8,
        0x80,
        0xe0,
        0,
        1,
        0,
        0,
        0x23,
        0x28,
        0,
        0,
        0,
        1,
    ];
    rtp.extend(idr);
    rtp[6..8].copy_from_slice(&sequence.to_be_bytes());
    rtp[8..12].copy_from_slice(&timestamp.to_be_bytes());
    rtp
}

pub(super) async fn rtsp_camera(timestamps: &'static [u32]) -> (Url, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
    let camera = tokio::spawn(async move {
        let (socket, peer) = listener.accept().await.unwrap();
        assert_eq!(peer.ip(), CLIENT_IP);
        let mut socket = handshake(socket, "", "").await;
        // Deliberately disagree with the RTP-Info sequence in PLAY.
        for (index, timestamp) in timestamps.iter().enumerate() {
            socket
                .write_all(&key_packet(1 + index as u16, *timestamp))
                .await
                .unwrap();
        }
    });
    (url, camera)
}

#[tokio::test]
async fn rtsp_tcp_produces_a_self_contained_avc_keyframe() {
    let (url, camera) = rtsp_camera(&[9000]).await;
    let packet = timeout(Duration::from_secs(4), async {
        let mut stream = connect(url, CLIENT_IP, None).await.unwrap();
        next_frame(&mut stream, true, &recording::Recorder::default(), "test")
            .await
            .unwrap()
    })
    .await
    .unwrap();
    camera.await.unwrap();
    let offset = 9 + packet[0] as usize;
    assert_eq!(
        std::str::from_utf8(&packet[9..offset])
            .unwrap()
            .to_ascii_lowercase(),
        "avc1.42c00a"
    );
    for kind in [0x67, 0x68, 0x65] {
        assert!(packet[offset..].windows(4).any(|n| n == [0, 0, 1, kind]));
    }
}

#[tokio::test]
async fn onvif_authenticates_but_does_not_follow_a_different_media_host() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let device = Url::parse(&format!(
        "http://{}/onvif/device_service",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let camera = tokio::spawn(async move {
        for challenge in [true, false] {
            let (socket, peer) = listener.accept().await.unwrap();
            assert_eq!(peer.ip(), CLIENT_IP);
            let mut socket = BufReader::new(socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(socket.read_line(&mut request).await.unwrap(), 0);
            }
            let headers = request.to_ascii_lowercase();
            let size: usize = headers
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; size];
            socket.read_exact(&mut body).await.unwrap();
            let body = String::from_utf8(body).unwrap();
            assert!(body.contains("GetCapabilities"));
            assert!(body.contains("PasswordDigest"));
            assert!(!body.contains("viewer-secret"));
            assert!(!headers.contains("viewer-secret"));
            if challenge {
                socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"fixture\", nonce=\"nonce\", qop=\"auth\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await.unwrap();
            } else {
                assert!(headers.contains("authorization: digest "));
                let caps = "<Capabilities><Media><XAddr>http://192.168.8.2/onvif/media</XAddr></Media></Capabilities>";
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{caps}",
                    caps.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        }
    });
    let creds = Credentials {
        username: "viewer".into(),
        password: "viewer-secret".into(),
    };
    let preview = Preview::default();
    let id = preview
        .open(device, Ipv4Addr::LOCALHOST, CLIENT_IP, Some(creds))
        .unwrap();
    let result = timeout(Duration::from_secs(4), preview.frame(&id))
        .await
        .unwrap();
    assert_eq!(result.unwrap_err(), ADDRESS);
    camera.await.unwrap();
}

#[tokio::test]
async fn previews_run_concurrently_and_stop_only_the_requested_camera() {
    timeout(Duration::from_secs(5), async {
        let preview = Preview::default();
        let silent = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", silent.local_addr().unwrap())).unwrap();
        let waiting = preview
            .open(url, Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST, None)
            .unwrap();
        let (_socket, peer) = silent.accept().await.unwrap();
        assert_eq!(peer.ip(), Ipv4Addr::LOCALHOST);
        let wait = preview.frame(&waiting);
        tokio::pin!(wait);
        assert!(timeout(Duration::from_millis(10), &mut wait).await.is_err());

        // A pending read must not block other streams or be cancelled by opening them.
        let (url_a, camera_a) = rtsp_camera(&[9000]).await;
        let (url_b, camera_b) = rtsp_camera(&[9000]).await;
        let a = preview
            .open(url_a, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        let b = preview
            .open(url_b, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        assert_ne!(a, b);
        let first = preview.frame(&a).await.unwrap();
        assert!(!first.is_empty());
        assert!(timeout(Duration::from_millis(10), &mut wait).await.is_err());
        preview.stop(&a).unwrap();
        preview.stop(&a).unwrap();
        assert_eq!(preview.frame(&a).await.unwrap_err(), STOPPED);
        preview.stop(&waiting).unwrap();
        assert_eq!(wait.await.unwrap_err(), STOPPED);
        assert_eq!(preview.frame(&b).await.unwrap(), first);
        preview.stop(&b).unwrap();
        camera_a.await.unwrap();
        camera_b.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_early_stream_failure_is_delivered_and_then_reclaimed() {
    timeout(Duration::from_secs(5), async {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
        let id = preview
            .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        drop(listener.accept().await.unwrap());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(preview.frame(&id).await.unwrap_err().contains("RTSP"));
        while !preview.0.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(preview.frame(&id).await.unwrap_err(), STOPPED);
        preview.stop(&id).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn abandoned_preview_releases_queued_frames_without_a_stop_request() {
    let preview = Preview::default();
    let (url, camera) = rtsp_camera(&[9000]).await;
    let id = preview
        .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
        .unwrap();
    timeout(READER_TIMEOUT + Duration::from_secs(5), async {
        camera.await.unwrap();
        while !preview.0.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(preview.frame(&id).await.unwrap_err(), STOPPED);
}

#[tokio::test]
async fn full_registry_does_not_evict_live_streams_and_stop_frees_a_slot() {
    let preview = Preview::default();
    // A current-thread runtime will not start these tasks until the first await.
    let url = Url::parse("rtsp://127.0.0.1/live").unwrap();
    let open = || preview.open(url.clone(), Ipv4Addr::LOCALHOST, CLIENT_IP, None);
    let ids = (0..MAX_PREVIEWS)
        .map(|_| open().unwrap())
        .collect::<Vec<_>>();
    assert!(open().is_err());
    assert!(
        ids.iter()
            .all(|id| preview.0.lock().unwrap().contains_key(id))
    );
    preview.stop(&ids[0]).unwrap();
    assert!(open().is_ok());
}

#[tokio::test]
async fn stop_releases_camera_slot_on_original_socket_before_next_playback() {
    timeout(Duration::from_secs(5), async {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
        for _ in 0..2 {
            let id = preview
                .open(url.clone(), Ipv4Addr::LOCALHOST, CLIENT_IP, None)
                .unwrap();
            let mut socket = handshake(listener.accept().await.unwrap().0, "", "").await;
            socket.write_all(&key_packet(617, 9000)).await.unwrap();
            assert!(preview.frame(&id).await.is_ok());
            preview.stop(&id).unwrap();
            let mut req = String::new();
            while !req.ends_with("\r\n\r\n") {
                assert_ne!(socket.read_line(&mut req).await.unwrap(), 0);
            }
            assert!(req.starts_with("TEARDOWN "));
            assert!(req.to_ascii_lowercase().contains("session: abc"));
            socket
                .write_all(b"RTSP/1.0 200 OK\r\nCSeq: 4\r\n\r\n")
                .await
                .unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn saturated_preview_still_reports_reception_and_resyncs_on_a_keyframe() {
    timeout(Duration::from_secs(7), async {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
        let id = preview
            .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        let mut socket = handshake(listener.accept().await.unwrap().0, "", "").await;
        // The third packet stalls behind two already queued frames.
        for i in 0..4 {
            socket
                .write_all(&key_packet(617 + i, 9000 + 3600 * u32::from(i)))
                .await
                .unwrap();
        }
        let mut head = [0u8; 4];
        socket.read_exact(&mut head).await.unwrap();
        assert_eq!(&head[..2], b"$\x01");
        let mut rtcp = vec![0; u16::from_be_bytes([head[2], head[3]]) as usize];
        socket.read_exact(&mut rtcp).await.unwrap();
        assert_eq!(rtcp[1], 201); // RTCP Receiver Report
        for _ in 0..2 {
            preview.frame(&id).await.unwrap();
        }
        let mut delta = key_packet(621, 23400);
        delta[16] = 0x41;
        socket.write_all(&delta).await.unwrap();
        socket.write_all(&key_packet(622, 27000)).await.unwrap();
        let frame = preview.frame(&id).await.unwrap();
        assert_ne!(frame[0], 0);
        assert_eq!(i64::from_le_bytes(frame[1..9].try_into().unwrap()), 200000);
        preview.stop(&id).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_duplicate_or_bad_rtp_header_does_not_permanently_end_a_live_feed() {
    timeout(Duration::from_secs(5), async {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
        let id = preview
            .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        let mut socket = handshake(listener.accept().await.unwrap().0, "", "").await;
        socket.write_all(&key_packet(617, 9000)).await.unwrap();
        preview.frame(&id).await.unwrap();
        socket.write_all(&key_packet(617, 9000)).await.unwrap();
        socket.write_all(b"$\x00\x00\x02\x80\xe0").await.unwrap();
        let mut delta = key_packet(619, 16200);
        delta[16] = 0x41;
        socket.write_all(&delta).await.unwrap();
        socket.write_all(&key_packet(620, 19800)).await.unwrap();
        let frame = preview.frame(&id).await.unwrap();
        assert_ne!(frame[0], 0);
        preview.stop(&id).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn terminal_rtsp_failures_are_not_reported_as_transport_errors() {
    for (status, message) in [
        (401, "摄像头拒绝访问"),
        (403, "摄像头拒绝访问"),
        (404, "摄像头视频流地址无效"),
        (410, "摄像头视频流地址无效"),
    ] {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!(
            "rtsp://{}/live?token=secret",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let id = preview
            .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        let mut socket = listener.accept().await.unwrap().0;
        socket.readable().await.unwrap();
        socket
            .write_all(format!("RTSP/1.0 {status} private-detail\r\nCSeq: 1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let err = preview.frame(&id).await.unwrap_err();
        assert!(err.starts_with(message));
        assert!(!err.contains("secret") && !err.contains("private-detail"));
    }
}

#[tokio::test]
async fn old_live555_cannot_redirect_teardown_to_another_endpoint() {
    timeout(Duration::from_secs(5), async {
        let preview = Preview::default();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let other = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = Url::parse(&format!("rtsp://{}/live", listener.local_addr().unwrap())).unwrap();
        let id = preview
            .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
            .unwrap();
        let extra = format!(
            "Content-Base: rtsp://{}/live\r\n",
            other.local_addr().unwrap()
        );
        let tool = "a=tool:LIVE555 Streaming Media v2016.04.07\r\n";
        let mut probe = describe(listener.accept().await.unwrap().0, tool, &extra).await;
        assert_eq!(probe.get_ref().peer_addr().unwrap().ip(), CLIENT_IP);
        assert_eq!(probe.read(&mut [0u8; 1]).await.unwrap(), 0);
        let mut socket = handshake(listener.accept().await.unwrap().0, tool, &extra).await;
        assert_eq!(socket.get_ref().peer_addr().unwrap().ip(), CLIENT_IP);
        socket.write_all(&key_packet(617, 9000)).await.unwrap();
        preview.frame(&id).await.unwrap();
        preview.stop(&id).unwrap();
        assert_eq!(socket.read(&mut [0u8; 1]).await.unwrap(), 0);
        assert!(
            timeout(Duration::from_millis(150), other.accept())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
}
