//! Local playback history. The webview can replay an exact saved endpoint but
//! does not receive the saved login from storage, even when it requests a retry.
use super::{MAX_PREVIEWS, check_account, endpoint, main_only, store};
use autobackup_lan::network;
use retina::client::Credentials;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::Ipv4Addr};
use tauri::{Manager, State, WebviewWindow};
use tokio::sync::Mutex;

const PAGE_SIZE: usize = 9;
const INVALID: &str = "摄像头播放记录无效，请重新选择摄像头。";
const CHANGED: &str = "摄像头或本机网络已变更，请重新选择摄像头。";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    List,
    Nine,
    Featured,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot<T> {
    streams: Vec<T>,
    layout: Layout,
    page: usize,
    featured: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Camera {
    name: String,
    address: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Stream {
    #[serde(flatten)]
    camera: Camera,
    username: Option<String>,
    password: Option<String>,
}

#[derive(PartialEq, Serialize, Deserialize)]
struct Subnet {
    network: Ipv4Addr,
    prefix: u8,
}

impl Subnet {
    fn of(nic: &network::Interface) -> Self {
        // Some mobile platforms report only the default address (prefix 0).
        // Never treat an unknown netmask as matching every IPv4 network.
        let prefix = match nic.prefix {
            1..=32 => nic.prefix,
            _ => 24,
        };
        Self {
            network: (u32::from(nic.ip) & (u32::MAX << (32 - prefix))).into(),
            prefix,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    subnet: Subnet,
    snapshot: Snapshot<Stream>,
}

impl Snapshot<Stream> {
    fn validate(&self) -> Result<(), String> {
        let pages = self.streams.len().div_ceil(PAGE_SIZE);
        if self.streams.len() > MAX_PREVIEWS || self.page >= pages || self.featured.len() > pages {
            return Err(INVALID.into());
        }
        let mut seen = HashSet::new();
        for stream in &self.streams {
            let Camera { name, address } = &stream.camera;
            if name.trim().is_empty()
                || name.len() > 256
                || name.chars().any(char::is_control)
                || address.trim() != address
                || !seen.insert(address)
            {
                return Err(INVALID.into());
            }
            endpoint(address, None)?;
            match (&stream.username, &stream.password) {
                (None, None) => {}
                (Some(user), Some(password)) => check_account(user, password)?,
                _ => return Err(INVALID.into()),
            }
        }
        for (address, group) in self.featured.iter().zip(self.streams.chunks(PAGE_SIZE)) {
            if !address.is_empty() && !group.iter().any(|s| s.camera.address == *address) {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    fn find(&self, address: &str) -> Option<&Stream> {
        self.streams.iter().find(|s| s.camera.address == address)
    }

    fn public(&self) -> Snapshot<Camera> {
        Snapshot {
            streams: self.streams.iter().map(|s| s.camera.clone()).collect(),
            layout: self.layout.clone(),
            page: self.page,
            featured: self.featured.clone(),
        }
    }
}

impl Saved {
    fn decode(raw: &str) -> Result<Self, String> {
        let saved: Self = serde_json::from_str(raw).map_err(|_| INVALID)?;
        saved.snapshot.validate()?;
        Ok(saved)
    }

    fn updated(
        subnet: Subnet,
        mut snapshot: Snapshot<Stream>,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        snapshot.validate()?;
        if let Some(old) = previous {
            // Layout-only updates omit credentials. Explicit empty strings
            // replace the old login after a successful anonymous connection.
            for stream in &mut snapshot.streams {
                if stream.username.is_none()
                    && let Some(saved) = old.snapshot.find(&stream.camera.address)
                {
                    // A layout update can race a network change. Even a URL
                    // without separate credentials can contain a private token.
                    if old.subnet != subnet {
                        return Err(CHANGED.into());
                    }
                    stream.username.clone_from(&saved.username);
                    stream.password.clone_from(&saved.password);
                }
            }
        }
        Ok(Self { subnet, snapshot })
    }

    fn credentials(&self, subnet: &Subnet, address: &str) -> Result<Option<Credentials>, String> {
        if &self.subnet != subnet {
            return Err(CHANGED.into());
        }
        let stream = self.snapshot.find(address).ok_or(CHANGED)?;
        Ok(stream
            .username
            .as_ref()
            .filter(|user| !user.is_empty())
            .map(|user| Credentials {
                username: user.clone(),
                password: stream.password.clone().unwrap_or_default(),
            }))
    }
}

#[derive(Default)]
struct Cache {
    // A cleared session must not reload an old file if keychain deletion failed.
    loaded: bool,
    saved: Option<Saved>,
}

// This lock serializes storage changes only. Live camera queues never take it.
#[derive(Default)]
pub(crate) struct Memory(Mutex<Cache>);

impl Memory {
    pub(super) async fn resume(
        &self,
        local_ip: Option<Ipv4Addr>,
        address: &str,
        ip: Ipv4Addr,
    ) -> Result<Option<Credentials>, String> {
        let memory = self.0.lock().await;
        let saved = memory.saved.as_ref().ok_or(CHANGED)?;
        // Check again after the LAN permission prompt. The selected adapter
        // must actually be the one the OS would use to reach this camera.
        let interfaces = network::interfaces();
        let nic = network::select(&interfaces, local_ip)?;
        if network::route_ip(ip) != Some(nic.ip) {
            return Err(CHANGED.into());
        }
        saved.credentials(&Subnet::of(nic), address)
    }
}

#[tauri::command]
pub(crate) async fn camera_memory(
    window: WebviewWindow,
    state: State<'_, Memory>,
    action: String,
    local_ip: Option<Ipv4Addr>,
    snapshot: Option<Snapshot<Stream>>,
) -> Result<Option<Snapshot<Camera>>, String> {
    main_only(&window)?;
    let app = window.app_handle();
    let mut memory = state.0.lock().await;
    match action.as_str() {
        "load" => {
            if !memory.loaded {
                memory.saved = store::read(app)
                    .await?
                    .as_deref()
                    .map(Saved::decode)
                    .transpose()?;
                memory.loaded = true;
            }
            let Some(saved) = &memory.saved else {
                return Ok(None);
            };
            let interfaces = network::interfaces();
            let Ok(nic) = network::select(&interfaces, local_ip) else {
                return Ok(None);
            };
            Ok((saved.subnet == Subnet::of(nic)).then(|| saved.snapshot.public()))
        }
        "save" => {
            let interfaces = network::interfaces();
            let nic = network::select(&interfaces, local_ip)?;
            let saved = Saved::updated(
                Subnet::of(nic),
                snapshot.ok_or(INVALID)?,
                memory.saved.as_ref(),
            )?;
            let raw = serde_json::to_string(&saved).map_err(|_| INVALID)?;
            *memory = Cache {
                loaded: true,
                saved: Some(saved),
            };
            store::write(app, Some(&raw)).await?;
            Ok(None)
        }
        "clear" => {
            *memory = Cache {
                loaded: true,
                saved: None,
            };
            store::write(app, None).await?;
            Ok(None)
        }
        _ => Err(INVALID.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ADDRESS: &str = "rtsp://192.168.3.4:8554/stream?channel=1";

    fn subnet(ip: &str, prefix: u8) -> Subnet {
        Subnet::of(&network::Interface {
            name: "wlan0".into(),
            ip: ip.parse().unwrap(),
            prefix,
        })
    }

    fn home() -> Subnet {
        subnet("192.168.3.16", 24)
    }

    fn request() -> Value {
        json!({
            "streams": [
                {"name": "门口", "address": ADDRESS, "username":"viewer", "password":"camera-secret"},
                {"name": "门口", "address":"http://192.168.3.7/onvif/device_service"}
            ],
            "layout":"featured", "page":0, "featured":[ADDRESS]
        })
    }

    fn save(data: Value, network: Subnet, previous: Option<&Saved>) -> Result<Saved, String> {
        Saved::updated(
            network,
            serde_json::from_value(data).map_err(|_| INVALID)?,
            previous,
        )
    }

    #[test]
    fn saved_login_survives_a_restart_but_the_ipc_result_only_contains_public_fields() {
        let mut data = request();
        let streams = data["streams"].as_array_mut().unwrap();
        for i in 2..11 {
            streams.push(json!({"name":"门口", "address":format!("rtsp://192.168.3.80/live/{i}")}));
        }
        data["page"] = json!(1);
        data["featured"] = json!([ADDRESS, "rtsp://192.168.3.80/live/10"]);
        let record = save(data.clone(), home(), None).unwrap();
        let restored = Saved::decode(&serde_json::to_string(&record).unwrap()).unwrap();
        let private = restored.credentials(&home(), ADDRESS).unwrap().unwrap();
        assert_eq!(private.username, "viewer");
        assert_eq!(private.password, "camera-secret");
        data["streams"][0] = json!({"name":"门口", "address": ADDRESS});
        assert_eq!(
            serde_json::to_value(restored.snapshot.public()).unwrap(),
            data
        );
    }

    #[test]
    fn restored_accounts_follow_exact_endpoints_only_on_the_same_subnet() {
        let saved = save(request(), home(), None).unwrap();
        let renewed = subnet("192.168.3.200", 24);
        assert!(saved.credentials(&renewed, ADDRESS).unwrap().is_some());
        for address in [
            "rtsp://192.168.3.4:8554/stream?channel=2",
            "rtsp://192.168.3.4:5554/stream?channel=1",
            "rtsp://192.168.3.5:8554/stream?channel=1",
        ] {
            assert!(saved.credentials(&renewed, address).is_err());
        }
        assert!(
            saved
                .credentials(&subnet("192.168.3.16", 16), ADDRESS)
                .is_err()
        );
        assert!(
            saved
                .credentials(&subnet("192.168.4.16", 24), ADDRESS)
                .is_err()
        );
        assert!(subnet("192.168.3.16", 0) != subnet("192.168.4.16", 0));
        assert!(subnet("192.168.3.16", 23) == subnet("192.168.2.3", 23));
    }

    #[test]
    fn layout_changes_preserve_logins_and_removal_or_explicit_anonymous_login_forgets_them() {
        let saved = save(request(), home(), None).unwrap();
        let mut change = serde_json::to_value(saved.snapshot.public()).unwrap();
        change["layout"] = json!("nine");
        change["streams"].as_array_mut().unwrap().reverse();
        let next = save(change.clone(), home(), Some(&saved)).unwrap();
        assert!(next.credentials(&home(), ADDRESS).unwrap().is_some());
        change["streams"][1]["username"] = json!("");
        change["streams"][1]["password"] = json!("");
        let cleared = save(change.clone(), home(), Some(&saved)).unwrap();
        assert!(cleared.credentials(&home(), ADDRESS).unwrap().is_none());
        change["streams"].as_array_mut().unwrap().pop();
        change["featured"] = json!([""]);
        let removed = save(change, home(), Some(&saved)).unwrap();
        assert!(removed.credentials(&home(), ADDRESS).is_err());
        assert!(
            !serde_json::to_string(&removed)
                .unwrap()
                .contains("camera-secret")
        );
    }

    #[test]
    fn changing_layout_cannot_move_old_urls_to_a_new_network_but_manual_play_can() {
        let saved = save(request(), home(), None).unwrap();
        let mut data = serde_json::to_value(saved.snapshot.public()).unwrap();
        data["layout"] = json!("nine");
        let away = || subnet("192.168.4.10", 24);
        assert!(save(data.clone(), away(), Some(&saved)).is_err());

        // Reusing the same camera address requires successful playback
        // on this network. Even anonymous sessions explicitly confirm it.
        data["streams"].as_array_mut().unwrap().truncate(1);
        data["streams"][0]["username"] = json!("");
        data["streams"][0]["password"] = json!("");
        let anonymous = save(data.clone(), away(), Some(&saved)).unwrap();
        assert!(anonymous.credentials(&away(), ADDRESS).unwrap().is_none());
        data["streams"][0]["username"] = json!("new-viewer");
        data["streams"][0]["password"] = json!("new-secret");
        let fresh = save(data, away(), Some(&saved)).unwrap();
        assert_eq!(
            fresh
                .credentials(&away(), ADDRESS)
                .unwrap()
                .unwrap()
                .username,
            "new-viewer"
        );
        assert!(fresh.credentials(&home(), ADDRESS).is_err());
    }

    #[test]
    fn invalid_or_untrusted_playback_history_is_rejected_without_echoing_values() {
        for invalid in [
            json!({"name":"camera","address":"rtsp://viewer:camera-secret@192.168.3.8/"}),
            json!({"name":"camera","address":"https://example.org/camera-secret"}),
            json!({"name":"camera","address":ADDRESS,"password":"camera-secret"}),
            json!({"name":"camera","address":ADDRESS,"username":"","password":"camera-secret"}),
            json!({"name":"camera","address":ADDRESS,"username":"viewer","password":"x".repeat(1025)}),
        ] {
            let mut data = request();
            data["streams"][0] = invalid;
            let error = save(data, home(), None).err().unwrap();
            assert!(!error.contains("camera-secret"));
        }
        let mut bad = request();
        bad["streams"][1] = bad["streams"][0].clone();
        assert!(save(bad, home(), None).is_err());
        for (field, value) in [
            ("streams", json!([])),
            ("page", json!(1)),
            ("layout", json!("unknown")),
            ("featured", json!(["rtsp://192.168.3.8/not-in-streams"])),
        ] {
            let mut data = request();
            data[field] = value;
            assert!(save(data, home(), None).is_err());
        }
        assert!(Saved::decode("not valid").is_err());
    }
}
