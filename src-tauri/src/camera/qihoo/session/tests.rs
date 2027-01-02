//! Exercise cold starts and logout without a real provider or OS keychain.
use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct Fixture {
    stored: Mutex<Option<String>>,
    writes: AtomicUsize,
    reads: AtomicUsize,
    requests: AtomicUsize,
    failure: Mutex<Option<web::ListError>>,
    locked: AtomicBool,
    write_error: AtomicBool,
}

impl Provider for Fixture {
    async fn login(&self) -> Result<String, String> {
        Ok("Q=fake-cookie; unneeded=drop; T=test".into())
    }
    async fn read(&self) -> Result<Option<String>, String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        if self.locked.load(Ordering::Relaxed) {
            return Err("private keychain details".into());
        }
        Ok(self.stored.lock().unwrap().clone())
    }
    async fn write(&self, cookie: Option<&str>) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        if self.write_error.load(Ordering::Relaxed) {
            return Err("private storage details".into());
        }
        *self.stored.lock().unwrap() = cookie.map(str::to_owned);
        Ok(())
    }
    async fn devices(&self, cookie: &str) -> Result<Vec<Device>, web::ListError> {
        assert_eq!(cookie, "Q=fake-cookie; T=test");
        self.requests.fetch_add(1, Ordering::Relaxed);
        tokio::task::yield_now().await;
        if let Some(error) = *self.failure.lock().unwrap() {
            return Err(error);
        }
        Ok(vec![Device {
            id: "opaque".into(),
            name: "门口".into(),
            model: "D816".into(),
            sn: "private-serial".into(),
            offline: false,
            ptz: false,
            product: None,
        }])
    }
}

impl Fixture {
    async fn run(&self, account: &Account, action: &str) -> Summary {
        let result = account
            .update(self, &Recorder::default(), action, None, None)
            .await
            .unwrap();
        let json = serde_json::to_string(&result).unwrap();
        assert!(!json.contains("private") && !json.contains("cookie") && !json.contains("T=test"));
        result
    }
}

#[tokio::test]
async fn verified_sign_in_survives_restart_and_logout_survives_the_next_restart() {
    let provider = Fixture::default();
    let app = Account::default();
    assert!(!provider.run(&app, "status").await.connected);
    assert_eq!(provider.requests.load(Ordering::Relaxed), 0);
    let login = provider.run(&app, "login").await;
    assert!(login.connected && login.remembered);
    assert_eq!(
        provider.stored.lock().unwrap().as_deref(),
        Some("Q=fake-cookie; T=test")
    );
    drop(app);

    let app = Account::default();
    let (a, b) = tokio::join!(provider.run(&app, "status"), provider.run(&app, "status"));
    for status in [a, b] {
        assert!(status.connected && status.remembered && !status.authorized);
        assert_eq!(status.devices[0].model, "D816");
    }
    assert_eq!(provider.requests.load(Ordering::Relaxed), 2);
    assert_eq!(provider.writes.load(Ordering::Relaxed), 1);
    assert!(!provider.run(&app, "logout").await.connected);
    assert!(provider.stored.lock().unwrap().is_none());
    assert!(app.current.lock().unwrap().cookie.is_empty());
    assert!(!provider.run(&Account::default(), "status").await.connected);
}

#[tokio::test]
async fn temporary_failures_can_retry_without_losing_the_verified_session() {
    let provider = Fixture::default();
    provider.run(&Account::default(), "login").await;
    let app = Account::default();
    provider.locked.store(true, Ordering::Relaxed);
    assert!(provider.run(&app, "status").await.restore_pending);
    provider.locked.store(false, Ordering::Relaxed);
    for error in [web::ListError::Network, web::ListError::Invalid] {
        *provider.failure.lock().unwrap() = Some(error);
        let pending = provider.run(&app, "status").await;
        assert!(pending.restore_pending && pending.remembered && !pending.connected);
        assert!(pending.devices.is_empty());
        assert!(app.current.lock().unwrap().cookie.is_empty());
        assert!(provider.stored.lock().unwrap().is_some());
    }
    *provider.failure.lock().unwrap() = None;
    assert!(provider.run(&app, "status").await.connected);
}

#[tokio::test]
async fn an_expired_session_is_removed_on_both_restore_and_refresh() {
    for action in ["status", "refresh"] {
        let provider = Fixture::default();
        let mut app = Account::default();
        provider.run(&app, "login").await;
        if action == "status" {
            app = Account::default();
        }
        *provider.failure.lock().unwrap() = Some(web::ListError::Expired);
        let status = provider.run(&app, action).await;
        assert!(!status.connected && !status.remembered && !status.restore_pending);
        assert!(status.session_notice.contains("重新登录"));
        assert!(provider.stored.lock().unwrap().is_none());
        assert!(app.current.lock().unwrap().cookie.is_empty());
    }
}

#[tokio::test]
async fn an_unverified_login_is_not_saved_and_storage_failure_is_explicit() {
    let provider = Fixture::default();
    let app = Account::default();
    *provider.failure.lock().unwrap() = Some(web::ListError::Invalid);
    assert!(
        app.update(&provider, &Recorder::default(), "login", None, None)
            .await
            .is_err()
    );
    assert_eq!(provider.writes.load(Ordering::Relaxed), 0);
    *provider.failure.lock().unwrap() = None;
    provider.write_error.store(true, Ordering::Relaxed);
    let login = provider.run(&app, "login").await;
    assert!(login.connected && !login.remembered && !login.session_notice.is_empty());
    assert!(provider.stored.lock().unwrap().is_none());
}

#[tokio::test]
async fn failed_logout_never_reopens_the_old_session_and_can_be_retried() {
    let provider = Fixture::default();
    let app = Account::default();
    provider.run(&app, "login").await;
    provider.write_error.store(true, Ordering::Relaxed);
    assert!(provider.run(&app, "logout").await.clear_pending);
    let status = provider.run(&app, "status").await;
    assert!(status.clear_pending && status.restore_pending && !status.connected);
    assert_eq!(provider.requests.load(Ordering::Relaxed), 1);
    provider.write_error.store(false, Ordering::Relaxed);
    assert!(!provider.run(&app, "logout").await.clear_pending);
    assert!(provider.stored.lock().unwrap().is_none());
}

#[tokio::test]
async fn a_logout_during_a_cold_start_cannot_leave_the_account_reconnected() {
    let provider = Fixture::default();
    provider.run(&Account::default(), "login").await;
    let app = Account::default();
    // The fixture yields while requesting the camera list. Queue logout
    // while status is in flight, then revisit and simulate a second restart.
    let (status, logout) =
        tokio::join!(biased; provider.run(&app,"status"), provider.run(&app,"logout"));
    assert!(status.connected);
    assert!(!logout.connected);
    assert!(!provider.run(&app, "status").await.connected);
    assert!(!provider.run(&Account::default(), "status").await.connected);
    assert_eq!(provider.requests.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn a_malformed_saved_login_never_reaches_the_provider() {
    let provider = Fixture::default();
    *provider.stored.lock().unwrap() = Some("sid=private; not-login=bad".into());
    let status = provider.run(&Account::default(), "status").await;
    assert!(!status.connected && !status.restore_pending);
    assert_eq!(provider.requests.load(Ordering::Relaxed), 0);
    assert!(provider.stored.lock().unwrap().is_none());
}
