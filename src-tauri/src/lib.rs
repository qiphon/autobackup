mod baidu_auth;
mod lan;
mod permissions;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_autobackup_permissions::init());
    builder
        .plugin(tauri_plugin_opener::init())
        .manage(baidu_auth::AuthSession::default())
        .manage(lan::Transfer::default())
        .invoke_handler(tauri::generate_handler![
            baidu_auth::baidu_auth_status,
            baidu_auth::baidu_redirect_uri,
            baidu_auth::baidu_start_auth,
            baidu_auth::baidu_finish_auth,
            baidu_auth::baidu_reset_auth,
            permissions::backup_permissions,
            lan::lan_start,
            lan::lan_stop,
            lan::lan_status,
            lan::lan_history,
            lan::lan_send,
            lan::lan_download
        ])
        .run(tauri::generate_context!())
        .expect("failed to run AutoBackup");
}
