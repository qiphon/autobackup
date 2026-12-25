use autobackup_lan::{
    invite_url, lan_ip,
    sharing::{Connection, valid_name},
};
use serde::{Deserialize, Serialize};
use std::{net::Ipv4Addr, path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Manager};

const LIMIT: usize = 32;
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    pub name: String,
    pub ip: Ipv4Addr,
}

#[derive(Default, Serialize, Deserialize)]
struct Config {
    devices: Vec<Known>,
    resume: bool,
    interface: Option<Ipv4Addr>,
}

pub fn validate(devices: &[Known]) -> Result<(), String> {
    if devices.len() > LIMIT
        || devices
            .iter()
            .any(|d| !valid_name(&d.name) || !lan_ip(d.ip) || d.ip.octets()[3] == 255)
    {
        return Err("历史设备名称或局域网地址无效。".into());
    }
    Ok(())
}

pub fn path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("lan-devices.json"))
        .map_err(|_| "无法定位设备配置。".into())
}

// This file never goes through the configuration export/restore path.
pub fn trust_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_local_data_dir().map_err(|_| "无法定位本机配对配置。")?;
    #[cfg(target_os = "android")]
    let dir = dir.join("no_backup");
    Ok(dir.join("lan-trust-v1.json"))
}

#[tauri::command]
pub fn disable_auto_pair(app: AppHandle, device: Known) -> Result<(), String> {
    autobackup_lan::sharing::trust::forget(&trust_path(&app)?, &device.name, device.ip)
}

fn update<T>(app: &AppHandle, edit: impl FnOnce(&mut Config) -> T) -> Result<T, String> {
    edit_file(path(app)?, edit)
}
fn edit_file<T>(file: PathBuf, edit: impl FnOnce(&mut Config) -> T) -> Result<T, String> {
    let _guard = LOCK.lock().map_err(|_| "设备配置不可用。")?;
    let mut config: Config = match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "设备配置解析失败。")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(_) => return Err("设备配置读取失败。".into()),
    };
    validate(&config.devices)?;
    let encode = |c: &Config| serde_json::to_vec_pretty(c).map_err(|_| "无法生成设备配置。");
    let before = encode(&config)?;
    let result = edit(&mut config);
    validate(&config.devices)?;
    let bytes = encode(&config)?;
    if bytes != before {
        let dir = file.parent().ok_or("目录不可用")?;
        std::fs::create_dir_all(dir).map_err(|_| "设备配置目录不可用")?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法创建设备配置")?;
        std::io::Write::write_all(&mut tmp, &bytes).map_err(|_| "无法写入设备配置")?;
        tmp.persist(file).map_err(|_| "无法保存设备配置")?;
    }
    Ok(result)
}

fn merge(list: &mut Vec<Known>, item: Known) {
    list.retain(|d| d != &item);
    list.insert(0, item);
    list.truncate(LIMIT);
}

pub fn remember(file: PathBuf, peer: &Connection) -> Result<bool, String> {
    let ip = match invite_url(&peer.link).and_then(|u| u.host_str()?.parse().ok()) {
        Some(ip) => ip,
        None => return Err("设备地址无效".into()),
    };
    let item = Known {
        name: peer.name.clone(),
        ip,
    };
    edit_file(file, |c| {
        let fresh = !c.devices.contains(&item);
        merge(&mut c.devices, item);
        fresh
    })
}

pub fn saved(app: &AppHandle) -> Result<Vec<Known>, String> {
    update(app, |c| c.devices.clone())
}
pub fn set_resume(
    app: &AppHandle,
    resume: bool,
    interface: Option<Ipv4Addr>,
) -> Result<(), String> {
    update(app, |c| {
        c.resume = resume;
        c.interface = interface;
    })
}

#[tauri::command]
pub async fn lan_resume(app: AppHandle) -> Result<(), String> {
    let (resume, interface) = update(&app, |c| (c.resume && !c.devices.is_empty(), c.interface))?;
    if resume {
        let name = crate::lan_sharing::saved_name(&app)?.ok_or("暂无本机名称")?;
        crate::lan_sharing::lan_sharing_start(app, name, interface).await?;
    }
    Ok(())
}

#[tauri::command]
pub fn restore_lan_devices(app: AppHandle, devices: Vec<Known>) -> Result<(), String> {
    validate(&devices)?;
    update(&app, |c| {
        for d in devices.into_iter().rev() {
            merge(&mut c.devices, d)
        }
    })
}

#[tauri::command]
pub fn forget_lan_device(app: AppHandle, device: Known) -> Result<(), String> {
    disable_auto_pair(app.clone(), device.clone())?;
    update(&app, |c| c.devices.retain(|d| d != &device))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopens_config_without_saving_the_pairing_link() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lan-devices.json");
        let token = "a".repeat(32);
        let peer = Connection {
            name: "PC".into(),
            link: format!("http://192.168.2.8:12345/{token}"),
        };
        assert!(remember(file.clone(), &peer).unwrap());
        assert!(!remember(file.clone(), &peer).unwrap());
        edit_file(file.clone(), |c| c.resume = true).unwrap();
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(!content.contains(&token) && !content.contains("12345"));
        let config: Config = serde_json::from_str(&content).unwrap();
        assert!(config.resume && config.devices.len() == 1);
        edit_file(file.clone(), |c| c.devices.clear()).unwrap();
        assert!(edit_file(file, |c| c.devices.is_empty()).unwrap());
    }

    #[test]
    fn history_is_bounded_and_does_not_store_credentials() {
        let mut list = Vec::new();
        for i in 1..=40 {
            merge(
                &mut list,
                Known {
                    name: "Mac".into(),
                    ip: Ipv4Addr::new(10, 0, 0, i),
                },
            );
        }
        let first = list[0].clone();
        merge(&mut list, first.clone());
        assert_eq!(list.len(), LIMIT);
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::json!({"name":"Mac","ip":"10.0.0.40"})
        );
        list[0].ip = Ipv4Addr::LOCALHOST;
        assert!(validate(&list).is_err());
    }
}
