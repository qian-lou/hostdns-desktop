//! `hostdns-core`: privileged DNS core daemon library.
//! `hostdns-core`：特权 DNS 核心守护进程库。

pub mod acl;
pub mod diag;
pub mod engine;
pub mod global_dns;
pub mod ipc;
pub mod matrix;
pub mod netif;
pub mod observability;
pub mod parser;
pub mod resolver_macos;
pub mod server;
pub mod service;
pub mod state;
pub mod subscription;
pub mod upstream;
#[cfg(windows)]
pub mod windows_service;

pub use state::{AppPaths, AppState, LoadOverrides};

/// Serializes tests that mutate process-wide environment variables.
/// 串行化会修改进程级环境变量的测试。
#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
