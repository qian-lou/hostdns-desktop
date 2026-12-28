//! System service integration: install, uninstall and status for `hostdns-core`.
//! 系统服务集成：`hostdns-core` 的安装、卸载与状态查询。
//!
//! macOS uses a LaunchDaemon plist, Linux uses a systemd unit with
//! `CAP_NET_BIND_SERVICE`, and Windows registers a service plus firewall rules.
//! macOS 使用 LaunchDaemon，Linux 使用带 `CAP_NET_BIND_SERVICE` 的 systemd 单元，
//! Windows 注册服务并配置防火墙规则。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::observability::now_ms;
use crate::state::save_config_file;
use hostdns_common::AppConfig;

pub use hostdns_common::{LINUX_UNIT_NAME, SERVICE_LABEL};

/// Windows service name. / Windows 服务名。
pub const WINDOWS_SERVICE_NAME: &str = "hostdns-core";
/// Diagnostic HTTP port allowed through the Windows firewall. / Windows 防火墙放行的诊断端口。
pub const DIAG_HTTP_PORT: u16 = 5380;

/// How long a running service may take to stop before it is replaced.
/// 替换服务前等待其停止的最长时间。
const STOP_TIMEOUT: Duration = Duration::from_secs(25);
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Largest rule file accepted for migration. / 迁移时允许的最大配置文件。
const MAX_IMPORT_BYTES: u64 = 64 * 1024 * 1024;

/// Result of a service install/uninstall/status operation. / 服务操作结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub platform: String,
    pub installed: bool,
    pub running: bool,
    pub unit_path: Option<String>,
    pub detail: String,
}

/// Options for installing the core daemon as a system service. / 安装核心守护服务参数。
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub binary: PathBuf,
    pub config_dir: PathBuf,
    /// User allowed to control the service: UID on Unix, SID on Windows.
    /// 允许控制服务的用户：Unix 为 UID，Windows 为 SID。
    pub allowed_user: Option<String>,
    /// The user's own config file, migrated unless the service has newer rules.
    /// 用户自己的配置文件；服务中没有更新的规则时迁移过去。
    pub import_config: Option<PathBuf>,
}

impl InstallOptions {
    pub fn new(binary: PathBuf, config_dir: PathBuf) -> Self {
        Self {
            binary,
            config_dir,
            allowed_user: None,
            import_config: None,
        }
    }

    pub fn with_allowed_user(mut self, user: String) -> Self {
        self.allowed_user = Some(user);
        self
    }

    pub fn with_import_config(mut self, path: Option<PathBuf>) -> Self {
        self.import_config = path;
        self
    }

    /// Daemon arguments following the binary path. / 二进制路径之后的守护进程参数。
    fn daemon_args(&self) -> Vec<String> {
        let mut args = vec![
            "--config-dir".to_string(),
            self.config_dir.to_string_lossy().to_string(),
        ];
        if let Some(socket) = hostdns_common::system_socket_path() {
            args.push("--socket".to_string());
            args.push(socket.to_string_lossy().to_string());
        }
        if let Some(user) = &self.allowed_user {
            args.push("--allow-user".to_string());
            args.push(user.clone());
        }
        args
    }
}

/// Whether `value` is a plain Windows SID such as `S-1-5-21-1-2-3-1001`.
/// 是否为普通 Windows SID 字符串。
pub fn is_valid_sid(value: &str) -> bool {
    value.strip_prefix("S-1-").is_some_and(|rest| {
        rest.split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Validate an authorized user for this platform. / 校验当前平台的授权用户格式。
pub fn is_valid_user(value: &str) -> bool {
    if cfg!(windows) {
        is_valid_sid(value)
    } else {
        value.parse::<u32>().is_ok_and(|uid| uid != 0)
    }
}

/// Detect the desktop user who is running the installer with elevated rights.
/// 识别以提权方式运行安装程序的桌面用户。
pub fn detect_installing_user() -> Option<String> {
    #[cfg(windows)]
    let user = run_command("whoami", &["/user", "/fo", "csv", "/nh"])
        .ok()?
        .trim()
        .rsplit(',')
        .next()?
        .trim_matches('"')
        .to_string();
    #[cfg(not(windows))]
    let user = std::env::var("SUDO_UID").ok()?;
    is_valid_user(&user).then_some(user)
}

fn run_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("执行 {program} 失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(format!("{program} 执行失败: {detail}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn command_succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Escape XML special characters for plist/XML output. / 转义 XML 特殊字符。
///
/// Time: O(L) Space: O(L). / 时间复杂度 O(L)，空间复杂度 O(L)。
fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Installed location of the service binary (`HOSTDNS_SERVICE_BIN` is for tests).
/// 服务程序的安装位置（`HOSTDNS_SERVICE_BIN` 供测试使用）。
fn installed_binary() -> Result<PathBuf, String> {
    std::env::var_os("HOSTDNS_SERVICE_BIN")
        .map(PathBuf::from)
        .or_else(hostdns_common::service_binary_path)
        .ok_or_else(|| "无法确定服务程序的安装位置".to_string())
}

/// Refuse a directory in which a normal user could swap the service binary.
/// 拒绝普通用户可以替换服务程序的目录。
#[cfg(unix)]
fn ensure_protected_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid is always safe.
    if unsafe { libc::geteuid() } != 0 {
        // Only tests get this far without root. / 只有测试会在非 root 下执行到这里。
        return Ok(());
    }
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("读取 {} 失败: {e}", dir.display()))?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(format!(
            "{} 可被普通用户修改，为避免服务程序被替换，已停止安装",
            dir.display()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_protected_dir(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// Write a copy of `source` next to `target`, ready to be renamed over it.
/// 在 `target` 旁写入 `source` 的副本，随后可改名替换。
fn stage_binary(source: &Path, target: &Path) -> Result<PathBuf, String> {
    // Copying bytes leaves download quarantine attributes behind.
    // 只复制内容，不带上下载隔离属性。
    let data =
        std::fs::read(source).map_err(|e| format!("读取 {} 失败: {e}", source.display()))?;
    let dir = target
        .parent()
        .ok_or_else(|| "服务程序的安装位置无效".to_string())?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("创建 {} 失败（需要管理员权限）: {e}", dir.display()))?;
    ensure_protected_dir(dir)?;
    let mut name = target.as_os_str().to_owned();
    name.push(".new");
    let staged = PathBuf::from(name);
    let _ = std::fs::remove_file(&staged);
    std::fs::write(&staged, data)
        .map_err(|e| format!("写入 {} 失败（需要管理员权限）: {e}", staged.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置 {} 权限失败: {e}", staged.display()))?;
    }
    Ok(staged)
}

/// Keep the service's rules, which may hold subscription tokens, away from other users.
/// 服务的规则中可能有订阅令牌，限制其他用户访问。
fn protect_config_dir(dir: &Path) {
    if hostdns_common::service_config_dir().as_deref() != Some(dir) {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)) {
            eprintln!("设置 {} 权限失败: {err}", dir.display());
        }
    }
    #[cfg(windows)]
    {
        // SYSTEM and Administrators: full control; Users: read only.
        // SYSTEM 与管理员完全控制，普通用户只读。
        let path = dir.to_string_lossy().to_string();
        if let Err(err) = run_command(
            "icacls",
            &[
                &path,
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
                "*S-1-5-32-545:(OI)(CI)RX",
            ],
        ) {
            eprintln!("{err}");
        }
    }
}

/// Read the config to migrate; a missing file means there is nothing to migrate.
/// 读取待迁移的配置；文件不存在表示无需迁移。
fn read_import(path: &Path) -> Result<Option<AppConfig>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("读取 {} 失败: {err}", path.display())),
    };
    if !meta.is_file() || meta.len() > MAX_IMPORT_BYTES {
        return Err(format!("{} 不是有效的规则文件", path.display()));
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    serde_json::from_str::<AppConfig>(&raw)
        .map(Some)
        .map_err(|e| format!("解析 {} 失败: {e}", path.display()))
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Migrate the user's rules into the service, keeping whichever copy is newer.
/// Returns whether the rules were migrated.
/// 将用户规则迁移到服务，保留较新的一份；返回是否执行了迁移。
fn import_config(source: &Path, mut config: AppConfig, config_dir: &Path) -> Result<bool, String> {
    let target = config_dir.join("config.json");
    if target.exists() {
        if modified(&target) >= modified(source) {
            return Ok(false);
        }
        let backup = config_dir.join(format!("config.json.before-import-{}", now_ms()));
        std::fs::rename(&target, &backup)
            .map_err(|e| format!("备份 {} 失败: {e}", target.display()))?;
    }
    // Phones can only use the standard port, which the service is allowed to bind.
    // 手机只能使用标准端口，而系统服务有权监听该端口。
    config.dns_port = 53;
    config.auto_start = true;
    config.sanitize();
    save_config_file(&target, &config)
        .map_err(|e| format!("写入 {} 失败: {e}", target.display()))?;
    Ok(true)
}

/// Poll until `stopped` holds or the stop timeout elapses. / 轮询直至服务停止或超时。
#[allow(dead_code)]
fn wait_until(stopped: impl Fn() -> bool) {
    let deadline = Instant::now() + STOP_TIMEOUT;
    while !stopped() && Instant::now() < deadline {
        std::thread::sleep(STOP_POLL_INTERVAL);
    }
}

/// Install or update the `hostdns-core` system service. / 安装或更新 hostdns-core 系统服务。
///
/// The binary is copied to a protected location first, so neither moving the app
/// nor a program running as the user can change what the service executes.
/// 先将程序复制到受保护的位置，移动应用或以用户身份运行的程序都无法改变服务执行的内容。
pub fn install(options: &InstallOptions) -> Result<ServiceInfo, String> {
    if !options.binary.is_file() {
        return Err(format!("核心二进制不存在: {}", options.binary.display()));
    }
    let target = installed_binary()?;
    let import = match &options.import_config {
        Some(path) => read_import(path)?.map(|config| (path.as_path(), config)),
        None => None,
    };
    std::fs::create_dir_all(&options.config_dir).map_err(|e| {
        format!(
            "创建配置目录 {} 失败（需要管理员权限）: {e}",
            options.config_dir.display()
        )
    })?;
    protect_config_dir(&options.config_dir);
    let staged = stage_binary(&options.binary, &target)?;

    platform_stop();
    std::fs::rename(&staged, &target)
        .map_err(|e| format!("更新 {} 失败: {e}", target.display()))?;
    let migrated = match import {
        Some((source, config)) => import_config(source, config, &options.config_dir)?,
        None => false,
    };
    let mut installed = options.clone();
    installed.binary = target;
    let mut info = platform_install(&installed)?;
    if migrated {
        info.detail.push_str("，已迁移原有规则");
    }
    Ok(info)
}

/// Uninstall the `hostdns-core` system service; its rules are kept.
/// 卸载 hostdns-core 系统服务，保留其规则。
pub fn uninstall() -> Result<ServiceInfo, String> {
    platform_stop();
    let info = platform_uninstall()?;
    let binary = installed_binary()?;
    if binary.exists() {
        std::fs::remove_file(&binary)
            .map_err(|e| format!("服务已卸载，但删除 {} 失败: {e}", binary.display()))?;
    }
    Ok(info)
}

/// Query the current system service status. / 查询当前系统服务状态。
pub fn status() -> ServiceInfo {
    platform_status()
}

// ---------------------------------------------------------------------------
// macOS LaunchDaemon / macOS LaunchDaemon
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn launchd_dir() -> PathBuf {
    std::env::var_os("HOSTDNS_LAUNCHD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Library/LaunchDaemons"))
}

#[cfg(target_os = "macos")]
fn launchctl_bin() -> String {
    std::env::var("HOSTDNS_LAUNCHCTL_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "launchctl".to_string())
}

#[cfg(target_os = "macos")]
fn plist_path() -> PathBuf {
    launchd_dir().join(format!("{SERVICE_LABEL}.plist"))
}

#[cfg(target_os = "macos")]
fn render_plist(options: &InstallOptions) -> String {
    let binary = xml_escape(&options.binary.to_string_lossy());
    let daemon_args: String = options
        .daemon_args()
        .iter()
        .map(|arg| format!("    <string>{}</string>\n", xml_escape(arg)))
        .collect();
    let stdout_log = xml_escape(
        &options
            .config_dir
            .join("hostdns-core.out.log")
            .to_string_lossy(),
    );
    let stderr_log = xml_escape(
        &options
            .config_dir
            .join("hostdns-core.err.log")
            .to_string_lossy(),
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{SERVICE_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{binary}</string>
{daemon_args}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ExitTimeOut</key>
  <integer>20</integer>
  <key>ProcessType</key>
  <string>Background</string>
  <key>StandardOutPath</key>
  <string>{stdout_log}</string>
  <key>StandardErrorPath</key>
  <string>{stderr_log}</string>
</dict>
</plist>
"#
    )
}

#[cfg(target_os = "macos")]
fn platform_stop() {
    if !plist_path().exists() {
        return;
    }
    let launchctl = launchctl_bin();
    let service = format!("system/{SERVICE_LABEL}");
    let _ = run_command(&launchctl, &["bootout", &service]);
    // `bootout` can return while the daemon is still exiting, and a new bootstrap
    // fails until it is gone.
    // `bootout` 可能在守护进程退出前返回，此时重新 bootstrap 会失败。
    wait_until(|| !command_succeeds(&launchctl, &["print", &service]));
}

#[cfg(target_os = "macos")]
fn platform_install(options: &InstallOptions) -> Result<ServiceInfo, String> {
    let dir = launchd_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建 {} 失败（需要管理员权限）: {e}", dir.display()))?;
    let path = plist_path();
    let plist = render_plist(options);
    std::fs::write(&path, plist)
        .map_err(|e| format!("写入 {} 失败（请使用 sudo）: {e}", path.display()))?;

    let path_str = path.to_string_lossy().to_string();
    let launchctl = launchctl_bin();
    // Modern bootstrap first, then legacy load fallback. / 优先 bootstrap，失败则回退 load。
    if let Err(bootstrap_err) = run_command(&launchctl, &["bootstrap", "system", &path_str]) {
        if let Err(load_err) = run_command(&launchctl, &["load", "-w", &path_str]) {
            return Err(format!(
                "启动 LaunchDaemon 失败: {bootstrap_err}; 回退 load 也失败: {load_err}"
            ));
        }
    }
    Ok(ServiceInfo {
        platform: "macos".to_string(),
        installed: true,
        running: true,
        unit_path: Some(path_str),
        detail: "LaunchDaemon 已写入并启动".to_string(),
    })
}

#[cfg(target_os = "macos")]
fn platform_uninstall() -> Result<ServiceInfo, String> {
    let path = plist_path();
    let path_str = path.to_string_lossy().to_string();
    let launchctl = launchctl_bin();
    let _ = run_command(
        &launchctl,
        &["bootout", &format!("system/{SERVICE_LABEL}")],
    );
    if path.exists() {
        let _ = run_command(&launchctl, &["unload", "-w", &path_str]);
        std::fs::remove_file(&path)
            .map_err(|e| format!("删除 {} 失败（请使用 sudo）: {e}", path.display()))?;
    }
    Ok(ServiceInfo {
        platform: "macos".to_string(),
        installed: false,
        running: false,
        unit_path: None,
        detail: "LaunchDaemon 已卸载".to_string(),
    })
}

#[cfg(target_os = "macos")]
fn platform_status() -> ServiceInfo {
    let path = plist_path();
    let installed = path.exists();
    let running = installed
        && command_succeeds(
            &launchctl_bin(),
            &["print", &format!("system/{SERVICE_LABEL}")],
        );
    ServiceInfo {
        platform: "macos".to_string(),
        installed,
        running,
        unit_path: installed.then(|| path.to_string_lossy().to_string()),
        detail: if running {
            "LaunchDaemon 运行中".to_string()
        } else if installed {
            "LaunchDaemon 已安装但未运行".to_string()
        } else {
            "未安装 LaunchDaemon".to_string()
        },
    }
}

// ---------------------------------------------------------------------------
// Linux systemd / Linux systemd
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn systemd_dir() -> PathBuf {
    std::env::var_os("HOSTDNS_SYSTEMD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/systemd/system"))
}

#[cfg(target_os = "linux")]
fn systemctl_bin() -> String {
    std::env::var("HOSTDNS_SYSTEMCTL_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "systemctl".to_string())
}

#[cfg(target_os = "linux")]
fn unit_path() -> PathBuf {
    systemd_dir().join(LINUX_UNIT_NAME)
}

#[cfg(target_os = "linux")]
fn systemd_quote(text: &str) -> String {
    if text.contains(char::is_whitespace) {
        format!("\"{text}\"")
    } else {
        text.to_string()
    }
}

#[cfg(target_os = "linux")]
fn render_unit(options: &InstallOptions) -> String {
    let command: Vec<String> = std::iter::once(options.binary.to_string_lossy().to_string())
        .chain(options.daemon_args())
        .map(|arg| systemd_quote(&arg))
        .collect();
    // CAP_CHOWN is needed to hand the IPC socket to the authorized user.
    // 需要 CAP_CHOWN 才能将 IPC 套接字交给授权用户。
    format!(
        "[Unit]\nDescription=HostDNS privileged DNS core daemon\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={}\nRuntimeDirectory=hostdns\nRuntimeDirectoryMode=0755\nRestart=on-failure\nRestartSec=2\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nCapabilityBoundingSet=CAP_NET_BIND_SERVICE CAP_CHOWN\nNoNewPrivileges=true\n\n[Install]\nWantedBy=multi-user.target\n",
        command.join(" ")
    )
}

#[cfg(target_os = "linux")]
fn platform_stop() {
    if unit_path().exists() {
        // Returns once the unit has stopped. / 单元停止后才返回。
        let _ = run_command(&systemctl_bin(), &["stop", LINUX_UNIT_NAME]);
    }
}

#[cfg(target_os = "linux")]
fn platform_install(options: &InstallOptions) -> Result<ServiceInfo, String> {
    let dir = systemd_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建 {} 失败（请使用 sudo）: {e}", dir.display()))?;
    let path = unit_path();
    std::fs::write(&path, render_unit(options))
        .map_err(|e| format!("写入 {} 失败（请使用 sudo）: {e}", path.display()))?;

    let systemctl = systemctl_bin();
    run_command(&systemctl, &["daemon-reload"])?;
    run_command(&systemctl, &["enable", "--now", LINUX_UNIT_NAME])?;
    Ok(ServiceInfo {
        platform: "linux".to_string(),
        installed: true,
        running: true,
        unit_path: Some(path.to_string_lossy().to_string()),
        detail: "systemd 单元已启用并启动".to_string(),
    })
}

#[cfg(target_os = "linux")]
fn platform_uninstall() -> Result<ServiceInfo, String> {
    let systemctl = systemctl_bin();
    let _ = run_command(&systemctl, &["disable", "--now", LINUX_UNIT_NAME]);
    let path = unit_path();
    if path.exists() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("删除 {} 失败（请使用 sudo）: {e}", path.display()))?;
    }
    let _ = run_command(&systemctl, &["daemon-reload"]);
    Ok(ServiceInfo {
        platform: "linux".to_string(),
        installed: false,
        running: false,
        unit_path: None,
        detail: "systemd 单元已卸载".to_string(),
    })
}

#[cfg(target_os = "linux")]
fn platform_status() -> ServiceInfo {
    let path = unit_path();
    let installed = path.exists();
    let running = installed
        && command_succeeds(
            &systemctl_bin(),
            &["is-active", "--quiet", LINUX_UNIT_NAME],
        );
    ServiceInfo {
        platform: "linux".to_string(),
        installed,
        running,
        unit_path: installed.then(|| path.to_string_lossy().to_string()),
        detail: if running {
            "systemd 服务运行中".to_string()
        } else if installed {
            "systemd 单元已安装但未运行".to_string()
        } else {
            "未安装 systemd 单元".to_string()
        },
    }
}

// ---------------------------------------------------------------------------
// Windows Service + firewall / Windows 服务与防火墙
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn platform_stop() {
    if !command_succeeds("sc", &["query", WINDOWS_SERVICE_NAME]) {
        return;
    }
    let _ = run_command("sc", &["stop", WINDOWS_SERVICE_NAME]);
    // The executable stays locked until the process has exited.
    // 进程退出前可执行文件一直被占用。
    wait_until(|| {
        run_command("sc", &["query", WINDOWS_SERVICE_NAME])
            .map_or(true, |out| out.contains("STOPPED"))
    });
}

#[cfg(target_os = "windows")]
fn platform_install(options: &InstallOptions) -> Result<ServiceInfo, String> {
    let mut bin_path = format!("\"{}\" --windows-service", options.binary.display());
    for arg in options.daemon_args() {
        bin_path.push_str(&format!(" \"{arg}\""));
    }
    let action = if command_succeeds("sc", &["query", WINDOWS_SERVICE_NAME]) {
        "config"
    } else {
        "create"
    };
    run_command(
        "sc",
        &[
            action,
            WINDOWS_SERVICE_NAME,
            "binPath=",
            &bin_path,
            "start=",
            "auto",
            "DisplayName=",
            "HostDNS Core",
        ],
    )?;
    let diag_port = DIAG_HTTP_PORT.to_string();
    for (name, protocol, port) in [
        ("HostDNS DNS UDP", "UDP", "53"),
        ("HostDNS DNS TCP", "TCP", "53"),
        ("HostDNS Diag HTTP", "TCP", diag_port.as_str()),
    ] {
        // An update must not leave duplicate rules behind. / 更新时避免留下重复规则。
        let _ = run_command(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={name}"),
            ],
        );
        let _ = run_command(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={name}"),
                "dir=in",
                "action=allow",
                &format!("protocol={protocol}"),
                &format!("localport={port}"),
            ],
        );
    }
    // Lets the GUI know that it must not spawn its own core. / 告知 GUI 不要自行拉起核心。
    if let Some(marker) = hostdns_common::system_service_marker() {
        if let Some(parent) = marker.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建服务标记目录失败: {e}"))?;
        }
        std::fs::write(&marker, WINDOWS_SERVICE_NAME)
            .map_err(|e| format!("写入服务标记失败: {e}"))?;
    }
    run_command("sc", &["start", WINDOWS_SERVICE_NAME])
        .map_err(|e| format!("Windows 服务已注册但启动失败: {e}"))?;
    // `sc start` returns while the service is still starting. / `sc start` 会在启动完成前返回。
    let mut running = false;
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        running = platform_status().running;
        if running {
            break;
        }
    }
    if !running {
        return Err("Windows 服务已注册，但未能进入运行状态，请查看系统事件日志".to_string());
    }
    Ok(ServiceInfo {
        platform: "windows".to_string(),
        installed: true,
        running,
        unit_path: None,
        detail: "Windows 服务已注册并配置防火墙规则".to_string(),
    })
}

#[cfg(target_os = "windows")]
fn platform_uninstall() -> Result<ServiceInfo, String> {
    let _ = run_command("sc", &["stop", WINDOWS_SERVICE_NAME]);
    let _ = run_command("sc", &["delete", WINDOWS_SERVICE_NAME]);
    if let Some(marker) = hostdns_common::system_service_marker() {
        let _ = std::fs::remove_file(marker);
    }
    for name in ["HostDNS DNS UDP", "HostDNS DNS TCP", "HostDNS Diag HTTP"] {
        let _ = run_command(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                &format!("name={name}"),
            ],
        );
    }
    Ok(ServiceInfo {
        platform: "windows".to_string(),
        installed: false,
        running: false,
        unit_path: None,
        detail: "Windows 服务与防火墙规则已移除".to_string(),
    })
}

#[cfg(target_os = "windows")]
fn platform_status() -> ServiceInfo {
    let installed = command_succeeds("sc", &["query", WINDOWS_SERVICE_NAME]);
    let running = installed
        && run_command("sc", &["query", WINDOWS_SERVICE_NAME])
            .map(|out| out.contains("RUNNING"))
            .unwrap_or(false);
    ServiceInfo {
        platform: "windows".to_string(),
        installed,
        running,
        unit_path: None,
        detail: if running {
            "Windows 服务运行中".to_string()
        } else if installed {
            "Windows 服务已安装但未运行".to_string()
        } else {
            "未安装 Windows 服务".to_string()
        },
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn platform_stop() {}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn platform_install(_options: &InstallOptions) -> Result<ServiceInfo, String> {
    Err("当前平台不支持系统服务安装".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn platform_uninstall() -> Result<ServiceInfo, String> {
    Err("当前平台不支持系统服务卸载".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn platform_status() -> ServiceInfo {
    ServiceInfo {
        platform: std::env::consts::OS.to_string(),
        installed: false,
        running: false,
        unit_path: None,
        detail: "当前平台不支持系统服务".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_escape_handles_special_characters() {
        assert_eq!(
            xml_escape("/tmp/a&b/<c>/\"d\"/'e'"),
            "/tmp/a&amp;b/&lt;c&gt;/&quot;d&quot;/&apos;e&apos;"
        );
    }

    #[test]
    fn daemon_args_include_authorized_user_and_system_socket() {
        let options = InstallOptions::new("/bin/core".into(), "/data".into())
            .with_allowed_user("501".into());
        let args = options.daemon_args();
        assert!(args.windows(2).any(|w| w == ["--allow-user", "501"]));
        if let Some(socket) = hostdns_common::system_socket_path() {
            let socket = socket.to_string_lossy().to_string();
            assert!(args.windows(2).any(|w| w == ["--socket", socket.as_str()]));
        }
    }

    #[test]
    fn sid_validation_rejects_sddl_injection() {
        assert!(is_valid_sid("S-1-5-21-1-2-3-1001"));
        assert!(!is_valid_sid("S-1-5)(A;;GA;;;WD"));
        assert!(!is_valid_sid("S-1-"));
        assert!(!is_valid_sid("501"));
    }

    #[test]
    fn import_keeps_the_newer_rules_and_uses_the_standard_port() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("user.json");
        let service_dir = dir.path().join("service");
        std::fs::create_dir_all(&service_dir).unwrap();
        assert!(read_import(&source).unwrap().is_none());

        let mine = AppConfig {
            dns_port: 15353,
            auto_start: false,
            rate_limit_qps: 77,
            ..AppConfig::default()
        };
        save_config_file(&source, &mine).unwrap();
        let config = read_import(&source).unwrap().unwrap();
        assert!(import_config(&source, config.clone(), &service_dir).unwrap());
        let target = service_dir.join("config.json");
        let stored = read_import(&target).unwrap().unwrap();
        assert_eq!(stored.dns_port, 53);
        assert!(stored.auto_start);
        assert_eq!(stored.rate_limit_qps, 77);

        // The service copy is now newer and must survive. / 服务中的副本更新，必须保留。
        assert!(!import_config(&source, config, &service_dir).unwrap());

        std::fs::write(&source, "not json").unwrap();
        assert!(read_import(&source).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_install_status_uninstall_with_fake_launchctl() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = crate::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let launchd_dir = dir.path().join("LaunchDaemons");
        let config_dir = dir.path().join("HostDNS Data");
        let binary = dir.path().join("hostdns-core");
        std::fs::write(&binary, "#!/bin/sh\n").unwrap();
        let launchctl = dir.path().join("fake-launchctl");
        let calls = dir.path().join("calls.log");
        let loaded = dir.path().join("loaded");
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{calls}"
case "$1" in
  print) test -e "{loaded}" ;;
  bootstrap|load) touch "{loaded}" ;;
  bootout|unload) rm -f "{loaded}" ;;
esac
"#,
            calls = calls.display(),
            loaded = loaded.display()
        );
        std::fs::write(&launchctl, script).unwrap();
        std::fs::set_permissions(&launchctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("HOSTDNS_LAUNCHD_DIR", &launchd_dir);
        std::env::set_var("HOSTDNS_LAUNCHCTL_BIN", &launchctl);
        let installed = dir.path().join("protected").join("com.hostdns.core");
        std::env::set_var("HOSTDNS_SERVICE_BIN", &installed);

        let info = install(&InstallOptions::new(binary.clone(), config_dir.clone())).unwrap();
        assert!(info.installed && info.running);
        let plist_path = launchd_dir.join("com.hostdns.core.plist");
        assert_eq!(info.unit_path.as_deref(), Some(plist_path.to_string_lossy().as_ref()));
        let plist = std::fs::read_to_string(&plist_path).unwrap();
        assert!(plist.contains("<string>--config-dir</string>"));
        assert!(plist.contains(&xml_escape(&config_dir.to_string_lossy())));
        // The service must run the protected copy, never the original file.
        // 服务必须运行受保护的副本，而不是原文件。
        assert!(plist.contains(&format!("<string>{}</string>", xml_escape(&installed.to_string_lossy()))));
        assert!(!plist.contains(&format!("<string>{}</string>", xml_escape(&binary.to_string_lossy()))));
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), "#!/bin/sh\n");
        assert!(config_dir.exists());

        // Installing again replaces the running service. / 再次安装会替换运行中的服务。
        std::fs::write(&binary, "#!/bin/sh\n# v2\n").unwrap();
        install(&InstallOptions::new(binary.clone(), config_dir.clone())).unwrap();
        assert!(std::fs::read_to_string(&installed).unwrap().contains("v2"));

        let status = self::status();
        assert!(status.installed && status.running);
        let log = std::fs::read_to_string(&calls).unwrap();
        assert!(log.contains("bootstrap system"));
        assert!(log.contains("print system/com.hostdns.core"));

        let removed = uninstall().unwrap();
        assert!(!removed.installed);
        assert!(!plist_path.exists());
        assert!(!installed.exists());
        let log = std::fs::read_to_string(&calls).unwrap();
        assert!(log.contains("bootout system/com.hostdns.core"));

        let after = self::status();
        assert!(!after.installed && !after.running);
        std::env::remove_var("HOSTDNS_LAUNCHD_DIR");
        std::env::remove_var("HOSTDNS_LAUNCHCTL_BIN");
        std::env::remove_var("HOSTDNS_SERVICE_BIN");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_status_uninstall_with_fake_systemctl() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = crate::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let systemd_dir = dir.path().join("systemd");
        let binary = dir.path().join("hostdns-core");
        std::fs::write(&binary, "#!/bin/sh\n").unwrap();
        let fake = dir.path().join("fake-tool");
        std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("HOSTDNS_SYSTEMD_DIR", &systemd_dir);
        std::env::set_var("HOSTDNS_SYSTEMCTL_BIN", &fake);
        let installed = dir.path().join("protected").join("hostdns-core");
        std::env::set_var("HOSTDNS_SERVICE_BIN", &installed);
        let config_dir = dir.path().join("cfg");
        let info = install(&InstallOptions::new(binary.clone(), config_dir)).unwrap();
        assert!(info.installed && info.running);
        let unit = std::fs::read_to_string(systemd_dir.join("hostdns-core.service")).unwrap();
        assert!(unit.contains("AmbientCapabilities=CAP_NET_BIND_SERVICE"));
        assert!(unit.contains(&format!("ExecStart={}", installed.display())));
        assert!(installed.exists());
        assert!(unit.contains("--socket /run/hostdns/core.sock"));
        assert!(unit.contains("CAP_CHOWN"));
        assert!(self::status().installed);
        uninstall().unwrap();
        assert!(!systemd_dir.join("hostdns-core.service").exists());
        assert!(!self::status().installed);
        assert!(!installed.exists());
        std::env::remove_var("HOSTDNS_SYSTEMD_DIR");
        std::env::remove_var("HOSTDNS_SYSTEMCTL_BIN");
        std::env::remove_var("HOSTDNS_SERVICE_BIN");
    }
}
