//! Install, update and remove the system service from the app. The privileged part
//! runs `hostdns-core service …` once, after the operating system asked the user.
//! 在应用内安装、更新与移除系统服务；提权部分只执行一次 `hostdns-core service …`，
//! 并由操作系统向用户请求授权。

use crate::commands::{cache_and_refresh_tray, expect_state};
use crate::core_client::{find_core_binary, CoreClient};
use hostdns_common::{AppConfig, IpcRequest};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State};

/// How long a freshly installed service may take to answer. / 新安装的服务最长应答等待时间。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const CANCELLED: &str = "已取消授权，没有做任何改动";

/// Shared by the service commands. / 服务命令共用的状态。
pub struct ServiceAdmin {
    /// Rules of the core started by the app. / 由应用拉起的核心所用的配置目录。
    config_dir: PathBuf,
    /// False when paths are overridden, where the service is never used.
    /// 路径被环境变量覆盖时为假，此时不使用系统服务。
    available: bool,
    busy: tokio::sync::Mutex<()>,
}

impl ServiceAdmin {
    pub fn new(config_dir: PathBuf, available: bool) -> Self {
        Self {
            config_dir,
            available,
            busy: tokio::sync::Mutex::new(()),
        }
    }

    fn installed(&self) -> bool {
        self.available && hostdns_common::system_service_installed()
    }

    fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemServiceInfo {
    pub installed: bool,
    pub can_install: bool,
    /// Versions this app expects from the core. / 当前应用期望的核心版本。
    pub app_version: String,
    pub ipc_version: String,
}

#[tauri::command]
pub async fn get_system_service(
    admin: State<'_, ServiceAdmin>,
) -> Result<SystemServiceInfo, String> {
    Ok(SystemServiceInfo {
        installed: admin.installed(),
        can_install: admin.available,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        ipc_version: hostdns_common::IPC_VERSION.to_string(),
    })
}

/// Install the service, or replace an installed one with the version of this app.
/// 安装系统服务；已安装时更新为当前应用自带的版本。
#[tauri::command]
pub async fn install_system_service(
    app: AppHandle,
    client: State<'_, CoreClient>,
    admin: State<'_, ServiceAdmin>,
) -> Result<(), String> {
    let _busy = begin(&admin)?;
    let binary = core_binary()?;
    let user = run_blocking(current_user).await?;
    let mut args = vec![
        "service".to_string(),
        "install".to_string(),
        "--binary".to_string(),
        path_arg(&binary),
        "--allow-user".to_string(),
        user,
    ];
    let hold = client.hold();
    if !admin.installed() {
        let config = admin.config_file();
        if config.exists() {
            args.push("--import-config".to_string());
            args.push(path_arg(&config));
        }
        // Frees port 53 and finishes writing the rules. / 释放 53 端口并写完规则。
        client.stop_managed_core().await;
    }
    run_blocking(move || run_elevated(&binary, &args, "HostDNS 需要安装系统服务。")).await?;
    drop(hold);
    wait_until_ready(&app, &client).await
}

/// Remove the service and keep its rules for the core started by the app.
/// Returns a notice when something needs the user's attention.
/// 移除系统服务，并把规则留给应用自带的核心使用；需要用户留意时返回提示。
#[tauri::command]
pub async fn uninstall_system_service(
    app: AppHandle,
    client: State<'_, CoreClient>,
    admin: State<'_, ServiceAdmin>,
) -> Result<Option<String>, String> {
    let _busy = begin(&admin)?;
    let binary = core_binary()?;
    let config_file = admin.config_file();
    let staged = config_file.with_extension("json.from-service");
    let state = match client.request(IpcRequest::GetState).await {
        Ok(response) => expect_state(response).ok(),
        Err(_) => None,
    };
    let has_rules = match state {
        Some(state) => {
            stage_config(state.config, &config_file, &staged)
                .map_err(|err| format!("无法保存规则，未卸载：{err}"))?;
            true
        }
        None => false,
    };

    let hold = client.hold();
    let args = vec!["service".to_string(), "uninstall".to_string()];
    let result =
        run_blocking(move || run_elevated(&binary, &args, "HostDNS 需要卸载系统服务。")).await;
    if let Err(err) = result {
        let _ = std::fs::remove_file(&staged);
        return Err(err);
    }
    let notice = if has_rules {
        commit_config(&staged, &config_file).err().map(|err| {
            format!(
                "服务已卸载，但规则没有恢复到应用中（{err}），副本位于 {}",
                staged.display()
            )
        })
    } else {
        Some("服务已卸载。当时无法连接服务，应用中显示的是安装服务前的规则".to_string())
    };
    drop(hold);
    wait_until_ready(&app, &client).await?;
    Ok(notice)
}

fn begin<'a>(admin: &'a ServiceAdmin) -> Result<tokio::sync::MutexGuard<'a, ()>, String> {
    if !admin.available {
        return Err("已通过环境变量指定配置目录，无法使用系统服务".to_string());
    }
    admin
        .busy
        .try_lock()
        .map_err(|_| "正在处理系统服务，请稍候".to_string())
}

fn core_binary() -> Result<PathBuf, String> {
    let path = find_core_binary().ok_or_else(|| "未找到 hostdns-core 可执行文件".to_string())?;
    // The elevated process starts in another directory. / 提权进程的工作目录不同。
    std::path::absolute(&path).map_err(|err| format!("{}: {err}", path.display()))
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

async fn run_blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|err| err.to_string())?
}

async fn wait_until_ready(app: &AppHandle, client: &CoreClient) -> Result<(), String> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        if let Ok(response) = client.request(IpcRequest::GetState).await {
            let snapshot = expect_state(response)?;
            cache_and_refresh_tray(app, &snapshot);
            return Ok(());
        }
        if Instant::now() >= deadline {
            let reason = client.connection().await.message.unwrap_or_default();
            return Err(format!("操作已完成，但暂时无法连接核心服务。{reason}"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Write the service's rules next to the app's own config file.
/// 把服务中的规则写到应用配置文件旁。
fn stage_config(mut config: AppConfig, current: &Path, staged: &Path) -> std::io::Result<()> {
    // The service always uses port 53; go back to the port used without it.
    // 服务固定使用 53 端口；恢复未安装服务时使用的端口。
    let previous = std::fs::read(current)
        .ok()
        .and_then(|data| serde_json::from_slice::<AppConfig>(&data).ok());
    if let Some(previous) = previous {
        config.dns_port = previous.dns_port;
        config.auto_start = previous.auto_start;
    }
    if let Some(parent) = staged.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(&config).map_err(std::io::Error::other)?;
    std::fs::write(staged, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Put the staged rules in place, keeping a backup of the old file.
/// 启用暂存的规则，并备份原文件。
fn commit_config(staged: &Path, current: &Path) -> std::io::Result<()> {
    if current.exists() {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let backup = current.with_extension(format!("json.before-uninstall-{seconds}"));
        std::fs::rename(current, backup)?;
    }
    std::fs::rename(staged, current)
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

/// Turn the outcome of the elevated command into a message for the user.
/// 将提权命令的结果转换为给用户的提示。
fn check_outcome(output: &Output, cancelled: bool, stderr: &str) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    if cancelled {
        return Err(CANCELLED.to_string());
    }
    if stderr.contains("unexpected argument") {
        // An older core rejects options this app passes. / 旧版核心不认识当前应用传入的参数。
        return Err(
            "核心程序与界面版本不一致，请重新构建核心（pnpm sidecar:dev）后重启应用".to_string(),
        );
    }
    Err(if stderr.is_empty() {
        format!("安装程序异常退出（{}）", output.status)
    } else {
        stderr.to_string()
    })
}

/// Quote one word for `/bin/sh`. / 为 `/bin/sh` 引用单个参数。
#[cfg(any(target_os = "macos", test))]
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// Strip what osascript adds around the command's own error output.
/// 去除 osascript 在命令错误输出前后附加的内容。
#[cfg(any(target_os = "macos", test))]
fn osascript_message(stderr: &str) -> &str {
    let text = stderr
        .split_once("execution error: ")
        .map_or(stderr, |(_, rest)| rest)
        .trim();
    match text.rsplit_once(" (") {
        Some((message, code))
            if code
                .strip_suffix(')')
                .is_some_and(|code| code.parse::<i32>().is_ok()) =>
        {
            message.trim()
        }
        _ => text,
    }
}

#[cfg(target_os = "macos")]
fn run_elevated(binary: &Path, args: &[String], prompt: &str) -> Result<(), String> {
    let mut command = shell_quote(&path_arg(binary));
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    // Command and prompt are passed as arguments, never spliced into the script.
    // 命令与提示以参数传入，不拼接到脚本中。
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges",
        ])
        .args(["-e", "end run"])
        .arg(command)
        .arg(prompt)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("无法请求系统授权：{err}"))?;
    let stderr = stderr_text(&output);
    check_outcome(
        &output,
        stderr.contains("(-128)"),
        osascript_message(&stderr),
    )
}

#[cfg(target_os = "linux")]
fn run_elevated(binary: &Path, args: &[String], _prompt: &str) -> Result<(), String> {
    let output = Command::new("pkexec")
        .arg(binary)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("无法请求系统授权（需要 pkexec）：{err}"))?;
    let cancelled = matches!(output.status.code(), Some(126 | 127));
    check_outcome(&output, cancelled, &stderr_text(&output))
}

#[cfg(windows)]
fn hidden(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
    command
}

#[cfg(windows)]
fn run_elevated(binary: &Path, args: &[String], _prompt: &str) -> Result<(), String> {
    // Reported by Windows when the user declines. / 用户拒绝授权时 Windows 返回的错误码。
    const ERROR_CANCELLED: i32 = 1223;
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        try { \
            $p = Start-Process -FilePath $env:HOSTDNS_ELEVATED_FILE \
                -ArgumentList $env:HOSTDNS_ELEVATED_ARGS \
                -Verb RunAs -Wait -PassThru -WindowStyle Hidden; \
            exit $p.ExitCode \
        } catch { exit 1223 }";
    // Windows paths cannot contain quotes. / Windows 路径不允许包含引号。
    let arguments: Vec<String> = args.iter().map(|arg| format!("\"{arg}\"")).collect();
    let output = hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("HOSTDNS_ELEVATED_FILE", binary)
        .env("HOSTDNS_ELEVATED_ARGS", arguments.join(" "))
        .output()
        .map_err(|err| format!("无法请求系统授权：{err}"))?;
    let cancelled = output.status.code() == Some(ERROR_CANCELLED);
    check_outcome(&output, cancelled, &stderr_text(&output))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn run_elevated(_binary: &Path, _args: &[String], _prompt: &str) -> Result<(), String> {
    Err("当前系统不支持系统服务".to_string())
}

/// UID of the desktop user, the only one the service will accept.
/// 桌面用户的 UID；服务只接受该用户的连接。
#[cfg(unix)]
fn current_user() -> Result<String, String> {
    let output = Command::new("/usr/bin/id")
        .arg("-u")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("无法识别当前用户：{err}"))?;
    let user = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if user.is_empty() || !user.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("无法识别当前用户".to_string());
    }
    Ok(user)
}

/// SID of the desktop user, the only one the service will accept.
/// 桌面用户的 SID；服务只接受该用户的连接。
#[cfg(windows)]
fn current_user() -> Result<String, String> {
    let output = hidden("whoami.exe")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|err| format!("无法识别当前用户：{err}"))?;
    // "domain\name","S-1-5-21-…"; the name may use a local code page.
    // 用户名可能使用本地代码页，只取 SID。
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .rsplit(',')
        .next()
        .map(|sid| sid.trim_matches('"').to_string())
        .filter(|sid| sid.starts_with("S-1-"))
        .ok_or_else(|| "无法识别当前用户".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_words_are_quoted() {
        assert_eq!(shell_quote("/A pp/core"), "'/A pp/core'");
        assert_eq!(shell_quote("a'; rm -rf /"), r"'a'\''; rm -rf /'");
    }

    #[test]
    fn osascript_noise_is_removed() {
        assert_eq!(
            osascript_message("64:80: execution error: 端口被占用 (1)"),
            "端口被占用"
        );
        assert_eq!(
            osascript_message("execution error: 绑定失败 (UDP) (1)"),
            "绑定失败 (UDP)"
        );
        assert_eq!(osascript_message("其他错误"), "其他错误");
    }

    #[test]
    fn rules_return_from_the_service_with_the_local_port() {
        let dir = std::env::temp_dir().join(format!("hostdns-admin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let current = dir.join("config.json");
        let staged = dir.join("config.json.from-service");
        let old = AppConfig {
            dns_port: 15353,
            ..AppConfig::default()
        };
        std::fs::write(&current, serde_json::to_vec(&old).unwrap()).unwrap();
        let service = AppConfig {
            dns_port: 53,
            ttl_seconds: 7,
            ..AppConfig::default()
        };
        stage_config(service, &current, &staged).unwrap();
        commit_config(&staged, &current).unwrap();
        let restored: AppConfig =
            serde_json::from_slice(&std::fs::read(&current).unwrap()).unwrap();
        assert_eq!(restored.dns_port, 15353);
        assert_eq!(restored.ttl_seconds, 7);
        assert!(!staged.exists());
        // The old file is kept as a backup. / 原文件保留为备份。
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
