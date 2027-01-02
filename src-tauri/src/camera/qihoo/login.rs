//! Sign-in happens in a fresh provider window. Nothing from the account form,
//! challenges or session is passed to the main app WebView.
use tauri::AppHandle;

const FAILED: &str = "无法打开 360 登录页，请检查网络和系统浏览器组件。";
const BUSY: &str = "请先完成或取消当前 360 登录。";
const CANCELLED: &str = "已取消 360 登录。";
const TIMEOUT: &str = "360 登录已超时，请重新登录。";

#[cfg(mobile)]
pub(super) async fn login(app: &AppHandle) -> Result<String, String> {
    use tauri::plugin::mobile::PluginInvokeError;

    #[derive(serde::Deserialize)]
    struct Response {
        cookie: String,
    }

    tauri_plugin_autobackup_permissions::handle(app)
        .run_mobile_plugin_async::<Response>(
            "camera360Login",
            serde_json::json!({"desktopUserAgent": crate::browser::DESKTOP_USER_AGENT.trim()}),
        )
        .await
        .map(|result| result.cookie)
        .map_err(|error| {
            let PluginInvokeError::InvokeRejected(reason) = error else {
                return FAILED.to_owned();
            };
            match reason.code.as_deref() {
                #[cfg(target_os = "android")]
                Some("unsupported") => {
                    "此设备的两种隔离登录方式均不可用，请更新 Android System WebView 后重试。"
                }
                Some("busy") => BUSY,
                Some("cancelled") => CANCELLED,
                Some("timeout") => TIMEOUT,
                _ => FAILED,
            }
            .to_owned()
        })
}

#[cfg(not(mobile))]
pub(super) async fn login(app: &AppHandle) -> Result<String, String> {
    desktop::open(app).await
}

#[cfg(not(mobile))]
mod desktop {
    use super::{AppHandle, BUSY, CANCELLED, FAILED, TIMEOUT};
    use std::{cmp::Reverse, sync::Arc, time::Duration};
    use tauri::{
        WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
        webview::{NewWindowResponse, PageLoadEvent, cookie::Cookie},
    };
    use tokio::sync::{Mutex, Notify};
    use url::Url;

    const START: &str = "https://my.jia.360.cn/";
    #[cfg(any(not(target_os = "macos"), test))]
    const DEVICES: &str = "https://my.jia.360.cn/web/myList";
    static SIGNING_IN: Mutex<()> = Mutex::const_new(());

    fn allowed(url: &Url) -> bool {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && matches!(
                url.host_str(),
                Some(
                    "my.jia.360.cn"
                        | "login.360.cn"
                        | "passport.360.cn"
                        | "i.360.cn"
                        | "captcha.360.cn"
                )
            )
    }

    // Q/T alone can be present while a second factor is still pending.
    fn device_list(url: &Url) -> bool {
        allowed(url)
            && url.host_str() == Some("my.jia.360.cn")
            && url
                .path()
                .trim_end_matches('/')
                .eq_ignore_ascii_case("/web/myList")
    }

    fn session(mut jar: Vec<Cookie<'static>>) -> String {
        jar.retain(|c| {
            matches!(c.name(), "Q" | "T" | "jia_web_sid" | "sid")
                && matches!(c.domain(), Some("my.jia.360.cn" | "jia.360.cn" | "360.cn"))
                && matches!(c.path(), Some("/" | "/web" | "/web/" | "/web/myList"))
                && !c.value().is_empty()
                && c.value().bytes().all(|b| b.is_ascii_graphic() && b != b';')
        });
        // Prefer the most specific path when the same field also exists at /.
        jar.sort_by_key(|c| {
            Reverse((c.path().unwrap_or("").len(), c.domain().unwrap_or("").len()))
        });
        let mut fields = std::collections::BTreeMap::new();
        for c in &jar {
            fields.entry(c.name()).or_insert(c.value());
        }
        fields
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    struct LoginWindow {
        view: WebviewWindow,
        #[cfg(target_os = "windows")]
        _profile: tempfile::TempDir,
    }

    impl Drop for LoginWindow {
        fn drop(&mut self) {
            let _ = self.view.destroy();
        }
    }

    impl LoginWindow {
        fn read(&self) -> Result<String, String> {
            if !self.view.url().is_ok_and(|url| device_list(&url)) {
                return Err(CANCELLED.into());
            }
            // Wry's WKWebView cookies_for_url compares domains for equality and
            // misses .360.cn. Read only this new nonpersistent store on macOS.
            #[cfg(target_os = "macos")]
            let jar = self.view.cookies();
            #[cfg(not(target_os = "macos"))]
            let jar = self
                .view
                .cookies_for_url(Url::parse(DEVICES).map_err(|_| FAILED)?);
            Ok(session(jar.map_err(|_| FAILED)?))
        }
    }

    pub(super) async fn open(app: &AppHandle) -> Result<String, String> {
        let _guard = SIGNING_IN.try_lock().map_err(|_| BUSY)?;
        let ready = Arc::new(Notify::new());
        let listed = Arc::clone(&ready);
        let url = Url::parse(START).map_err(|_| FAILED)?;
        let label = format!("camera360-login-{}", uuid::Uuid::new_v4());
        let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url));
        // Older WebView2 runtimes may ignore incognito. Never reuse a directory.
        #[cfg(target_os = "windows")]
        let profile = tempfile::Builder::new()
            .prefix("autobackup-360-")
            .tempdir()
            .map_err(|_| FAILED)?;
        #[cfg(target_os = "windows")]
        let builder = builder.data_directory(profile.path().to_owned());
        let view = builder
            .title("登录 360 摄像机 · 完成验证后自动返回，关闭窗口取消")
            .inner_size(1024.0, 720.0)
            .user_agent(crate::browser::DESKTOP_USER_AGENT.trim())
            .incognito(true)
            .general_autofill_enabled(false)
            .devtools(false)
            .on_navigation(allowed)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_page_load(move |_, payload| {
                if matches!(payload.event(), PageLoadEvent::Finished) && device_list(payload.url())
                {
                    listed.notify_one();
                }
            })
            .build()
            .map_err(|_| FAILED)?;
        let window = LoginWindow {
            view,
            #[cfg(target_os = "windows")]
            _profile: profile,
        };
        let cancelled = Arc::new(Notify::new());
        let closed = Arc::clone(&cancelled);
        window.view.on_window_event(move |event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Keep the native window alive until any cookie query returns.
                api.prevent_close();
                closed.notify_one();
            }
            WindowEvent::Destroyed => closed.notify_one(),
            _ => {}
        });

        tokio::select! {
            biased;
            _ = cancelled.notified() => Err(CANCELLED.into()),
            _ = tokio::time::sleep(Duration::from_secs(300)) => Err(TIMEOUT.into()),
            result = async {
                ready.notified().await;
                // WebView2 cannot synchronously read cookies inside its UI callbacks.
                tauri::async_runtime::spawn_blocking(move || window.read())
                    .await.map_err(|_| FAILED.to_owned())?
            } => result,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn require_the_real_list_after_sign_in() {
            for url in [
                "http://my.jia.360.cn/web/myList",
                "https://attacker.example@my.jia.360.cn/web/myList",
                "https://my.jia.360.cn.example.org/web/myList",
                "https://my.jia.360.cn:444/web/myList",
                "https://unknown.360.cn/",
                "file:///web/myList",
            ] {
                assert!(!allowed(&Url::parse(url).unwrap()));
            }
            for url in [
                START,
                "https://login.360.cn/web/myList",
                "https://my.jia.360.cn/verify?next=/web/myList",
                "https://my.jia.360.cn/web/myList/verify",
            ] {
                let url = Url::parse(url).unwrap();
                assert!(allowed(&url));
                assert!(!device_list(&url));
            }
            assert!(device_list(&Url::parse(DEVICES).unwrap()));
        }

        #[test]
        fn session_is_limited_to_the_device_endpoint_and_sign_in_fields() {
            let item = |domain: &'static str,
                        path: &'static str,
                        name: &'static str,
                        value: &'static str| {
                Cookie::build((name, value))
                    .domain(domain)
                    .path(path)
                    .build()
            };
            let cookies = vec![
                item(".360.cn", "/", "Q", "fallback"),
                item("my.jia.360.cn", "/web", "Q", "specific=="),
                item(".360.cn", "/", "T", "example"),
                item("my.jia.360.cn", "/web/myList", "sid", "test"),
                item(".360.cn", "/web/verify", "sid", "ignored"),
                item("my.jia.360.cn", "/", "analytics", "ignored"),
                item("login.360.cn", "/", "jia_web_sid", "ignored"),
                item("360.cn.example", "/", "jia_web_sid", "ignored"),
                item("my.jia.360.cn", "/", "jia_web_sid", "bad; sid=invalid"),
            ];
            assert_eq!(session(cookies), "Q=specific==; T=example; sid=test");
        }
    }
}
