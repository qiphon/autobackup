#[cfg(target_os = "android")]
mod album_worker;
mod auth_storage;
mod baidu_auth;
mod browser;
mod browser_download;
mod config_backup;
mod cast;
mod drive;
mod file_backup;
mod lan;
mod lan_sharing;
mod input;
#[cfg(desktop)]
mod input_desktop;
#[cfg(desktop)]
mod input_edge;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod mac_folder;
mod permissions;
mod update;
mod log_store;
mod system_log;

#[tauri::command]
async fn television_mode(app: tauri::AppHandle) -> bool {
    #[cfg(target_os = "android")]
    {
        let result: Result<serde_json::Value, _> = tauri_plugin_autobackup_permissions::handle(&app)
            .run_mobile_plugin_async("televisionMode", serde_json::json!({}))
            .await;
        result.ok().and_then(|v| v["tv"].as_bool()).unwrap_or(false)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        false
    }
}

#[tauri::command]
fn supports_file_backup() -> bool {
    cfg!(target_os = "android")
}

#[tauri::command]
fn supports_mac_folder_backup() -> bool {
    cfg!(target_os = "macos")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_autobackup_permissions::init());
    builder
        .plugin(tauri_plugin_opener::init())
        .manage(drive::Preview::default())
        .register_asynchronous_uri_scheme_protocol("drive", drive::protocol)
        .manage(baidu_auth::AuthSession::default())
        .manage(browser::BrowserDownloads::default())
        .manage(update::Updater::default())
        .manage(config_backup::ConfigUpload::default())
        .manage(lan::Transfer::default())
        .manage(input::Input::default())
        .manage(cast::Cast::default())
        .manage(lan_sharing::Nearby::default())
        .invoke_handler(tauri::generate_handler![
            system_log::write_system_log,
            system_log::read_system_log,
            baidu_auth::baidu_auth_status,
            television_mode,
            browser::open_browser,
            browser::browser_bookmarks,
            browser::bookmark_title,
            browser::open_download_folder,
            update::update_info,
            update::check_update,
            update::install_update,
            update::update_progress,
            #[cfg(target_os = "android")]
            update::reset_update,
            #[cfg(target_os = "android")]
            update::finish_update,
            browser::browser_downloads,
            browser::cancel_browser_download,
            browser::retry_browser_download,
            baidu_auth::baidu_start_device_auth,
            baidu_auth::baidu_open_device_page,
            baidu_auth::baidu_poll_device_auth,
            baidu_auth::baidu_reset_auth,
            permissions::backup_permissions,
            config_backup::backup_configuration,
            config_backup::read_cloud_config,
            config_backup::restore_cloud_name,
            supports_file_backup,
            supports_mac_folder_backup,
            #[cfg(target_os = "macos")]
            mac_folder::mac_folder_backup,
            drive::drive_list,
            drive::drive_thumbnail,
            drive::drive_delete,
            drive::drive_download,
            drive::drive_preview,
            #[cfg(target_os = "android")]
            drive::drive_native_video,
            drive::drive_close,
            file_backup::list_file_backups,
            #[cfg(target_os = "android")]
            album_worker::media_backup,
            #[cfg(target_os = "android")]
            baidu_auth::local_profile,
            #[cfg(target_os = "android")]
            baidu_auth::profile_history,
            #[cfg(target_os = "android")]
            file_backup::android::select_backup_sources,
            #[cfg(target_os = "android")]
            file_backup::android::upload_backup_file,
            #[cfg(target_os = "android")]
            file_backup::android::download_backup_file,
            lan::lan_start,
            lan::lan_stop,
            lan::lan_status,
            lan::lan_history,
            lan::lan_send,
            lan::lan_download,
            lan::lan_web_messages,
            lan::lan_web_send,
            lan::lan_web_begin,
            lan::lan_web_append,
            lan_sharing::lan_sharing_start,
            lan_sharing::lan_sharing_stop,
            lan_sharing::lan_sharing_status,
            lan_sharing::lan_sharing_connect,
            lan_sharing::lan_sharing_disconnect,
            lan_sharing::lan_scan_pair,
            lan_sharing::lan_sharing_clipboard,
            #[cfg(desktop)]
            input_edge::edge_open,
            #[cfg(desktop)]
            input_edge::edge_cross,
            #[cfg(desktop)]
            input_edge::edge_close,
            input::input_allow,
            input::input_status,
            input::input_revoke,
            input::input_send,
            input::input_settings,
            cast::screen_platform,
            cast::screen_start,
            cast::screen_stop,
            cast::screen_frame,
            cast::screen_read,
            cast::screen_active,
            lan_sharing::lan_sharing_files
        ])
        .run(tauri::generate_context!())
        .expect("failed to run AutoBackup");
}
