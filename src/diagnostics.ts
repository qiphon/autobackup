import { invoke as native, type InvokeArgs } from "@tauri-apps/api/core";
export { convertFileSrc } from "@tauri-apps/api/core";

// Never forward IPC arguments, results, exception messages or URLs.
export function record(event: string, state = "ok") {
  if ("__TAURI_INTERNALS__" in window) {
    void native("write_system_log", { event, state }).catch(() => {});
  }
}

const operations = new Set([
  "baidu_start_device_auth", "baidu_reset_auth", "backup_configuration", "read_cloud_config",
  "media_backup", "upload_backup_file", "download_backup_file", "mac_folder_backup", "backup_permissions",
  "drive_list", "drive_preview", "drive_cache_video", "drive_download", "drive_delete", "drive_native_video",
  "check_update", "install_update", "reset_update", "finish_update",
  "lan_sharing_start", "lan_sharing_connect", "lan_sharing_files", "lan_send", "lan_download",
  "screen_start", "screen_stop", "open_browser", "retry_browser_download",
]);

export function invoke<T>(command: string, args?: InvokeArgs): Promise<T> {
  const trace = operations.has(command) && (command !== "media_backup" || !!(args && "mode" in args && args.mode)) && !(args && "action" in args && args.action === "status");
  if (trace) record(command, "start");
  const task = args === undefined ? native<T>(command) : native<T>(command, args);
  if (trace) void task.then(() => record(command), () => record(command, "error"));
  return task;
}
