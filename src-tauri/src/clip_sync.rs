use crate::{
    cast::{cipher, open, seal},
    lan_sharing::shared,
};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{Manager, State, WebviewWindow};
use tokio::sync::watch;

#[derive(Default)]
pub struct Session(Mutex<Option<watch::Sender<Instant>>>);

const LEASE_TIMEOUT: Duration = Duration::from_secs(2);

struct Lease {
    renewed: watch::Receiver<Instant>,
    lifetime: watch::Receiver<()>,
}

impl Lease {
    // Only the latest heartbeat matters. Dropping the sender revokes the lease
    // even if a slow request prevented the worker from observing renewals.
    fn active(&self) -> bool {
        matches!(self.lifetime.has_changed(), Ok(false))
            && self.renewed.has_changed().is_ok()
            && self.renewed.borrow().elapsed() < LEASE_TIMEOUT
    }
}

fn valid(text: &str) -> bool {
    !text.is_empty() && text.len() <= 65536 && !text.contains('\0')
}

fn read(board: &mut arboard::Clipboard) -> Result<String, ()> {
    match board.get_text() {
        Ok(s) if valid(&s) => Ok(s),
        Ok(_) | Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
        Err(_) => Err(()),
    }
}

async fn send(
    client: &reqwest::Client,
    link: &str,
    key: &ring::aead::LessSafeKey,
    text: &str,
    lease: &Lease,
) -> Result<(), ()> {
    let request = || {
        client
            .post(format!("{link}/clips"))
            .timeout(Duration::from_millis(900))
    };
    let mut response = request()
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?;
    let mut nonce = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if nonce.len() + chunk.len() > 36 {
            return Err(());
        }
        nonce.extend_from_slice(&chunk);
    }
    let challenge = String::from_utf8(nonce).map_err(|_| ())?;
    if challenge.len() != 36 || uuid::Uuid::parse_str(&challenge).is_err() {
        return Err(());
    }
    let data = seal(key, challenge + text).map_err(|_| ())?;
    if !lease.active() {
        return Err(());
    }
    request()
        .body(data)
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?;
    Ok(())
}

#[tauri::command]
pub async fn clip_start(
    window: WebviewWindow,
    state: State<'_, Session>,
    link: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("仅主窗口可共享剪贴板".into());
    }
    let sharing = shared(window.app_handle()).await?;
    let (_, lifetime) = sharing.watch_connection(&link).await.ok_or("设备已断开")?;
    let secret = sharing.screen_key(&link).await?;
    let hmac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret);
    let tag = ring::hmac::sign(&hmac, b"AutoBackup/clipboard/v1");
    let key = cipher(tag.as_ref().try_into().expect("SHA256 length"));
    let client = sharing.client()?;
    let mut inbox = sharing.allow_clips(link.clone()).await;
    let (tx, renewed) = watch::channel(Instant::now());
    let lease = Lease { renewed, lifetime };
    *state.0.lock().map_err(|_| "剪贴板不可用")? = Some(tx);
    std::thread::spawn(move || {
        let Ok(mut board) = arboard::Clipboard::new() else {
            return;
        };
        if !lease.active() {
            return;
        }
        // Baseline only. Never publish the contents present at opt-in.
        let Ok(mut previous) = read(&mut board) else {
            return;
        };
        let mut baseline_needed = false;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if !lease.active() || inbox.is_closed() {
                break;
            }
            // Drain and authenticate incoming frames even while the Windows
            // desktop is unavailable. Never buffer text for later injection.
            let available = crate::input_desktop::available();
            if !available {
                baseline_needed = true;
            }
            if let Ok(message) = inbox.try_recv() {
                let Ok(frame) = open(&key, &mut message.body.to_vec()) else {
                    break;
                };
                let Some(text) = frame.strip_prefix(&message.challenge).filter(|s| valid(s)) else {
                    break;
                };
                if !available {
                    continue;
                }
                if !lease.active() {
                    break;
                }
                if board.set_text(text.to_owned()).is_err() {
                    if cfg!(windows) {
                        baseline_needed = true;
                        continue;
                    }
                    break;
                }
                // Read back native line endings before publishing local changes.
                baseline_needed = true;
            }
            if !available {
                continue;
            }
            let Ok(local) = read(&mut board) else {
                continue;
            };
            if baseline_needed {
                baseline_needed = false;
                previous = local;
                continue;
            }
            if local != previous {
                previous = local;
                if valid(&previous)
                    && tauri::async_runtime::block_on(send(&client, &link, &key, &previous, &lease))
                        .is_err()
                {
                    break;
                }
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn clip_lease(window: WebviewWindow, stop: bool) -> bool {
    let renewed = renew(&window, &window.state::<Session>(), stop);
    // Pace renewals here so a background WebView's throttled JS timers
    // cannot consume the two-second lease on either desktop.
    #[cfg(any(windows, target_os = "macos"))]
    if renewed {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    renewed
}

fn renew(window: &WebviewWindow, state: &Session, stop: bool) -> bool {
    if window.label() != "main" {
        return false;
    }
    let Ok(mut slot) = state.0.lock() else {
        return false;
    };
    if stop {
        slot.take();
        return false;
    }
    slot.as_ref().is_some_and(|tx| {
        let expired = tx.borrow().elapsed() >= LEASE_TIMEOUT;
        !expired && tx.send(Instant::now()).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revocation_wins_even_with_unread_heartbeats() {
        let (connection, lifetime) = watch::channel(());
        let (tx, renewed) = watch::channel(Instant::now());
        let lease = Lease { renewed, lifetime };
        assert!(lease.active());
        tx.send(Instant::now()).unwrap();
        tx.send(Instant::now()).unwrap();
        drop(tx);
        assert!(!lease.active());

        let (tx, renewed) = watch::channel(Instant::now() - LEASE_TIMEOUT);
        let next = Lease {
            renewed,
            lifetime: connection.subscribe(),
        };
        assert!(!next.active());
        tx.send(Instant::now()).unwrap();
        assert!(next.active());
        drop(connection);
        assert!(!next.active());
        assert!(!lease.active());
    }

    #[test]
    fn limit_is_in_bytes() {
        assert!(valid(&"a".repeat(65536)));
        assert!(!valid(&"文".repeat(22000)));
        assert!(!valid(""));
        assert!(!valid("a\0b"));
    }
}
