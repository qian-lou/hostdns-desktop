//! Shared models, observability types and IPC protocol for HostDNS.
//! HostDNS 共享模型、可观测性类型与 IPC 协议。

pub mod log;
pub mod model;
pub mod protocol;
pub mod service_paths;
pub mod team;

pub use log::*;
pub use model::*;
pub use protocol::*;
pub use service_paths::*;
pub use team::*;
