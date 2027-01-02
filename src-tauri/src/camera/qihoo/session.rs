//! The encrypted record contains only the allowlisted Jia session fields.
//! Devices, per-playback secrets and optional IoT authorization are process-local.
use super::{Account, Device, Recorder, STOPPED, Summary, iot, login, web};
use crate::camera::store;
use std::{collections::HashMap, sync::Arc};
use tauri::AppHandle;

#[cfg(test)]
mod tests;

pub(super) trait Provider {
    async fn login(&self) -> Result<String, String>;
    async fn read(&self) -> Result<Option<String>, String>;
    async fn write(&self, cookie: Option<&str>) -> Result<(), String>;
    async fn devices(&self, cookie: &str) -> Result<Vec<Device>, web::ListError>;
}

impl Provider for AppHandle {
    async fn login(&self) -> Result<String, String> {
        login::login(self).await
    }

    async fn read(&self) -> Result<Option<String>, String> {
        store::read_360(self).await
    }

    async fn write(&self, cookie: Option<&str>) -> Result<(), String> {
        store::write_360(self, cookie).await
    }

    async fn devices(&self, cookie: &str) -> Result<Vec<Device>, web::ListError> {
        web::devices(cookie).await
    }
}

impl Account {
    async fn forget(
        &self,
        provider: &impl Provider,
        recorder: &Recorder,
        notice: &str,
    ) -> Result<Summary, String> {
        // Revoke local access even if the keychain is temporarily locked.
        self.current.lock().map_err(|_| STOPPED)?.clear(recorder);
        let mut summary = Summary::default();
        if provider.write(None).await.is_err() {
            summary.restore_pending = true;
            summary.clear_pending = true;
            summary.session_notice =
                "未能确认 360 登录记录已清除。请重试清除，避免重启后恢复旧账号。".into();
            self.current.lock().map_err(|_| STOPPED)?.summary = summary.clone();
        } else {
            summary.session_notice = notice.into();
        }
        Ok(summary)
    }

    pub(super) async fn update(
        &self,
        provider: &impl Provider,
        recorder: &Recorder,
        action: &str,
        app_key: Option<String>,
        app_secret: Option<String>,
    ) -> Result<Summary, String> {
        // A tab return may overlap sign-in. Serialize the complete check and
        // write so logout always wins over an earlier restoration.
        let _guard = match action {
            "status" | "logout" => self.operations.lock().await,
            _ => self
                .operations
                .try_lock()
                .map_err(|_| "请先完成当前 360 账号或云台操作。")?,
        };
        if action == "logout" {
            return self.forget(provider, recorder, "").await;
        }
        let (cookie, mut iot, mut summary) = match action {
            "status" => {
                {
                    let user = self.current.lock().map_err(|_| STOPPED)?;
                    if user.summary.connected || user.summary.clear_pending {
                        return Ok(user.summary.clone());
                    }
                }
                let raw = match provider.read().await {
                    Ok(Some(value)) => value,
                    Ok(None) => return Ok(Summary::default()),
                    Err(_) => {
                        return Ok(Summary {
                            restore_pending: true,
                            session_notice: "暂时无法读取本机安全存储，请解锁设备后重试。".into(),
                            ..Summary::default()
                        });
                    }
                };
                let Ok(cookie) = web::session(&raw) else {
                    return self
                        .forget(provider, recorder, "360 登录记录无效，请重新登录。")
                        .await;
                };
                (
                    cookie,
                    None,
                    Summary {
                        remembered: true,
                        ..Summary::default()
                    },
                )
            }
            "login" => (
                web::session(&provider.login().await?)?,
                None,
                Summary::default(),
            ),
            "refresh" | "authorize" | "revoke" => {
                let user = self.current.lock().map_err(|_| STOPPED)?;
                if !user.summary.connected {
                    return Err("请先登录 360 账号。".into());
                }
                (user.cookie.clone(), user.iot.clone(), user.summary.clone())
            }
            _ => return Err("未知的 360 账号操作。".into()),
        };
        let reload = match action {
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
                summary.devices = match provider.devices(&cookie).await {
                    Ok(devices) => devices,
                    Err(web::ListError::Expired) if action != "login" => {
                        return self
                            .forget(provider, recorder, web::ListError::Expired.message())
                            .await;
                    }
                    Err(error) if action == "status" => {
                        summary.restore_pending = true;
                        summary.session_notice = match error {
                            web::ListError::Network => {
                                "暂时无法连接 360 服务，登录记录已保留。请联网后重试。"
                            }
                            _ => "暂时无法确认 360 登录状态，登录记录已保留。请重试或重新登录。",
                        }
                        .into();
                        return Ok(summary);
                    }
                    Err(error) => return Err(error.message().into()),
                };
                if action == "login" {
                    // Only persist an official login after a valid device list,
                    // including an account that has no cameras yet.
                    summary.remembered = provider.write(Some(&cookie)).await.is_ok();
                    if !summary.remembered {
                        // A failed atomic replacement may have left another account.
                        summary.session_notice = if provider.write(None).await.is_ok() {
                            "本机无法安全保存 360 登录，仅本次运行有效。"
                        } else {
                            "本次登录未保存，且无法确认旧记录已清除。请检查本机安全存储并退出登录。"
                        }
                        .into();
                    }
                }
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
        let mut user = self.current.lock().map_err(|_| STOPPED)?;
        if reload {
            user.clear(recorder);
        }
        user.summary = summary.clone();
        user.cookie = cookie;
        user.iot = iot;
        Ok(summary)
    }
}
