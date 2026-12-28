//! `hostdns-core` binary entry point. / `hostdns-core` 可执行入口。

use clap::{Parser, Subcommand};
use hostdns_core::service::{self, InstallOptions, ServiceInfo};
use hostdns_core::{ipc::start_ipc_server_for, AppPaths, AppState, LoadOverrides};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Install hostdns-core as a system service. / 安装为系统服务。
    Install {
        /// Core binary path (defaults to the current executable). / 核心二进制路径。
        #[arg(long)]
        binary: Option<PathBuf>,
        /// Configuration directory used by the service. / 服务使用的配置目录。
        #[arg(long)]
        config_dir: Option<PathBuf>,
        /// User allowed to control the service: UID on Unix, SID on Windows
        /// (defaults to the user running the installer).
        /// 允许控制服务的用户：Unix 为 UID，Windows 为 SID（默认为运行安装程序的用户）。
        #[arg(long)]
        allow_user: Option<String>,
        /// Config file whose rules are migrated unless the service has newer ones.
        /// 要迁移规则的配置文件；服务中已有更新的规则时不迁移。
        #[arg(long)]
        import_config: Option<PathBuf>,
    },
    /// Uninstall the system service. / 卸载系统服务。
    Uninstall,
    /// Show system service status. / 查看系统服务状态。
    Status,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Manage the system service (LaunchDaemon / systemd / Windows Service).
    /// 管理系统服务（LaunchDaemon / systemd / Windows 服务）。
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}

fn print_service_info(info: &ServiceInfo) {
    println!("platform: {}", info.platform);
    println!("installed: {}", info.installed);
    println!("running: {}", info.running);
    if let Some(path) = &info.unit_path {
        println!("unit: {path}");
    }
    println!("detail: {}", info.detail);
}

fn run_service_action(args: &Args, action: ServiceAction) -> i32 {
    let result = match action {
        ServiceAction::Install {
            binary,
            config_dir,
            allow_user,
            import_config,
        } => {
            // Without an authorized user no unprivileged GUI could ever connect.
            // 没有授权用户时，任何非特权 GUI 都无法连接服务。
            let Some(user) = allow_user
                .or_else(service::detect_installing_user)
                .filter(|user| service::is_valid_user(user))
            else {
                eprintln!(
                    "无法确定允许控制服务的桌面用户：请由该用户通过 sudo / 管理员身份安装，或用 --allow-user 指定其 UID（Windows 为 SID）"
                );
                return 1;
            };
            let binary = binary
                .or_else(|| std::env::current_exe().ok())
                .unwrap_or_else(|| PathBuf::from("hostdns-core"));
            let config_dir = config_dir
                .or_else(|| args.config_dir.clone())
                .or_else(hostdns_common::service_config_dir)
                .unwrap_or_else(|| AppPaths::default_paths().config_dir);
            service::install(
                &InstallOptions::new(binary, config_dir)
                    .with_allowed_user(user)
                    .with_import_config(import_config),
            )
        }
        ServiceAction::Uninstall => service::uninstall(),
        ServiceAction::Status => {
            print_service_info(&service::status());
            return 0;
        }
    };
    match result {
        Ok(info) => {
            print_service_info(&info);
            0
        }
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "hostdns-core", version, about = "HostDNS privileged DNS core daemon")]
struct Args {
    /// Configuration directory. / 配置目录。
    #[arg(long, env = "HOSTDNS_CONFIG_DIR")]
    config_dir: Option<PathBuf>,
    /// IPC socket path (Unix). / IPC 套接字路径（Unix）。
    #[arg(long, env = "HOSTDNS_SOCKET")]
    socket: Option<PathBuf>,
    /// Override the DNS listen port for this run (not persisted). / 本次运行的 DNS 端口覆盖（不持久化）。
    #[arg(long)]
    dns_port: Option<u16>,
    /// Override the diagnostic HTTP port for this run. / 本次运行的诊断 HTTP 端口覆盖。
    #[arg(long)]
    diag_port: Option<u16>,
    /// Do not auto-start the DNS service. / 不自动启动 DNS 服务。
    #[arg(long)]
    no_autostart: bool,
    /// Additional user allowed to connect over IPC (UID, or SID on Windows).
    /// 额外允许通过 IPC 连接的用户（UID，Windows 为 SID）。
    #[arg(long)]
    allow_user: Option<String>,
    /// Started by the desktop app, which may ask this core to exit.
    /// 由桌面应用拉起，允许其请求核心退出。
    #[arg(long, hide = true)]
    gui_managed: bool,
    /// Run under the Windows Service Control Manager. / 由 Windows 服务管理器运行。
    #[cfg(windows)]
    #[arg(long, hide = true)]
    windows_service: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

/// Termination requests from the terminal, launchd/systemd or the Windows SCM.
/// 来自终端、launchd/systemd 或 Windows SCM 的终止请求。
struct ShutdownSignal {
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
}

impl ShutdownSignal {
    /// Register handlers early so a signal during startup is not fatal.
    /// 尽早注册处理器，避免启动期间的信号直接终止进程。
    fn register() -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            Ok(Self {
                interrupt: signal(SignalKind::interrupt())?,
                terminate: signal(SignalKind::terminate())?,
            })
        }
        #[cfg(not(unix))]
        Ok(Self {})
    }

    #[cfg(unix)]
    async fn wait(mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }

    #[cfg(windows)]
    async fn wait(self) {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = hostdns_core::windows_service::stop_requested() => {}
        }
    }

    #[cfg(not(any(unix, windows)))]
    async fn wait(self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn main() {
    let mut args = Args::parse();
    if let Some(Command::Service { action }) = args.command.take() {
        std::process::exit(run_service_action(&args, action));
    }
    #[cfg(windows)]
    if args.windows_service {
        if let Err(err) = hostdns_core::windows_service::run(|| run_daemon(Args::parse())) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        return;
    }
    std::process::exit(run_daemon(args));
}

fn run_daemon(args: Args) -> i32 {
    match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime.block_on(daemon(args)),
        Err(err) => {
            eprintln!("创建异步运行时失败: {err}");
            1
        }
    }
}

/// Run the daemon until shutdown and return the process exit code.
/// 运行守护进程直至收到退出请求，返回进程退出码。
async fn daemon(args: Args) -> i32 {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let paths = match args.config_dir {
        Some(dir) => AppPaths::new(dir, args.socket),
        None => {
            let mut defaults = AppPaths::default_paths();
            if let Some(socket) = args.socket {
                defaults.socket_path = socket;
            }
            defaults
        }
    };
    if let Err(err) = std::fs::create_dir_all(&paths.config_dir) {
        eprintln!("无法创建配置目录 {}: {err}", paths.config_dir.display());
        return 1;
    }
    let shutdown = match ShutdownSignal::register() {
        Ok(shutdown) => shutdown,
        Err(err) => {
            eprintln!("注册退出信号失败: {err}");
            return 1;
        }
    };
    let state = AppState::load_with_overrides(
        paths.clone(),
        LoadOverrides {
            dns_port: args.dns_port,
            diag_port: args.diag_port,
            auto_start: if args.no_autostart { Some(false) } else { None },
        },
    );
    state.set_gui_managed(args.gui_managed);
    let ipc = match start_ipc_server_for(
        state.clone(),
        paths.socket_path.clone(),
        args.allow_user.as_deref(),
    )
    .await
    {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    tracing::info!(
        "hostdns-core 已启动，配置目录: {}，IPC: {}",
        paths.config_dir.display(),
        paths.socket_path.display()
    );
    state.run_background().await;

    tokio::select! {
        _ = shutdown.wait() => {}
        _ = state.shutdown_requested() => {}
    }
    tracing::info!("收到退出信号，正在停止 DNS 服务");
    state.stop_service();
    ipc.stop();
    0
}
