//! One latest frame per sender. Long polls hold neither a frame nor a file transfer slot.
use super::*;
use axum::{
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use std::sync::OnceLock;
use tokio::sync::watch;

const ENDED: HttpError = (StatusCode::NOT_FOUND, "未投屏");
const LEASE: Duration = Duration::from_secs(3);
const WAIT: Duration = Duration::from_millis(900);

type LegacyEncoder = Box<dyn Fn() -> Result<Vec<u8>, String> + Send + Sync>;

struct Frame {
    seq: u64,
    created: Instant,
    packet: Bytes,
    // Old readers need encrypted Base64. Generate it only on the first old read.
    encode: Option<LegacyEncoder>,
    legacy: OnceLock<Result<Bytes, String>>,
}

impl Frame {
    fn body(&self, binary: bool) -> Result<Bytes, HttpError> {
        if !binary && let Some(encode) = &self.encode {
            return self
                .legacy
                .get_or_init(|| encode().map(Bytes::from))
                .as_ref()
                .cloned()
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "画面加密失败"));
        }
        Ok(self.packet.clone())
    }
}

#[derive(Default)]
struct Rate {
    pressure: u8,
    skipped: u8,
    healthy: u8,
}

impl Rate {
    fn delivered(&mut self, after: u64, seq: u64) {
        if after == 0 || seq <= after {
            return;
        }
        if seq - after > 1 {
            self.healthy = 0;
            // Three consecutive misses, or sustained alternating misses, lower
            // the quality. Occasional scheduling jitter decays on good reads.
            self.skipped += 2;
            if self.skipped >= 6 {
                self.pressure = (self.pressure + 1).min(3);
                self.skipped = 0;
            }
        } else {
            self.skipped = self.skipped.saturating_sub(1);
            self.healthy += 1;
            if self.healthy >= 24 {
                self.pressure = self.pressure.saturating_sub(1);
                self.healthy = 0;
            }
        }
    }
}

struct Stream {
    link: String,
    alive: Instant,
    frame: Arc<Frame>,
    rate: Rate,
}

#[derive(Default)]
pub(super) struct Screen {
    stream: Mutex<Option<Stream>>,
    changed: watch::Sender<()>,
}

impl Sharing {
    // Opaque pre-encrypted packets use the unversioned protocol.
    pub async fn publish_screen(&self, link: String, encrypted: Vec<u8>) {
        self.set_screen(link, 0, encrypted, None).await;
    }

    pub async fn publish_jpeg(
        &self,
        link: String,
        seq: u64,
        encrypted: Vec<u8>,
        legacy: impl Fn() -> Result<Vec<u8>, String> + Send + Sync + 'static,
    ) -> u8 {
        self.set_screen(link, seq, encrypted, Some(Box::new(legacy)))
            .await
    }

    async fn set_screen(
        &self,
        link: String,
        seq: u64,
        encrypted: Vec<u8>,
        encode: Option<LegacyEncoder>,
    ) -> u8 {
        let mut slot = self.screen.stream.lock().await;
        let rate = slot
            .take()
            .filter(|s| s.link == link)
            .map(|s| s.rate)
            .unwrap_or_default();
        let pressure = rate.pressure.max(if self.interactive() { 2 } else { 0 });
        let now = Instant::now();
        *slot = Some(Stream {
            link,
            alive: now,
            rate,
            frame: Arc::new(Frame {
                seq,
                created: now,
                packet: encrypted.into(),
                encode,
                legacy: OnceLock::new(),
            }),
        });
        self.screen.changed.send_replace(());
        pressure
    }

    pub async fn screen_pulse(&self, link: &str) -> u8 {
        let mut slot = self.screen.stream.lock().await;
        let pressure = if self.interactive() { 2 } else { 0 };
        if let Some(stream) = slot.as_mut().filter(|s| s.link == link) {
            stream.alive = Instant::now();
            return pressure.max(stream.rate.pressure);
        }
        pressure
    }

    pub async fn clear_screen(&self) {
        self.screen.stream.lock().await.take();
        self.screen.changed.send_replace(());
    }
}

pub(crate) async fn serve(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, HttpError> {
    let sharing = receiver.sharing.as_ref().ok_or(ENDED)?;
    let link = sharing.granted_link(&token).await?;
    if !matches!(invite_url(&link).and_then(|url| url.host_str().map(str::to_owned)), Some(ip) if ip == source.ip().to_string())
    {
        return Err(ENDED);
    }
    let wants_binary = headers.get("x-cast-format").is_some_and(|v| v == "jpeg-v1");
    let after = headers
        .get("x-cast-after")
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
        .unwrap_or(0);
    let mut changed = sharing.screen.changed.subscribe();
    let mut waited = false;
    loop {
        crate::authorized(&receiver, &receiver.token)?;
        let mut slot = sharing.screen.stream.lock().await;
        let stream = slot
            .as_mut()
            .filter(|s| s.link == link && s.alive.elapsed() < LEASE)
            .ok_or(ENDED)?;
        let binary = wants_binary && stream.frame.encode.is_some();
        let unchanged = binary && after == stream.frame.seq;
        if unchanged && !waited && sharing.screen.changed.receiver_count() <= 8 {
            drop(slot);
            let (_, mut connection) = sharing.watch_connection(&link).await.ok_or(ENDED)?;
            let mut shutdown = receiver.stop.clone();
            tokio::select! {
                _ = shutdown.wait_for(|value| *value) => return Err(ENDED),
                _ = connection.changed() => return Err(ENDED),
                _ = changed.changed() => (),
                _ = tokio::time::sleep(WAIT) => (),
            }
            waited = true;
            continue;
        }
        let frame = stream.frame.clone();
        if binary {
            stream.rate.delivered(after, frame.seq);
        }
        drop(slot);
        let body = if unchanged {
            Bytes::new()
        } else {
            frame.body(binary)?
        };
        // Revalidate after waiting and after any legacy conversion.
        crate::authorize_data(&receiver, &token).await?;
        let status = if unchanged {
            StatusCode::NO_CONTENT
        } else {
            StatusCode::OK
        };
        let mut response = (status, [("cache-control", "no-store")], body).into_response();
        if binary {
            let h = response.headers_mut();
            h.insert("x-cast-seq", frame.seq.into());
            h.insert(
                "x-cast-age-ms",
                (frame.created.elapsed().as_millis() as u64).into(),
            );
        }
        return Ok(response);
    }
}

#[cfg(test)]
mod tests {
    use super::Rate;

    #[test]
    fn rate_ignores_jitter_and_recovers_only_after_sustained_delivery() {
        let mut rate = Rate::default();
        for _ in 0..5 {
            rate.delivered(1, 3);
            rate.delivered(3, 4);
            rate.delivered(4, 5);
        }
        assert_eq!(rate.pressure, 0);
        for _ in 0..9 {
            rate.delivered(1, 3);
        }
        assert_eq!(rate.pressure, 3);
        for _ in 0..23 {
            rate.delivered(1, 2);
        }
        rate.delivered(2, 2); // pulse
        assert_eq!(rate.pressure, 3);
        rate.delivered(2, 3);
        assert_eq!(rate.pressure, 2);
    }
}
