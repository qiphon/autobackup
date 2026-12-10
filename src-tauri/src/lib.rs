mod baidu_auth;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(baidu_auth::AuthSession::default())
        .invoke_handler(tauri::generate_handler![
            baidu_auth::baidu_auth_status,
            baidu_auth::baidu_start_auth,
            baidu_auth::baidu_finish_auth,
            baidu_auth::baidu_reset_auth
        ])
        .run(tauri::generate_context!())
        .expect("failed to run AutoBackup");
}
