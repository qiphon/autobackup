use crate::auth_storage::{self, SavedAuth};
use baidu_netdisk::{
    BaiduClient, DEVICE_VERIFICATION_URL, DeviceCode, Error, OAuthApp, Tokens, loopback,
};
use serde::Serialize;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};
#[cfg(not(mobile))]
use tauri_plugin_opener::OpenerExt;
use tokio::sync::Mutex;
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
        app: Arc<OAuthApp>,
        tokens: Arc<Tokens>,
        expires_at: u64,
    },
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn mode(app: &OAuthApp) -> &'static str {
    if app.uses_directory_auth() {
        "loopback"
    } else {
        "device_code"
    }
}

async fn connect(
    handle: &AppHandle,
    app: Arc<OAuthApp>,
    tokens: Tokens,
) -> Result<AuthState, String> {
    let expires_at = now_seconds().saturating_add(tokens.expires_in);
    auth_storage::save(
        handle,
        Some(&SavedAuth {
            app: (*app).clone(),
            tokens: Some(tokens.clone()),
            expires_at,
        }),
    )
    .await?;
    Ok(AuthState::Connected {
        app,
        tokens: Arc::new(tokens),
        expires_at,
    })
}

async fn start_app(
    handle: &AppHandle,
    state: &AuthState,
    app_key: &str,
    secret_key: &str,
    directory: bool,
) -> Result<Arc<OAuthApp>, String> {
    if !matches!(state, AuthState::Idle | AuthState::Failed(_)) {
        return Err("请先取消当前授权或断开连接。".into());
    }
    let app_key = app_key.trim();
    let secret_key = secret_key.trim();
    let app = if !app_key.is_empty() && !secret_key.is_empty() {
        if directory {
            OAuthApp::directory(app_key, secret_key)
        } else {
            OAuthApp::new(app_key, secret_key, &loopback::redirect_uri())
        }
    } else if secret_key.is_empty() {
        let saved = auth_storage::load(handle)
            .await?
            .filter(|record| record.app.client_id() == app_key)
            .ok_or("请输入百度开放平台的 App Key 和 Secret Key。")?;
        saved.app.with_directory_auth(directory)
    } else {
        return Err("请输入百度开放平台的 App Key 和 Secret Key。".into());
    };
    auth_storage::save(
        handle,
        Some(&SavedAuth {
            app: app.clone(),
            tokens: None,
            expires_at: 0,
        }),
    )
    .await?;
    Ok(Arc::new(app))
}

async fn renew(handle: &AppHandle, state: &mut AuthState) -> Result<(), String> {
    let AuthState::Connected {
        app,
        tokens,
        expires_at,
    } = state
    else {
        return Ok(());
    };
    let now = now_seconds();
    if *expires_at > now.saturating_add(60) {
        return Ok(());
    }
    let can_refresh = !app.uses_directory_auth() && !tokens.refresh_token.is_empty();
    if !can_refresh && *expires_at > now {
        return Ok(());
    }
    if can_refresh {
        let request_app = Arc::clone(app);
        let request_tokens = Arc::clone(tokens);
        let result = tauri::async_runtime::spawn_blocking(move || {
            BaiduClient::new()?.refresh(&request_app, &request_tokens.refresh_token)
        })
        .await
        .unwrap_or(Err(Error::Transport));
        match result {
            Ok(refreshed) => {
                *state = connect(handle, Arc::clone(app), refreshed).await?;
                return Ok(());
            }
            Err(Error::OAuth(
                "invalid_grant" | "expired_token" | "invalid_client" | "invalid_refresh_token",
            )) => {}
            Err(_) if *expires_at > now_seconds() => return Ok(()),
            Err(_) => return Err("续期失败，请检查网络后重试。已保留本机授权。".into()),
        }
    }
    auth_storage::save(
        handle,
        Some(&SavedAuth {
            app: (**app).clone(),
            tokens: None,
            expires_at: 0,
        }),
    )
    .await?;
    *state = AuthState::Failed("百度网盘授权已失效，请重新授权。".into());
    Ok(())
}

impl AuthSession {
    pub(crate) async fn config_backup_credentials(
        &self,
        handle: &AppHandle,
    ) -> Result<(Arc<Tokens>, &'static str), String> {
        let mut state = self.0.lock().await;
        renew(handle, &mut state).await?;
        match &*state {
            AuthState::Connected { tokens, app, .. } => Ok((Arc::clone(tokens), mode(app))),
            AuthState::Failed(reason) => Err(reason.clone()),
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
    saved_app_key: Option<String>,
    saved_callback_mode: bool,
}

#[tauri::command]
pub async fn baidu_auth_status(
    handle: AppHandle,
    session: State<'_, AuthSession>,
) -> Result<AuthSnapshot, String> {
    let mut state = session.0.lock().await;
    let mut storage_error = None;
    if matches!(*state, AuthState::Idle) {
        match auth_storage::load(&handle).await {
            Ok(Some(SavedAuth {
                app,
                tokens: Some(tokens),
                expires_at,
            })) => {
                *state = AuthState::Connected {
                    app: Arc::new(app),
                    tokens: Arc::new(tokens),
                    expires_at,
                };
            }
            Ok(_) => {}
            Err(error) => storage_error = Some(error),
        }
    }
    let renewal_error = renew(&handle, &mut state).await.err();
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
    let saved_app = if matches!(status, AuthStatus::Idle) {
        auth_storage::load(&handle)
            .await
            .ok()
            .flatten()
            .map(|record| record.app)
    } else {
        None
    };
    Ok(AuthSnapshot {
        status,
        error: error.or(renewal_error).or(storage_error),
        user_code,
        saved_app_key: saved_app.as_ref().map(|app| app.client_id().to_owned()),
        saved_callback_mode: saved_app
            .as_ref()
            .is_some_and(OAuthApp::uses_directory_auth),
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
    let session = handle.state::<AuthSession>();
    let mut state = session.0.lock().await;
    let app = start_app(&handle, &state, &app_key, &secret_key, true).await?;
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
        *state = AuthState::Pending {
            app,
            nonce,
            deadline: Instant::now() + AUTH_TIMEOUT,
            exchanging: false,
            error: None,
            _stop: stop,
        };
    }
    drop(state);
    if let Err(error) = open_authorization_page(&handle, url.as_str()).await {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().await;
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
        let mut state = session.0.lock().await;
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
    let mut state = session.0.lock().await;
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
    match connect(&handle, app, tokens).await {
        Ok(connected) => *state = connected,
        Err(reason) => {
            *state = AuthState::Failed(reason.clone());
            return Err(reason);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn baidu_start_device_auth(
    handle: AppHandle,
    app_key: String,
    secret_key: String,
) -> Result<(), String> {
    let session = handle.state::<AuthSession>();
    let mut state = session.0.lock().await;
    let app = start_app(&handle, &state, &app_key, &secret_key, false).await?;
    let request_app = Arc::clone(&app);
    let code = tauri::async_runtime::spawn_blocking(move || {
        BaiduClient::new()?.start_device_auth(&request_app)
    })
    .await
    .map_err(|_| LOCK_ERROR)?
    .map_err(auth_error)?;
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
    if !matches!(*session.0.lock().await, AuthState::Device { .. }) {
        return Err("请先获取设备授权码。".into());
    }
    open_authorization_page(&handle, DEVICE_VERIFICATION_URL).await
}

#[tauri::command]
pub async fn baidu_poll_device_auth(handle: AppHandle) -> Result<(), String> {
    let (app, code) = {
        let session = handle.state::<AuthSession>();
        let mut state = session.0.lock().await;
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
    let mut state = session.0.lock().await;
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
            *state = match connect(&handle, app, tokens).await {
                Ok(connected) => connected,
                Err(reason) => AuthState::Failed(reason),
            };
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
pub async fn baidu_reset_auth(
    handle: AppHandle,
    session: State<'_, AuthSession>,
    forget: bool,
) -> Result<(), String> {
    let mut state = session.0.lock().await;
    if forget || matches!(*state, AuthState::Connected { .. }) {
        auth_storage::save(&handle, None).await?;
    }
    *state = AuthState::Idle;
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
