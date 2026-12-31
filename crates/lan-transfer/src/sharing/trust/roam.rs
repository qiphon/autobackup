// A private address or a familiar adapter name is not proof that we arrived
// back on a trusted LAN. Confirm a saved peer before exposing a new listener.
// This exchange cannot grant access. Normal automatic pairing still follows.
use super::*;
use futures_util::{StreamExt, stream};
use std::net::Ipv4Addr;

#[derive(Serialize, Deserialize)]
pub(crate) struct Probe {
    id: String,
    nonce: String,
    signature: Vec<u8>,
}

pub(crate) async fn presence(
    State(receiver): State<Receiver>,
    ConnectInfo(source): ConnectInfo<SocketAddr>,
    Json(probe): Json<Probe>,
) -> Result<Vec<u8>, HttpError> {
    let denied = (StatusCode::FORBIDDEN, "自动配对不可用");
    authorized(&receiver, &receiver.token)?;
    let sharing = receiver.sharing.as_ref().ok_or(denied)?;
    let IpAddr::V4(ip) = source.ip() else {
        return Err(denied);
    };
    if !lan_ip(ip)
        || probe.id.len() != 64
        || !crate::valid_id(&probe.nonce)
        || probe.signature.len() != 32
        || sharing.paused.lock().await.contains(&probe.id)
    {
        return Err(denied);
    }
    {
        let mut count = sharing.presence_requests.lock().await;
        if count.0.elapsed() >= Duration::from_secs(10) {
            *count = (Instant::now(), 0);
        }
        if count.1 >= 64 {
            return Err((StatusCode::TOO_MANY_REQUESTS, "请求过于频繁"));
        }
        count.1 += 1;
    }
    let saved = sharing.trusted(&probe.id).ok_or(denied)?;
    let binding = format!("{ip}/{}", sharing.browser_address());
    proof(&saved.key, "roam-probe-v1", &probe.nonce, &binding)
        .verify_slice(&probe.signature)
        .map_err(|_| denied)?;
    Ok(proof(&saved.key, "roam-reply-v1", &probe.nonce, &binding)
        .finalize()
        .into_bytes()
        .to_vec())
}

impl Sharing {
    pub async fn trusted_network(&self, local: Ipv4Addr, nearby: &[Device]) -> bool {
        let Ok(path) = self.trust_path() else {
            return false;
        };
        let Ok(records) = edit(path, |v| v.clone()) else {
            return false;
        };
        if records.is_empty() || !lan_ip(local) {
            return false;
        }
        let Ok(http) = client(Some(local.into())) else {
            return false;
        };
        let paused = self.paused.lock().await.clone();
        // Discovery only supplies a bounded set of address hints. A name
        // match cannot authorize a new listener without the signed reply.
        let mut probes = Vec::new();
        for entry in records {
            if !paused.contains(&entry.id()) {
                for device in endpoints(&entry.device, nearby) {
                    if device.ip != local {
                        probes.push((entry.clone(), device));
                    }
                }
            }
        }
        let requests = stream::iter(probes)
            .map(|(entry, device)| {
                let http = &http;
                async move {
                    let address = format!("{}:{}", device.ip, device.port);
                    let binding = format!("{local}/{address}");
                    let nonce = random_token();
                    let id = entry.id();
                    let signature = proof(&entry.key, "roam-probe-v1", &nonce, &binding)
                        .finalize()
                        .into_bytes()
                        .to_vec();
                    let Ok(response) = http
                        .post(format!("http://{address}/pair/presence"))
                        .timeout(Duration::from_millis(850))
                        .json(&Probe {
                            id: id.clone(),
                            nonce: nonce.clone(),
                            signature,
                        })
                        .send()
                        .await
                    else {
                        return false;
                    };
                    if !response.status().is_success() || response.content_length() != Some(32) {
                        return false;
                    }
                    let Ok(body) = response.bytes().await else {
                        return false;
                    };
                    proof(&entry.key, "roam-reply-v1", &nonce, &binding)
                        .verify_slice(&body)
                        .is_ok()
                        && self.trusted(&id).is_some()
                        && !self.paused.lock().await.contains(&id)
                }
            })
            .buffer_unordered(4);
        tokio::pin!(requests);
        while let Some(valid) = requests.next().await {
            if valid {
                return true;
            }
        }
        false
    }

    pub async fn inherit_paused(&self, previous: &Self) {
        let shared = previous.paused.0.lock().await.clone();
        let mut current = self.paused.0.lock().await;
        if !Arc::ptr_eq(&current, &shared) {
            let local = current.lock().await.clone();
            shared.lock().await.extend(local);
            *current = shared;
        }
    }
}
