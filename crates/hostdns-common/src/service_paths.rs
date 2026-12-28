//! Well-known locations shared by the installed system service and the GUI.
//! 已安装的系统服务与桌面 GUI 共同约定的固定位置。

use std::path::PathBuf;

/// macOS LaunchDaemon label. / macOS LaunchDaemon 标识。
pub const SERVICE_LABEL: &str = "com.hostdns.core";
/// Linux systemd unit name. / Linux systemd 单元名。
pub const LINUX_UNIT_NAME: &str = "hostdns-core.service";

/// IPC socket of the installed system service (`None` on Windows, which uses a
/// fixed named pipe). / 系统服务的 IPC 套接字（Windows 使用固定命名管道，返回 `None`）。
pub fn system_socket_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from("/var/run/hostdns/core.sock"))
    } else if cfg!(target_os = "linux") {
        Some(PathBuf::from("/run/hostdns/core.sock"))
    } else {
        None
    }
}

/// Configuration directory of the installed system service.
/// 系统服务使用的配置目录。
pub fn service_config_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/Application Support/HostDNS"))
    } else if cfg!(target_os = "linux") {
        Some(PathBuf::from("/var/lib/hostdns"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("ProgramData").map(|dir| PathBuf::from(dir).join("HostDNS"))
    } else {
        None
    }
}

/// Where the service binary is copied to: only administrators can write there, so
/// a normal program cannot replace what runs with elevated rights.
/// 服务程序的安装位置：仅管理员可写，普通程序无法替换以高权限运行的文件。
pub fn service_binary_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/PrivilegedHelperTools").join(SERVICE_LABEL))
    } else if cfg!(target_os = "linux") {
        Some(PathBuf::from("/usr/local/lib/hostdns/hostdns-core"))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("ProgramFiles")
            .map(|dir| PathBuf::from(dir).join("HostDNS").join("hostdns-core.exe"))
    } else {
        None
    }
}

/// File whose presence means the system service is installed.
/// 存在即表示系统服务已安装的文件。
pub fn system_service_marker() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Library/LaunchDaemons").join(format!("{SERVICE_LABEL}.plist")))
    } else if cfg!(target_os = "linux") {
        Some(PathBuf::from("/etc/systemd/system").join(LINUX_UNIT_NAME))
    } else if cfg!(target_os = "windows") {
        service_config_dir().map(|dir| dir.join("service.installed"))
    } else {
        None
    }
}

pub fn system_service_installed() -> bool {
    system_service_marker().is_some_and(|path| path.exists())
}
