use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;
use std::sync::Mutex;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HWND, WAIT_TIMEOUT},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::Threading::{GetCurrentProcess, OpenProcessToken, WaitForSingleObject},
    UI::{
        Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::{
            IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
        },
    },
};
use windows_sys::w;

pub fn is_admin() -> bool {
    let mut token = null_mut();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // Query this process, even when called from a webview command thread.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

// The installer requests elevation once. The runas child can only verify it,
// never request it again or fall back to a regular application window.
fn startup(
    arg: Option<&str>,
    elevated: bool,
    request: impl FnOnce() -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    match arg {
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
    let result = startup(arg.as_ref().and_then(|s| s.to_str()), is_admin(), || {
        launch_elevated(null_mut())
    });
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
        let running = WaitForSingleObject(process, 500) == WAIT_TIMEOUT;
        CloseHandle(process);
        if !running {
            return Err("管理员进程未正常启动。");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::startup;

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
