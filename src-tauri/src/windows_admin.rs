use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, HWND, WAIT_TIMEOUT},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{
        EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, OpenProcessToken, SetEvent,
        WaitForSingleObject,
    },
    UI::{
        Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::{
            GetWindowThreadProcessId, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_OK, MB_YESNO,
            MessageBoxW, SW_SHOWNORMAL, SetForegroundWindow, SetWindowTextW,
        },
    },
};
use windows_sys::w;

pub fn status() -> Option<bool> {
    // Always check the application process, even on a WebView command thread.
    unsafe { process_elevation(GetCurrentProcess()) }
}

pub fn is_admin() -> bool {
    status() == Some(true)
}

fn process_elevation(process: HANDLE) -> Option<bool> {
    let mut token = null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        (ok != 0 && size as usize == size_of::<TOKEN_ELEVATION>())
            .then_some(elevation.TokenIsElevated != 0)
    }
}

// The installer owns the event. It is only a readiness notification, never
// evidence of privilege or a source of arguments for a privileged operation.
static SETUP_ACK: OnceLock<bool> = OnceLock::new();

fn setup_id(flag: Option<&str>, value: Option<&str>) -> Option<u32> {
    if flag != Some("--require-admin") {
        return None;
    }
    let id = value?.strip_prefix("--setup=")?.parse::<u32>().ok()?;
    (id != 0).then_some(id)
}

fn installer() -> Option<u32> {
    let mut args = std::env::args_os().skip(1);
    setup_id(args.next()?.to_str(), args.next()?.to_str())
}

pub fn main_window_ready(window: HWND) {
    let mut owner = 0;
    // No acknowledgement until Tauri has created this process's actual main
    // HWND and we can independently verify its primary token.
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    if owner != std::process::id() || !is_admin() {
        return;
    }
    unsafe { SetWindowTextW(window, w!("AutoBackup · 管理员")) };
    if let Some(id) = installer() {
        // The installer may have replaced a different copy of the app.
        // Ask Windows to foreground this verified window, never a title match.
        unsafe { SetForegroundWindow(window) };
        let name: Vec<_> = format!(r"Local\AutoBackup.Setup.{id}")
            .encode_utf16()
            .chain([0])
            .collect();
        let success = unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if event.is_null() {
                false
            } else {
                let sent = SetEvent(event);
                CloseHandle(event);
                sent != 0
            }
        };
        let _ = SETUP_ACK.set(success);
    }
}

pub fn launch_description() -> String {
    let origin = if installer().is_some() {
        match SETUP_ACK.get() {
            Some(true) => "安装器请求管理员启动，已确认主窗口",
            Some(false) => "安装器请求管理员启动，主窗口回执失败",
            None => "安装器请求管理员启动，主窗口未确认",
        }
    } else {
        match std::env::args_os()
            .nth(1)
            .as_deref()
            .and_then(|a| a.to_str())
        {
            Some("--require-admin" | "--run-as-admin") => "请求管理员启动",
            _ => "常规启动",
        }
    };
    let token = match status() {
        Some(true) => "管理员权限",
        Some(false) => "普通权限",
        None => "无法读取进程权限",
    };
    format!("{origin} · PID {} · {token}", std::process::id())
}

// Keep compatibility with older installers. The new installer uses runas
// directly, so only a verified --require-admin process may open its window.
fn startup(
    arg: Option<&str>,
    elevated: bool,
    request: impl FnOnce() -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    match arg {
        Some("--setup-admin") => {
            request()?;
            Ok(false)
        }
        Some("--run-as-admin") if !elevated => {
            request()?;
            Ok(false)
        }
        Some("--require-admin") if !elevated => Err("Windows 未授予管理员权限，应用未启动。"),
        _ => Ok(true),
    }
}

pub fn start_app() -> bool {
    let arg = std::env::args_os().nth(1);
    let arg = arg.as_deref().and_then(|s| s.to_str());
    let result = startup(arg, is_admin(), || launch_elevated(null_mut()));
    if arg == Some("--setup-admin") {
        // Report failure to the finish page, which owns the error dialog.
        std::process::exit(if matches!(result, Ok(false)) { 0 } else { 1 });
    }
    match result {
        Ok(start) => start,
        Err(error) => {
            let message: Vec<_> = error.encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(
                    null_mut(),
                    message.as_ptr(),
                    w!("AutoBackup · 以管理员身份启动"),
                    MB_OK | MB_ICONWARNING,
                );
            }
            false
        }
    }
}

pub fn restart(owner: HWND) -> Result<(), String> {
    static STARTED: Mutex<bool> = Mutex::new(false);
    let mut started = STARTED.try_lock().map_err(|_| "正在请求管理员权限。")?;
    if *started || is_admin() {
        return Err("已启动管理员模式，无需重复操作。".into());
    }
    let confirmed = unsafe {
        MessageBoxW(
            owner,
            w!(
                "重启会中断传输和共享。整个 AutoBackup 将以管理员身份运行，已授权的设备也能操作管理员窗口。请先保存工作，仅允许可信设备连接。是否继续？"
            ),
            w!("AutoBackup · 以管理员身份重启"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
        )
    };
    if confirmed != IDYES {
        return Err("已取消重启。".into());
    }
    launch_elevated(owner)?;
    *started = true;
    Ok(())
}

fn launch_elevated(owner: HWND) -> Result<(), &'static str> {
    // Never accept an executable, arguments or a working directory from the webview.
    let exe = std::env::current_exe().map_err(|_| "无法定位当前应用。")?;
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        hwnd: owner,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: path.as_ptr(),
        lpParameters: w!("--require-admin"),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // The installer request runs before the first window is created (null owner).
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED {
                "已取消系统授权。"
            } else {
                "系统未能启动管理员模式，请检查账户权限或系统策略。"
            });
        }
        let process = info.hProcess;
        if process.is_null() {
            return Err("无法确认管理员进程。");
        }
        // ShellExecuteExW success alone says nothing about the privilege of
        // the new process. Check the exact handle returned by runas, never
        // a process found by image name or a previously opened window.
        let running = WaitForSingleObject(process, 500) == WAIT_TIMEOUT;
        let elevated = process_elevation(process);
        CloseHandle(process);
        if !running {
            return Err("管理员进程未正常启动。");
        }
        if elevated != Some(true) {
            return Err("未能确认新进程的管理员权限。请在应用设置中检查运行权限。");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{setup_id, startup};

    #[test]
    fn setup_ack_requires_the_admin_only_flag_and_a_valid_numeric_id() {
        let flag = Some("--require-admin");
        assert_eq!(setup_id(flag, Some("--setup=5264")), Some(5264));
        assert_eq!(setup_id(None, Some("--setup=5264")), None);
        for bad in [
            "--setup=0",
            "--setup=4294967296",
            "--setup=-1",
            "--setup=other",
            "5264",
        ] {
            assert_eq!(setup_id(flag, Some(bad)), None);
        }
        assert!(startup(flag, false, || panic!()).is_err());
        assert_eq!(startup(flag, true, || panic!()), Ok(true));
    }

    #[test]
    fn setup_waits_only_for_a_verified_child_even_when_setup_is_elevated() {
        for elevated in [false, true] {
            let mut requested = false;
            let opened = startup(Some("--setup-admin"), elevated, || {
                requested = true;
                Ok(())
            });
            assert!(requested);
            assert_eq!(opened, Ok(false));
            for error in ["cancelled", "not elevated", "exited"] {
                assert_eq!(
                    startup(Some("--setup-admin"), elevated, || Err(error)),
                    Err(error)
                );
            }
        }
    }

    #[test]
    fn normal_and_already_elevated_launches_do_not_prompt() {
        for (arg, elevated) in [
            (None, false),
            (Some("--other"), false),
            (Some("--run-as-admin"), true),
            (Some("--require-admin"), true),
        ] {
            assert_eq!(startup(arg, elevated, || panic!()), Ok(true));
        }
    }

    #[test]
    fn only_the_elevated_child_can_open_the_app_after_an_admin_request() {
        let mut requested = false;
        let start = startup(Some("--run-as-admin"), false, || {
            requested = true;
            Ok(())
        });
        assert!(requested);
        assert_eq!(start, Ok(false));
        assert!(startup(Some("--require-admin"), false, || panic!()).is_err());
    }

    #[test]
    fn cancellation_does_not_open_a_regular_window() {
        let start = startup(Some("--run-as-admin"), false, || Err("cancelled"));
        assert_eq!(start, Err("cancelled"));
    }
}
