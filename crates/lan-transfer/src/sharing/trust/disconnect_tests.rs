use super::*;

fn session(path: &FilePath) -> Arc<Sharing> {
    let sharing = Arc::new(Sharing::new(
        "local".into(),
        format!("http://192.168.1.2:45873/{}", random_token()),
    ));
    sharing.set_trust_file(path.to_owned());
    sharing
}

fn device(port: u16) -> Connection {
    Connection {
        name: "remote".into(),
        link: format!("http://192.168.1.3:{port}/{}", random_token()),
    }
}

#[tokio::test]
async fn late_resume_cannot_reverse_disconnect_even_after_interface_change() {
    for dial in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust");
        let old = session(&path);
        let replacement = session(&path);
        let peer = device(45873);
        let initial = PairingTrust {
            dial,
            secret: "first",
            resumed: None,
        };
        old.remember(peer.clone(), random_token(), [1; 32], false, Some(initial))
            .await
            .unwrap();
        let input = Some(InputPreference::Clipboard);
        old.remember_input(&peer.link, input).await.unwrap();
        let id = old.peers.lock().await[&peer.link].trust_id.clone().unwrap();
        replacement.inherit_paused(&old).await;
        let resume = || {
            Some(PairingTrust {
                dial,
                secret: "second",
                resumed: Some(&id),
            })
        };

        // Queue both commits in a deterministic order on Tokio's FIFO mutex.
        let lock = old.peers.lock().await;
        let disconnect = old.remove_peer(&peer.link);
        let late = old.remember(device(45874), random_token(), [2; 32], false, resume());
        tokio::pin!(disconnect, late);
        assert!(futures_util::poll!(&mut disconnect).is_pending());
        assert!(futures_util::poll!(&mut late).is_pending());
        drop(lock);
        let (done, result) = tokio::join!(disconnect, late);
        done.unwrap();
        assert_eq!(result.unwrap_err(), DISCONNECTED);
        let result = replacement
            .remember(device(45874), random_token(), [2; 32], false, resume())
            .await;
        assert_eq!(result.unwrap_err(), DISCONNECTED);
        for sharing in [&old, &replacement] {
            assert!(sharing.connections().await.is_empty());
            assert!(sharing.input_preferences().await.unwrap().is_empty());
        }
        assert_eq!(enabled(&path).unwrap()[0].port, 45873);

        // Explicitly restarting sharing still restores the saved preference.
        let fresh = session(&path);
        let next = device(45874);
        fresh
            .remember(next.clone(), random_token(), [3; 32], false, resume())
            .await
            .unwrap();
        assert_eq!(fresh.input_preferences().await.unwrap()[&next.link], input);
    }
}
