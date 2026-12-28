//! Windows Service Control Manager integration.
//! Windows 服务控制管理器（SCM）集成。

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use tokio::sync::Notify;
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

use crate::service::WINDOWS_SERVICE_NAME;

/// Time SCM should allow for restoring system DNS while stopping (ms).
/// 停止时留给恢复系统 DNS 的时间（毫秒）。
const STOP_WAIT_HINT_MS: u32 = 20_000;

static BODY: OnceLock<fn() -> i32> = OnceLock::new();
static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static STOP: Notify = Notify::const_new();

fn service_name() -> Vec<u16> {
    WINDOWS_SERVICE_NAME.encode_utf16().chain(Some(0)).collect()
}

fn report(state: u32, exit_code: i32) {
    let handle = STATUS_HANDLE.load(Ordering::Acquire);
    if handle.is_null() {
        return;
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: if exit_code == 0 {
            NO_ERROR
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR
        },
        dwServiceSpecificExitCode: exit_code as u32,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_STOP_PENDING {
            STOP_WAIT_HINT_MS
        } else {
            0
        },
    };
    // SAFETY: `handle` came from RegisterServiceCtrlHandlerExW; `status` is a valid local.
    unsafe {
        SetServiceStatus(handle, &status);
    }
}

unsafe extern "system" fn control_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING, 0);
            // `notify_one` stores a permit, so a stop during startup is not lost.
            // `notify_one` 会保留许可，启动过程中的停止请求不会丢失。
            STOP.notify_one();
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = service_name();
    let handle =
        RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control_handler), null_mut());
    if handle.is_null() {
        return;
    }
    STATUS_HANDLE.store(handle, Ordering::Release);
    report(SERVICE_RUNNING, 0);
    let code = BODY.get().map(|body| body()).unwrap_or(1);
    report(SERVICE_STOPPED, code);
}

/// Hand the main thread to SCM and run `body` as the service; blocks until stopped.
/// 将主线程交给 SCM 并以服务方式运行 `body`，阻塞至服务停止。
pub fn run(body: fn() -> i32) -> Result<(), String> {
    let _ = BODY.set(body);
    let mut name = service_name();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: `table` is null-terminated and outlives this blocking call.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(format!(
            "连接 Windows 服务管理器失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Resolves when SCM asks the service to stop. / SCM 请求停止服务时完成。
pub async fn stop_requested() {
    STOP.notified().await;
}
