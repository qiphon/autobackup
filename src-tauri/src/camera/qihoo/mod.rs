//! Explicit sign-in to 360 Jia. The main window only gets opaque IDs, labels,
//! capabilities and a one-time local frame URL, never account or playback keys.
mod iot;
mod login;
mod player;
mod web;

use super::{Preview, STOPPED, main_only, recording::Recorder};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::{Manager, State, WebviewWindow};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Clone, serde::Serialize)]
struct Device {
    id: String,
    name: String,
    model: String,
    offline: bool,
    ptz: bool,
    #[serde(skip)]
    sn: String,
    #[serde(skip)]
    product: Option<String>,
}

#[derive(Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    connected: bool,
    devices: Vec<Device>,
    control_notice: String,
    authorized: bool,
}

struct Live {
    lease: String,
    _shutdown: oneshot::Sender<()>,
}

#[derive(Default)]
struct User {
    summary: Summary,
    iot: Option<Arc<iot::App>>,
    cookie: String,
    pending: HashMap<String, String>,
    live: HashMap<String, Live>,
}

impl User {
    fn device(&self, id: &str) -> Result<&Device, String> {
        self.summary
            .devices
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| "设备已失效，请刷新 360 摄像机列表。".into())
    }

    fn clear(&mut self, recorder: &Recorder) {
        for id in self.live.keys() {
            recorder.end(id);
        }
        *self = Self::default();
    }

    fn stop(&mut self, id: &str, lease: &str, recorder: &Recorder) {
        if self.live.get(id).is_some_and(|s| s.lease == lease) {
            self.live.remove(id);
            recorder.end(id);
        }
    }
}

#[derive(Default)]
pub(crate) struct Account {
    current: Arc<Mutex<User>>,
    operations: tokio::sync::Mutex<()>,
}

impl Account {
    // Validate after the slow directory check. Keep this lock until the recorder
    // has claimed the live IDs so a competing stop cannot strand a recording.
    pub(super) fn with_live<'a, T>(
        &self,
        mut ids: impl Iterator<Item = (&'a str, &'a str)>,
        run: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let user = self.current.lock().map_err(|_| STOPPED)?;
        if !ids.all(|(id, lease)| user.live.get(id).is_some_and(|s| s.lease == lease)) {
            return Err(STOPPED.into());
        }
        run()
    }
}

#[tauri::command]
pub(crate) async fn camera360_account(
    window: WebviewWindow,
    account: State<'_, Account>,
    preview: State<'_, Preview>,
    action: String,
    app_key: Option<String>,
    app_secret: Option<String>,
) -> Result<Summary, String> {
    main_only(&window)?;
    if action == "status" {
        let _guard = account.operations.lock().await;
        return Ok(account.current.lock().map_err(|_| STOPPED)?.summary.clone());
    }
    let _guard = account
        .operations
        .try_lock()
        .map_err(|_| "请先完成当前 360 账号或云台操作。")?;
    if action == "logout" {
        account
            .current
            .lock()
            .map_err(|_| STOPPED)?
            .clear(&preview.1);
        return Ok(Summary::default());
    }
    let (cookie, mut iot, mut summary) = match action.as_str() {
        "login" => (
            web::session(&login::login(window.app_handle()).await?)?,
            None,
            Summary::default(),
        ),
        "refresh" | "authorize" | "revoke" => {
            let user = account.current.lock().map_err(|_| STOPPED)?;
            if !user.summary.connected {
                return Err("请先登录 360 账号。".into());
            }
            (user.cookie.clone(), user.iot.clone(), user.summary.clone())
        }
        _ => return Err("未知的 360 账号操作。".into()),
    };
    let reload = match action.as_str() {
        "authorize" => {
            iot = Some(Arc::new(iot::App::new(
                app_key.unwrap_or_default(),
                app_secret.unwrap_or_default(),
            )?));
            false
        }
        "revoke" => {
            iot = None;
            false
        }
        _ => {
            summary.devices = web::devices(&cookie).await?;
            true
        }
    };
    summary.connected = true;
    summary.authorized = iot.is_some();
    summary.control_notice.clear();
    let mut products = HashMap::new();
    if let Some(app) = &iot {
        match app.products(&cookie).await {
            Ok(map) => products = map,
            Err(message) if action == "authorize" => return Err(message),
            Err(message) => summary.control_notice = message,
        }
    }
    for d in &mut summary.devices {
        d.product = products.remove(&d.sn);
        d.ptz = d.product.is_some();
    }
    if summary.authorized
        && summary.control_notice.is_empty()
        && !summary.devices.iter().any(|d| d.ptz)
    {
        summary.control_notice = "此应用授权下没有匹配的云台设备。".into();
    }
    let mut user = account.current.lock().map_err(|_| STOPPED)?;
    if reload {
        user.clear(&preview.1);
    }
    user.summary = summary.clone();
    user.cookie = cookie;
    user.iot = iot;
    Ok(summary)
}

#[derive(serde::Serialize)]
pub(crate) struct Frame {
    lease: String,
    url: String,
}

#[tauri::command]
pub(crate) async fn camera360_open(
    window: WebviewWindow,
    account: State<'_, Account>,
    preview: State<'_, Preview>,
    device: String,
) -> Result<Frame, String> {
    main_only(&window)?;
    let lease = Uuid::new_v4().simple().to_string();
    let (cookie, sn) = {
        let mut user = account.current.lock().map_err(|_| STOPPED)?;
        let sn = user.device(&device)?.sn.clone();
        if !user.live.contains_key(&device)
            && !user.pending.contains_key(&device)
            && user.live.len()
                + user
                    .pending
                    .keys()
                    .filter(|id| !user.live.contains_key(*id))
                    .count()
                >= 9
        {
            return Err("360 摄像机最多同时播放 9 路。".into());
        }
        user.pending.insert(device.clone(), lease.clone());
        (user.cookie.clone(), sn)
    };
    let ready = async {
        let info = web::play(&cookie, &sn).await?;
        player::bind(info).await
    }
    .await;
    let mut user = account.current.lock().map_err(|_| STOPPED)?;
    if user.pending.get(&device) != Some(&lease) {
        return Err(STOPPED.into());
    }
    user.pending.remove(&device);
    let server = ready?;
    let url = server.url.clone();
    let (shutdown, closed) = oneshot::channel();
    user.live.insert(
        device.clone(),
        Live {
            lease: lease.clone(),
            _shutdown: shutdown,
        },
    );
    let owner = Arc::downgrade(&account.current);
    let recorder = preview.1.clone();
    let issued = lease.clone();
    tokio::spawn(async move {
        tokio::select! {
            biased;
            _=closed=>return,
            _=server.serve(device.clone(),recorder.clone())=>{}
        }
        if let Some(current) = owner.upgrade()
            && let Ok(mut user) = current.lock()
        {
            user.stop(&device, &issued, &recorder);
        }
    });
    Ok(Frame { lease, url })
}

#[tauri::command]
pub(crate) fn camera360_stop(
    window: WebviewWindow,
    account: State<'_, Account>,
    preview: State<'_, Preview>,
    device: String,
    lease: String,
) -> Result<(), String> {
    main_only(&window)?;
    account
        .current
        .lock()
        .map_err(|_| STOPPED)?
        .stop(&device, &lease, &preview.1);
    Ok(())
}

#[tauri::command]
pub(crate) async fn camera360_ptz(
    window: WebviewWindow,
    account: State<'_, Account>,
    device: String,
    lease: String,
    direction: u8,
) -> Result<(), String> {
    main_only(&window)?;
    let _guard = account
        .operations
        .try_lock()
        .map_err(|_| "云台操作中，请稍后再试。")?;
    let (app, cookie, sn, product) = {
        let user = account.current.lock().map_err(|_| STOPPED)?;
        if !user.live.get(&device).is_some_and(|s| s.lease == lease) {
            return Err(STOPPED.into());
        }
        let d = user.device(&device)?;
        (
            user.iot.clone().ok_or("请先配置云台授权。")?,
            user.cookie.clone(),
            d.sn.clone(),
            d.product.clone().ok_or("当前 360 设备未授权云台控制。")?,
        )
    };
    app.step(&cookie, &sn, &product, direction).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopping_old_tile_cannot_stop_replacement_or_access_logged_out_device() {
        let account = Account::default();
        let recorder = Recorder::default();
        let mut user = account.current.lock().unwrap();
        let (tx, mut rx) = oneshot::channel();
        user.live.insert(
            "qh-a".into(),
            Live {
                lease: "new".into(),
                _shutdown: tx,
            },
        );
        user.stop("qh-a", "old", &recorder);
        assert!(rx.try_recv().is_err());
        drop(user);
        assert!(
            account
                .with_live([("qh-a", "new")].into_iter(), || Ok(()))
                .is_ok()
        );
        assert!(
            account
                .with_live([("qh-a", "new"), ("other", "lease")].into_iter(), || Ok(()))
                .is_err()
        );
        assert!(
            account
                .with_live([("qh-a", "old")].into_iter(), || Ok(()))
                .is_err()
        );
        account.current.lock().unwrap().clear(&recorder);
        assert!(
            account
                .with_live([("qh-a", "new")].into_iter(), || Ok(()))
                .is_err()
        );
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
    }
}
