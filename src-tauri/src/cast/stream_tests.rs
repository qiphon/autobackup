use super::*;

#[test]
fn binary_jpeg_binds_the_cursor_and_preserves_the_legacy_packet() {
    let key = cipher(&[1; 32]);
    let jpeg = [0xff, 0xd8, 0xff, 0x00, 0xfe, 0xff, 0xd9];
    let legacy = seal(&key, STANDARD.encode(jpeg)).unwrap();
    assert_eq!(unpack(&key, legacy.clone(), 0).unwrap(), jpeg);
    assert!(unpack(&key, legacy, 8).is_err());
    let binary = encrypt(&key, jpeg.to_vec(), label(8).as_bytes()).unwrap();
    assert_eq!(unpack(&key, binary.clone(), 8).unwrap(), jpeg);
    assert!(unpack(&key, binary.clone(), 0).is_err());
    assert!(unpack(&key, binary.clone(), 9).is_err());
    assert!(unpack(&cipher(&[2; 32]), binary.clone(), 8).is_err());
    let mut corrupt = binary;
    corrupt[3] ^= 1;
    assert!(unpack(&key, corrupt, 8).is_err());
    let non_jpeg = seal(&key, STANDARD.encode(b"test")).unwrap();
    assert!(unpack(&key, non_jpeg, 0).is_err());
}

#[test]
fn compressed_wire_size_includes_nonce_and_tag() {
    let key = cipher(&[7; 32]);
    for length in [150_000, JPEG_MAX] {
        let mut jpeg = vec![0; length];
        jpeg[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
        let legacy = seal(&key, STANDARD.encode(&jpeg)).unwrap();
        let binary = encrypt(&key, jpeg.clone(), label(1).as_bytes()).unwrap();
        assert_eq!(legacy.len(), length / 3 * 4 + 28);
        assert_eq!(binary.len(), length + 28);
        assert_eq!(unpack(&key, binary, 1).unwrap(), jpeg);
        assert_eq!(unpack(&key, legacy, 0).unwrap(), jpeg);
    }
}

#[tokio::test]
async fn shutdown_cancels_a_pending_read_even_if_the_peer_table_is_alive() {
    let (stop, shutdown) = watch::channel(false);
    let (_connected, peer) = watch::channel(());
    let mut lifetime = CastLifetime { shutdown, peer };
    let pending = lifetime.run(std::future::pending::<Result<(), String>>());
    tokio::pin!(pending);
    assert!(futures_util::poll!(&mut pending).is_pending());
    stop.send(true).unwrap();
    assert_eq!(pending.await.unwrap_err(), "共享已关闭。");
}

#[tokio::test]
async fn a_stopped_snapshot_cannot_start_or_return_a_racing_frame() {
    let (stop, shutdown) = watch::channel(false);
    let (_connected, peer) = watch::channel(());
    let mut lifetime = CastLifetime { shutdown, peer };
    let late = lifetime.run(async {
        stop.send(true).unwrap();
        Ok(42)
    }).await;
    assert!(late.is_err());
    let snapshot = CastLifetime { shutdown: stop.subscribe(), peer: lifetime.peer };
    assert!(snapshot.check().is_err());
}
