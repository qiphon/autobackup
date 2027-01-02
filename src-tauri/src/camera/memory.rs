//! Local playback history. The webview can replay an exact saved endpoint but
//! does not receive the saved login from storage, even when it requests a retry.
use super::{MAX_PREVIEWS, check_account, endpoint, main_only, route, store};
use autobackup_lan::network;
use retina::client::Credentials;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::Ipv4Addr};
use tauri::{Manager, State, WebviewWindow};
use tokio::sync::Mutex;

const PAGE_SIZE: usize = 9;
const INVALID: &str = "摄像头播放记录无效，请重新选择摄像头。";
const CHANGED: &str = "摄像头所在网络与播放记录不符，请切回原网络或重新选择摄像头。";
const MISSING: &str = "找不到对应的摄像头播放记录，请重新选择摄像头。";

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

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Stream {
    #[serde(flatten)]
    camera: Camera,
    username: Option<String>,
    password: Option<String>,
    // Absent from the last load, as opposed to stopped by the user.
    #[serde(skip)]
    hidden: bool,
    // Only a freshly supplied login may bring a new session's subnet.
    // A layout update always inherits this from the exact stored endpoint.
    subnet: Option<Subnet>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Subnet {
    network: Ipv4Addr,
    prefix: u8,
}

impl Subnet {
    fn available(&self, interfaces: &[network::Interface], requested: Option<Ipv4Addr>) -> bool {
        interfaces
            .iter()
            .any(|nic| requested.is_none_or(|ip| ip == nic.ip) && Self::of(nic) == *self)
    }

    pub(super) fn of(nic: &network::Interface) -> Self {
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
    // Prior releases kept one subnet for the entire wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subnet: Option<Subnet>,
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

    fn public(&self, available: impl Fn(Subnet) -> bool) -> Snapshot<Camera> {
        let streams: Vec<_> = self
            .streams
            .iter()
            .filter(|stream| stream.subnet.is_some_and(&available))
            .map(|stream| stream.camera.clone())
            .collect();
        // Do not return a private URL from a hidden network via featured.
        let featured = self
            .featured
            .iter()
            .map(|address| {
                if streams.iter().any(|s| &s.address == address) {
                    address.clone()
                } else {
                    String::new()
                }
            })
            .collect();
        Snapshot {
            streams,
            layout: self.layout.clone(),
            page: self.page,
            featured,
        }
    }
}

impl Saved {
    fn decode(raw: &str) -> Result<Self, String> {
        let mut saved: Self = serde_json::from_str(raw).map_err(|_| INVALID)?;
        saved.snapshot.validate()?;
        for stream in &mut saved.snapshot.streams {
            stream.subnet = Some(stream.subnet.or(saved.subnet).ok_or(INVALID)?);
        }
        saved.subnet = None;
        Ok(saved)
    }

    fn visible(&mut self, available: impl Fn(Subnet) -> bool) -> Snapshot<Camera> {
        for stream in &mut self.snapshot.streams {
            stream.hidden = !stream.subnet.is_some_and(&available);
        }
        self.snapshot.public(available)
    }

    fn updated(
        mut snapshot: Snapshot<Stream>,
        previous: Option<&Self>,
        available: impl Fn(Subnet) -> bool,
    ) -> Result<Self, String> {
        snapshot.validate()?;
        let mut active = false;
        let mut continuing = false;
        for stream in &mut snapshot.streams {
            // Never move saved credentials (or a URL token) to another
            // network via an IPC layout update. Replacing even an anonymous
            // login requires a fresh first frame and its opening subnet.
            let old = previous.and_then(|p| p.snapshot.find(&stream.camera.address));
            continuing |= old.is_some_and(|item| !item.hidden);
            if stream.username.is_none() {
                let old = old.ok_or(MISSING)?;
                stream.subnet = old.subnet;
                stream.username.clone_from(&old.username);
                stream.password.clone_from(&old.password);
            } else if !stream.subnet.is_some_and(&available) {
                return Err(CHANGED.into());
            }
            active |= stream.subnet.is_some_and(&available);
        }
        if !active {
            return Err(CHANGED.into());
        }
        // Editing a partially visible wall must not forget a second,
        // offline interface. Explicit stops and a new wall stay authoritative.
        if continuing && let Some(old) = previous {
            for hidden in old.snapshot.streams.iter().filter(|s| s.hidden) {
                if snapshot.find(&hidden.camera.address).is_none() {
                    if snapshot.streams.len() >= MAX_PREVIEWS {
                        return Err(INVALID.into());
                    }
                    snapshot.streams.push(hidden.clone());
                }
            }
        }
        Ok(Self {
            subnet: None,
            snapshot,
        })
    }

    fn credentials(&self, subnet: &Subnet, address: &str) -> Result<Option<Credentials>, String> {
        let stream = self.snapshot.find(address).ok_or(MISSING)?;
        if stream.subnet.as_ref() != Some(subnet) {
            return Err(CHANGED.into());
        }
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
    ) -> Result<(network::Interface, Option<Credentials>), String> {
        let memory = self.0.lock().await;
        let saved = memory.saved.as_ref().ok_or(MISSING)?;
        // Check after both the Android permission prompt and any pending
        // vault write. The returned address also binds the actual sockets.
        let nic = route::select(local_ip, ip, true)?;
        let creds = saved.credentials(&Subnet::of(&nic), address)?;
        Ok((nic, creds))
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
            let Some(saved) = &mut memory.saved else {
                return Ok(None);
            };
            let interfaces = network::interfaces();
            if interfaces.is_empty() {
                return Err(route::NO_LAN.into());
            }
            let public = saved.visible(|subnet| subnet.available(&interfaces, local_ip));
            Ok((!public.streams.is_empty()).then_some(public))
        }
        "save" => {
            let interfaces = network::interfaces();
            let saved =
                Saved::updated(snapshot.ok_or(INVALID)?, memory.saved.as_ref(), |subnet| {
                    subnet.available(&interfaces, local_ip)
                })?;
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
        let mut snapshot: Snapshot<Stream> = serde_json::from_value(data).map_err(|_| INVALID)?;
        for item in &mut snapshot.streams {
            if previous.is_none() && item.username.is_none() && item.password.is_none() {
                item.username = Some(String::new());
                item.password = Some(String::new());
            }
            item.subnet = Some(network);
        }
        Saved::updated(snapshot, previous, |subnet| subnet == network)
    }

    #[test]
    fn repair_three_legacy_cameras_one_at_a_time_without_moving_sibling_credentials() {
        let old = subnet("192.168.4.24", 24);
        let mut data = request();
        data["streams"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"三","address":"rtsp://192.168.3.8/live"}));
        let legacy = json!({"subnet":old,"snapshot":data});
        let mut saved = Saved::decode(&legacy.to_string()).unwrap();
        for i in 0..3 {
            let mut update = serde_json::to_value(saved.snapshot.public(|_| true)).unwrap();
            update["streams"][i]["username"] = json!("new-viewer");
            update["streams"][i]["password"] = json!("new-pass");
            // An untrusted layout update cannot transplant a sibling's login.
            for item in update["streams"].as_array_mut().unwrap() {
                item["subnet"] = json!(home());
            }
            saved = Saved::updated(
                serde_json::from_value(update).unwrap(),
                Some(&saved),
                |net| net == home() || net == old,
            )
            .unwrap();
            saved = Saved::decode(&serde_json::to_string(&saved).unwrap()).unwrap();
            let visible = saved.snapshot.public(|net| net == home());
            assert_eq!(visible.streams.len(), i + 1);
            let hidden = saved.snapshot.public(|net| net == old);
            assert_eq!(hidden.streams.len(), 2 - i);
            assert!(hidden.featured[0].is_empty());
            for (j, item) in data["streams"].as_array().unwrap().iter().enumerate() {
                let address = item["address"].as_str().unwrap();
                assert_eq!(saved.credentials(&home(), address).is_ok(), j <= i);
                assert_eq!(saved.credentials(&old, address).is_ok(), j > i);
            }
        }
        let mut update = serde_json::to_value(saved.snapshot.public(|_| true)).unwrap();
        update["streams"][0]["username"] = json!("viewer");
        update["streams"][0]["password"] = json!("new-pass");
        update["streams"][0]["subnet"] = json!(old);
        assert_eq!(
            Saved::updated(
                serde_json::from_value(update).unwrap(),
                Some(&saved),
                |net| net == home()
            )
            .err()
            .unwrap(),
            CHANGED
        );
        assert_eq!(
            saved
                .credentials(&home(), "rtsp://192.168.3.5:8554/stream")
                .err()
                .unwrap(),
            MISSING
        );
    }

    #[test]
    fn partial_lan_availability_preserves_unseen_feeds_but_not_stopped_feeds() {
        let mut saved = save(request(), home(), None).unwrap();
        let other = subnet("192.168.4.8", 24);
        saved.snapshot.streams[0].subnet = Some(other);
        let visible = saved.visible(|net| net == home());
        assert_eq!(visible.streams.len(), 1);
        assert!(visible.featured[0].is_empty());
        let mut new_login = serde_json::to_value(&visible).unwrap();
        new_login["streams"][0]["username"] = json!("new-viewer");
        new_login["streams"][0]["password"] = json!("new-password");
        let changed = save(new_login, home(), Some(&saved)).unwrap();
        assert!(changed.credentials(&other, ADDRESS).unwrap().is_some());
        let layout = serde_json::from_value(serde_json::to_value(visible).unwrap()).unwrap();
        let mut restored = Saved::updated(layout, Some(&saved), |net| net == home()).unwrap();
        assert!(restored.credentials(&other, ADDRESS).unwrap().is_some());
        let full = restored.visible(|_| true);
        assert_eq!(full.streams.len(), 2);
        let mut stop = serde_json::to_value(full).unwrap();
        stop["streams"].as_array_mut().unwrap().pop();
        let stopped = save(stop, home(), Some(&restored)).unwrap();
        assert!(stopped.credentials(&other, ADDRESS).is_err());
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
            serde_json::to_value(restored.snapshot.public(|_| true)).unwrap(),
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
        let mut change = serde_json::to_value(saved.snapshot.public(|_| true)).unwrap();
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
        let mut data = serde_json::to_value(saved.snapshot.public(|_| true)).unwrap();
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
