use baidu_netdisk::{
    BaiduClient, DEVICE_VERIFICATION_URL, DeviceCode, Error, OAuthApp, Tokens, loopback,
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};
#[cfg(not(mobile))]
use tauri_plugin_opener::OpenerExt;
use url::Url;
use uuid::Uuid;

const AUTH_TIMEOUT: Duration = Duration::from_secs(600);
const LOCK_ERROR: &str = "无法读取百度授权状态，请重新打开应用。";

#[derive(Default)]
pub struct AuthSession(Mutex<AuthState>);

#[derive(Default)]
enum AuthState {
    #[default]
    Idle,
    Pending {
        app: Arc<OAuthApp>,
        nonce: Uuid,
        deadline: Instant,
        exchanging: bool,
        error: Option<String>,
        _stop: tokio::sync::oneshot::Sender<()>,
    },
    Device {
        app: Arc<OAuthApp>,
        code: Arc<DeviceCode>,
        deadline: Instant,
        next_poll: Instant,
        interval: Duration,
        polling: bool,
    },
    Failed(String),
    Connected {
        _app: Arc<OAuthApp>,
        tokens: Arc<Tokens>,
        mode: &'static str,
    },
}

impl AuthSession {
    pub(crate) fn config_backup_credentials(&self) -> Result<(Arc<Tokens>, &'static str), String> {
        let state = self.0.lock().map_err(|_| LOCK_ERROR)?;
        match &*state {
            AuthState::Connected { tokens, mode, .. } => Ok((Arc::clone(tokens), mode)),
            _ => Err("请先连接百度网盘。".into()),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthStatus {
    Idle,
    Pending,
    Connected,
}

#[derive(Serialize)]
pub struct AuthSnapshot {
    status: AuthStatus,
    error: Option<String>,
    user_code: Option<String>,
}

#[tauri::command]
pub fn baidu_auth_status(session: State<'_, AuthSession>) -> Result<AuthSnapshot, String> {
    let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
    let mut user_code = None;
    let (status, error) = match &*state {
        AuthState::Idle => (AuthStatus::Idle, None),
        AuthState::Failed(reason) => (AuthStatus::Idle, Some(reason.clone())),
        AuthState::Pending { deadline, .. } | AuthState::Device { deadline, .. }
            if Instant::now() >= *deadline =>
        {
            *state = AuthState::Idle;
            (
                AuthStatus::Idle,
                Some("本次授权已超时，请重新发起。".into()),
            )
        }
        AuthState::Pending { error, .. } => (AuthStatus::Pending, error.clone()),
        AuthState::Device { code, .. } => {
            user_code = Some(code.user_code.clone());
            (AuthStatus::Pending, None)
        }
        AuthState::Connected { .. } => (AuthStatus::Connected, None),
    };
    Ok(AuthSnapshot {
        status,
        error,
        user_code,
    })
}

#[tauri::command]
pub fn baidu_redirect_uri() -> String {
    loopback::redirect_uri()
}

async fn open_authorization_page(handle: &AppHandle, url: &str) -> Result<(), String> {
    #[cfg(mobile)]
    {
        tauri_plugin_autobackup_permissions::handle(handle)
            .run_mobile_plugin_async::<serde_json::Value>(
                "openAuthorizationPage",
                serde_json::json!({ "url": url }),
            )
            .await
            .map(|_| ())
            .map_err(|_| "无法打开百度授权页面。".into())
    }
    #[cfg(not(mobile))]
    {
        handle
            .opener()
            .open_url(url, Some("inAppBrowser"))
            .map_err(|_| "无法打开百度授权页面。".into())
    }
}

#[tauri::command]
pub async fn baidu_start_auth(
    handle: AppHandle,
    app_key: String,
    secret_key: String,
) -> Result<(), String> {
    let app_key = app_key.trim();
    let secret_key = secret_key.trim();
    if app_key.is_empty() || secret_key.is_empty() {
        return Err("请输入百度开放平台的 App Key 和 Secret Key。".into());
    }
    let app = OAuthApp::directory(app_key, secret_key);
    let nonce = Uuid::new_v4();
    // reqwest's blocking client is created and dropped on a blocking thread.
    let url = {
        let nonce = nonce.to_string();
        tauri::async_runtime::spawn_blocking(move || {
            let url = BaiduClient::new()?.authorization_url(&app, &nonce)?;
            Ok::<_, Error>((app, url))
        })
        .await
        .map_err(|_| LOCK_ERROR)?
        .map_err(auth_error)?
    };
    let (app, url) = url;
    let listener = loopback::Listener::bind(nonce.to_string())
        .await
        .map_err(|_| "无法监听固定回调端口 8787，请关闭占用该端口的应用后重试。")?;
    let (stop, mut callbacks) = listener.start(AUTH_TIMEOUT).map_err(|_| LOCK_ERROR)?;
    {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
        if !matches!(*state, AuthState::Idle | AuthState::Failed(_)) {
            return Err("请先取消当前授权或断开连接。".into());
        }
        *state = AuthState::Pending {
            app: Arc::new(app),
            nonce,
            deadline: Instant::now() + AUTH_TIMEOUT,
            exchanging: false,
            error: None,
            _stop: stop,
        };
    }
    if let Err(error) = open_authorization_page(&handle, url.as_str()).await {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
        if matches!(&*state, AuthState::Pending { nonce: active, .. } if *active == nonce) {
            *state = AuthState::Idle;
        }
        return Err(error);
    }
    tauri::async_runtime::spawn(async move {
        while let Some(callback) = callbacks.recv().await {
            if exchange(&handle, callback, Some(nonce)).await.is_ok() {
                break;
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn baidu_finish_auth(handle: AppHandle, callback: String) -> Result<(), String> {
    let callback = Url::parse(callback.trim()).map_err(|_| "请粘贴浏览器完整的回调网址。")?;
    exchange(&handle, callback, None).await
}

async fn exchange(
    handle: &AppHandle,
    callback: Url,
    expected_attempt: Option<Uuid>,
) -> Result<(), String> {
    let (app, nonce) = {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
        let AuthState::Pending {
            app,
            nonce,
            deadline,
            exchanging,
            error,
            ..
        } = &mut *state
        else {
            return Err("请先发起百度授权。".into());
        };
        if expected_attempt.is_some_and(|expected| expected != *nonce) {
            return Err("本次授权已取消。".into());
        }
        if Instant::now() >= *deadline {
            *state = AuthState::Idle;
            return Err("本次授权已超时，请重新发起。".into());
        }
        if *exchanging {
            return Err("正在验证百度授权，请稍候。".into());
        }
        *exchanging = true;
        *error = None;
        (Arc::clone(app), *nonce)
    };
    let exchange_app = Arc::clone(&app);
    let result = tauri::async_runtime::spawn_blocking(move || {
        BaiduClient::new().and_then(|client| {
            client.exchange_callback(&exchange_app, &nonce.to_string(), &callback)
        })
    })
    .await;

    let session = handle.state::<AuthSession>();
    let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
    let AuthState::Pending {
        nonce: active,
        exchanging,
        error,
        ..
    } = &mut *state
    else {
        return Err("本次授权已取消。".into());
    };
    if *active != nonce {
        return Err("本次授权已取消。".into());
    }
    *exchanging = false;
    let tokens = match result
        .map_err(|_| LOCK_ERROR.to_owned())
        .and_then(|tokens| tokens.map_err(auth_error))
    {
        Ok(tokens) => tokens,
        Err(reason) => {
            *error = Some(reason.clone());
            return Err(reason);
        }
    };
    *state = AuthState::Connected {
        _app: app,
        tokens: Arc::new(tokens),
        mode: "loopback",
    };
    Ok(())
}

#[tauri::command]
pub async fn baidu_start_device_auth(
    handle: AppHandle,
    app_key: String,
    secret_key: String,
) -> Result<(), String> {
    let app = Arc::new(OAuthApp::new(
        app_key.trim(),
        secret_key.trim(),
        loopback::redirect_uri().as_str(),
    ));
    let request_app = Arc::clone(&app);
    let code = tauri::async_runtime::spawn_blocking(move || {
        BaiduClient::new()?.start_device_auth(&request_app)
    })
    .await
    .map_err(|_| LOCK_ERROR)?
    .map_err(auth_error)?;
    let session = handle.state::<AuthSession>();
    let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
    if !matches!(*state, AuthState::Idle | AuthState::Failed(_)) {
        return Err("请先取消当前授权或断开连接。".into());
    }
    let now = Instant::now();
    let interval = Duration::from_secs(code.interval.max(5));
    *state = AuthState::Device {
        app,
        deadline: now + Duration::from_secs(code.expires_in.min(1800)),
        next_poll: now + interval,
        interval,
        polling: false,
        code: Arc::new(code),
    };
    Ok(())
}

#[tauri::command]
pub async fn baidu_open_device_page(handle: AppHandle) -> Result<(), String> {
    let session = handle.state::<AuthSession>();
    if !matches!(
        *session.0.lock().map_err(|_| LOCK_ERROR)?,
        AuthState::Device { .. }
    ) {
        return Err("请先获取设备授权码。".into());
    }
    open_authorization_page(&handle, DEVICE_VERIFICATION_URL).await
}

#[tauri::command]
pub async fn baidu_poll_device_auth(handle: AppHandle) -> Result<(), String> {
    let (app, code) = {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
        let AuthState::Device {
            app,
            code,
            deadline,
            next_poll,
            polling,
            ..
        } = &mut *state
        else {
            return Ok(());
        };
        let now = Instant::now();
        if *polling || now < *next_poll || now >= *deadline {
            return Ok(());
        }
        *polling = true;
        (Arc::clone(app), Arc::clone(code))
    };
    let request_app = Arc::clone(&app);
    let request_code = Arc::clone(&code);
    let result = tauri::async_runtime::spawn_blocking(move || {
        BaiduClient::new()?.poll_device_auth(&request_app, &request_code)
    })
    .await
    .unwrap_or(Err(Error::Transport));
    let session = handle.state::<AuthSession>();
    let mut state = session.0.lock().map_err(|_| LOCK_ERROR)?;
    let AuthState::Device {
        code: active,
        next_poll,
        interval,
        polling,
        ..
    } = &mut *state
    else {
        return Ok(());
    };
    if !Arc::ptr_eq(&code, active) {
        return Ok(());
    }
    *polling = false;
    match result {
        Ok(tokens) => {
            *state = AuthState::Connected {
                _app: app,
                tokens: Arc::new(tokens),
                mode: "device_code",
            }
        }
        Err(Error::OAuth("authorization_pending")) => *next_poll = Instant::now() + *interval,
        Err(Error::OAuth("slow_down") | Error::Http(429)) => {
            *interval = interval.saturating_add(Duration::from_secs(5));
            *next_poll = Instant::now() + *interval;
        }
        Err(error) => *state = AuthState::Failed(auth_error(error)),
    }
    Ok(())
}

#[tauri::command]
pub fn baidu_reset_auth(session: State<'_, AuthSession>) -> Result<(), String> {
    *session.0.lock().map_err(|_| LOCK_ERROR)? = AuthState::Idle;
    Ok(())
}

fn auth_error(error: Error) -> String {
    match error {
        Error::InvalidCallback => "回调地址或授权状态不匹配。请复制本次授权后的完整网址。",
        Error::OAuth("invalid_client") => "百度拒绝了应用凭据。请核对 App Key 和 Secret Key。",
        Error::OAuth("expired_token") => "设备授权码已失效，请重新获取。",
        Error::OAuth("invalid_grant") => "授权码无效或已使用。请取消后重新发起授权。",
        Error::OAuth("access_denied") => "百度授权已被拒绝。请取消后重新发起授权。",
        Error::Http(429) => "百度请求过于频繁。请稍后再试。",
        Error::Timeout | Error::Transport => "无法连接百度授权接口。请检查网络后重试。",
        _ => "百度授权未完成。请检查开放平台的应用权限和回调地址。",
    }
    .into()
}
