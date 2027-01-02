use super::*;
use crate::camera::fixture::{CLIENT_IP, rtsp_camera};
use std::{
    io::{Read, Seek},
    net::Ipv4Addr,
};
use tokio::time::{sleep, timeout};

fn stream(id: &str) -> Selected {
    Selected {
        lease: None,
        id: id.to_owned(),
        name: "前门".into(),
    }
}

fn batch(cache: &tempfile::TempDir) -> Batch {
    Batch::new(
        "AutoBackup/监控/院内".into(),
        cache.path().to_owned(),
        Weak::new(),
    )
}

async fn settled(batch: &Batch) -> Status {
    timeout(Duration::from_secs(5), async {
        loop {
            let s = batch.status();
            if s.active.is_empty() && s.finishing == 0 && s.failed == s.pending {
                return s;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[test]
fn recording_requires_explicit_distinct_sources_and_scoped_paths() {
    assert!(validate(&[], "AutoBackup").is_err());
    assert!(validate(&[stream("a"), stream("a")], "AutoBackup").is_err());
    let streams: Vec<_> = (0..10).map(|i| stream(&i.to_string())).collect();
    assert!(validate(&streams, "AutoBackup").is_err());
    assert!(validate(&streams[..9], "AutoBackup/监控/院内").is_ok());
    for bad in [
        "",
        "/apps/test",
        "a//b",
        "a/../b",
        "a/b?",
        &"长/".repeat(200),
    ] {
        assert!(validate(&[stream("a")], bad).is_err());
    }
    for name in [
        "rtsp://admin:secret@192.168.1.1",
        "摄像头 192.168.1.1",
        "token=abc",
        "../",
    ] {
        assert_eq!(camera_label(name, 2), "镜头2");
    }
}

#[tokio::test]
async fn one_rtsp_stream_previews_and_uploads_minute_and_tail_as_independent_movies() {
    let cache = tempfile::tempdir().unwrap();
    let preview = Preview::default();
    let (url, camera) = rtsp_camera(&[9000, 12600, 5409000, 5412600]).await;
    let id = preview
        .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
        .unwrap();
    let saved = Arc::new(Mutex::new(Vec::new()));
    let output = saved.clone();
    let sink = Target::Local(Arc::new(move |clip| {
        let mut data = Vec::new();
        clip.file.read_to_end(&mut data).unwrap();
        output.lock().unwrap().push((clip.path.clone(), data));
        Ok(())
    }));
    preview
        .1
        .start(vec![stream(&id)], batch(&cache), sink)
        .unwrap();
    let job = preview.1.current().unwrap();
    let mut packet = vec![];
    for _ in 0..4 {
        packet = preview.frame(&id).await.unwrap();
    }
    preview.stop(&id).unwrap();
    camera.await.unwrap();
    let status = settled(&job).await;
    assert_eq!(
        (status.uploaded, status.pending),
        (2, 0),
        "{}",
        status.error
    );
    let idr = &packet[packet
        .windows(5)
        .position(|p| p == [0, 0, 0, 1, 0x65])
        .unwrap()
        + 4..];
    let clips = saved.lock().unwrap();
    assert_ne!(clips[0].0, clips[1].0);
    for (path, movie) in &*clips {
        assert!(path.starts_with("/apps/AutoBackup/监控/院内/camera_"));
        assert!(path.contains("_前门_") && path.ends_with(".mp4"));
        assert_eq!(&movie[4..8], b"ftyp");
        let mdat = movie.windows(4).position(|w| w == b"mdat").unwrap();
        assert!(movie[..mdat].windows(4).any(|w| w == b"avcC"));
        let sample = [(idr.len() as u32).to_be_bytes().as_slice(), idr].concat();
        assert_eq!(&movie[mdat + 4..], sample.repeat(2));
    }
}

#[tokio::test]
async fn failed_upload_keeps_exact_clip_until_retry_and_blocks_session_replacement() {
    let cache = tempfile::tempdir().unwrap();
    let preview = Preview::default();
    let (url, camera) = rtsp_camera(&[9000]).await;
    let id = preview
        .open(url, Ipv4Addr::LOCALHOST, CLIENT_IP, None)
        .unwrap();
    let saved = Arc::new(Mutex::new(Vec::new()));
    let output = saved.clone();
    let sink = Target::Local(Arc::new(move |clip| {
        clip.file.rewind().unwrap();
        let mut data = Vec::new();
        clip.file.read_to_end(&mut data).unwrap();
        let mut out = output.lock().unwrap();
        out.push((clip.path.clone(), data));
        if out.len() == 1 {
            Err("断网".into())
        } else {
            Ok(())
        }
    }));
    preview
        .1
        .start(vec![stream(&id)], batch(&cache), sink.clone())
        .unwrap();
    let job = preview.1.current().unwrap();
    preview.frame(&id).await.unwrap();
    camera.await.unwrap();
    // A disconnected camera closes its recording even without an explicit stop.
    assert!(preview.frame(&id).await.is_err());
    let status = settled(&job).await;
    assert_eq!((status.failed, status.pending), (1, 1));
    assert!(
        preview
            .1
            .start(vec![stream("other")], batch(&cache), sink.clone())
            .is_err()
    );
    job.retry(sink.clone()).unwrap();
    let status = settled(&job).await;
    assert_eq!((status.uploaded, status.failed, status.pending), (1, 0, 0));
    assert!(status.error.is_empty());
    assert!(job.retry(sink).is_err());
    let clips = saved.lock().unwrap();
    assert_eq!(clips[0], clips[1]);
}

#[tokio::test]
async fn ending_before_first_keyframe_creates_no_file_and_reset_stops_all_sources() {
    let cache = tempfile::tempdir().unwrap();
    let preview = Preview::default();
    let sink = Target::Local(Arc::new(|_| panic!("no keyframe")));
    preview
        .1
        .start(vec![stream("a"), stream("b")], batch(&cache), sink)
        .unwrap();
    let job = preview.1.current().unwrap();
    preview.1.end("a");
    assert_eq!(job.status().active, ["b"]);
    preview.1.reset();
    assert!(preview.1.current().is_none());
    assert!(job.cancelled.load(Ordering::Acquire));
    let s = settled(&job).await;
    assert_eq!((s.uploaded, s.pending), (0, 0));
}

#[test]
fn retry_confirms_a_lost_create_response_and_does_not_upload_twice() {
    use std::io::{BufRead, BufReader, Write};
    let cache = tempfile::tempdir().unwrap();
    let mut job = batch(&cache);
    let owner = Arc::new(OAuthApp::new(
        "key",
        "secret",
        "https://example.test/callback",
    ));
    job.owner = Arc::downgrade(&owner);
    let path = format!("/apps/{}/camera_test.mp4", job.folder);
    let mut clip = Clip {
        file: tempfile::tempfile().unwrap(),
        path: path.clone(),
        checkpoint: None,
    };
    clip.file.write_all(b"abcdefg").unwrap();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let client = BaiduClient::with_endpoints(url.clone(), url.clone(), url).unwrap();
    let server = std::thread::spawn(move || {
        let listing = r#"{"errno":0,"list":[]}"#;
        let exists = format!(
            r#"{{"errno":0,"list":[{{"fs_id":1,"isdir":0,"path":"{path}","size":7,"md5":"7ac66c0f148de9519b8bd264312c4d64"}}]}}"#
        );
        for (expected, code, response) in [
            ("method=list", 200, r#"{"errno":-9}"#),
            ("method=list", 200, listing),
            (
                "method=create",
                200,
                r#"{"errno":0,"path":"/apps/AutoBackup/监控/院内","isdir":1}"#,
            ),
            (
                "method=precreate",
                200,
                r#"{"errno":0,"uploadid":"test","block_list":[0]}"#,
            ),
            (
                "method=upload",
                200,
                r#"{"errno":0,"md5":"7ac66c0f148de9519b8bd264312c4d64"}"#,
            ),
            ("method=create", 504, ""),
            ("limit=100", 200, &exists),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = BufReader::new(&mut socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(request.read_line(&mut headers).unwrap(), 0);
            }
            assert!(headers.lines().next().unwrap().contains(expected));
            let size = headers
                .to_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse()
                .unwrap();
            let mut body = vec![0; size];
            request.read_exact(&mut body).unwrap();
            if expected == "method=upload" {
                assert!(body.windows(7).any(|b| b == b"abcdefg"));
            }
            write!(socket,"HTTP/1.1 {code} response\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}", response.len()).unwrap();
        }
    });
    job.prepare(&client, "token").unwrap();
    assert!(
        job.send(&client, "token", &mut clip)
            .unwrap_err()
            .contains("504")
    );
    assert!(clip.checkpoint.is_some());
    job.send(&client, "token", &mut clip).unwrap();
    server.join().unwrap();
    drop(owner);
    assert_eq!(job.send(&client, "token", &mut clip).unwrap_err(), LOGIN);
}

#[tokio::test]
async fn cloud_recording_only_accepts_selected_feeds_in_the_current_batch() {
    let cache = tempfile::tempdir().unwrap();
    let recorder = Recorder::default();
    let output = Arc::new(Mutex::new(Vec::new()));
    let saved = output.clone();
    let sink = Target::Local(Arc::new(move |clip| {
        let mut data = Vec::new();
        clip.file.read_to_end(&mut data).unwrap();
        saved.lock().unwrap().push((clip.path.clone(), data));
        Ok(())
    }));
    let mut mp4 = vec![0; 100];
    mp4[4..8].copy_from_slice(b"ftyp");
    let mut webm = vec![1; 100];
    webm[..4].copy_from_slice(&[0x1a, 0x45, 0xdf, 0xa3]);
    let start = || {
        recorder.start(
            vec![stream("qh-a"), stream("qh-b")],
            batch(&cache),
            sink.clone(),
        )
    };
    let status = start().unwrap();
    assert!(start().is_err());
    let token = &status.ticket;
    assert!(recorder.accepts("qh-a", token));
    assert!(!recorder.accepts("qh-c", token));
    assert!(
        recorder
            .movie("qh-a", token, vec![0; 66].into(), 0)
            .await
            .is_err()
    );
    assert!(
        recorder
            .movie("qh-c", token, mp4.clone().into(), 0)
            .await
            .is_err()
    );
    recorder
        .movie("qh-a", token, mp4.clone().into(), 0)
        .await
        .unwrap();
    recorder.end("qh-a");
    assert_eq!(recorder.current().unwrap().status().active, ["qh-b"]);
    recorder
        .movie("qh-b", token, webm.clone().into(), 0)
        .await
        .unwrap();
    let job = recorder.current().unwrap();
    job.stop();
    assert_eq!(settled(&job).await.uploaded, 2);
    let next = start().unwrap();
    assert_ne!(token, &next.ticket);
    assert!(
        recorder
            .movie("qh-a", token, mp4.clone().into(), 0)
            .await
            .is_err()
    );
    recorder.reset();
    let clips = output.lock().unwrap();
    assert!(
        clips
            .iter()
            .any(|(path, data)| path.ends_with(".mp4") && *data == mp4)
    );
    assert!(
        clips
            .iter()
            .any(|(path, data)| path.ends_with(".webm") && *data == webm)
    );
    assert!(
        clips
            .iter()
            .all(|(path, _)| path.starts_with("/apps/AutoBackup/监控/院内/camera_"))
    );
}
