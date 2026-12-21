use crate::log_store;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::Manager;

fn directory(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("logs"))
        .map_err(|_| "无法访问日志目录".to_owned())
}

#[tauri::command]
pub async fn write_system_log(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    event: String,
    state: String,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("无权访问日志".into());
    }
    let label = match event.as_str() {
        "startup" => "应用启动",
        "frontend" => "界面异常",
        "baidu_start_device_auth" => "申请百度授权",
        "baidu_reset_auth" => "重置百度授权",
        "backup_configuration" => "备份配置",
        "read_cloud_config" => "读取云端配置",
        "media_backup" => "相册自动备份设置",
        "upload_backup_file" => "上传备份",
        "download_backup_file" => "恢复文件",
        "mac_folder_backup" => "Mac 文件夹备份",
        "backup_permissions" => "备份权限与任务",
        "drive_list" => "网盘列表",
        "drive_cache_video" => "视频本地缓存",
        "drive_preview" => "获取预览链接",
        "drive_delete" => "删除网盘文件",
        "drive_download" => "网盘下载",
        "drive_native_video" => "系统播放器",
        "drive_image" => "图片加载",
        "erika" => "liberika 默认解码",
        "erika_software" => "liberika 软件解码",
        "check_update" => "检查更新",
        "install_update" => "启动更新",
        "reset_update" => "重置更新",
        "finish_update" => "校验与安装",
        "update_progress" => "更新下载",
        "lan_sharing_start" => "启动共享",
        "lan_sharing_connect" => "局域网配对",
        "lan_sharing_files" | "lan_send" => "局域网发送",
        "lan_download" => "局域网接收",
        "screen_start" => "启动投屏",
        "screen_stop" => "停止投屏",
        "open_browser" => "打开浏览器",
        "retry_browser_download" => "重试浏览器下载",
        _ => return Err("未知日志事件".into()),
    };
    let status = match state.as_str() {
        "start" => "开始",
        "ok" => "完成",
        "error" => "失败",
        "reuse" => "完成（增量复用）",
        "full" => "完成（全量下载）",
        "加载超时"
        | "无法读取视频流"
        | "音频解码失败"
        | "视频解码失败"
        | "打开视频失败"
        | "渲染器初始化失败"
        | "内核初始化完成"
        | "视频信息读取完成"
        | "已显示首帧" => state.as_str(),
        _ => return Err("未知日志状态".into()),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let line = format!("{now} {} {label} · {status}", std::env::consts::OS);
    log_store::append(&directory(&app)?, &line).map_err(|_| "日志写入失败".into())
}

#[tauri::command]
pub async fn read_system_log(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    offset: u64,
) -> Result<(String, Option<u64>), String> {
    if webview.label() != "main" {
        return Err("无权访问日志".into());
    }
    log_store::page(&directory(&app)?, offset).map_err(|_| "无法读取系统日志".into())
}
