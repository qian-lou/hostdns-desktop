//! Controlled global system DNS takeover: backup, apply, restore and platform backends.
//! 受控全局系统 DNS 接管：备份、应用、恢复与各平台后端实现。

use hostdns_common::NetInterface;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::process::Command;

use crate::netif;

/// Loopback DNS address used during global takeover. / 全局接管时使用的回环 DNS 地址。
pub const LOOPBACK_DNS: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

/// Persisted record of an active global takeover. / 已生效全局接管的持久化记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverRecord {
    /// Interface (or network service) whose DNS was replaced. / 被替换 DNS 的网卡或网络服务名。
    pub interface: String,
    /// Original DNS servers (empty when DHCP-assigned). / 原始 DNS（为空表示 DHCP 自动获取）。
    pub original_servers: Vec<IpAddr>,
    /// Whether the original DNS was DHCP-assigned. / 原始 DNS 是否来自 DHCP。
    pub original_dhcp: bool,
    /// Raw platform output captured before takeover (used for exact restore). / 接管前的原始平台输出。
    #[serde(default)]
    pub original_raw: String,
    pub applied_at_ms: u64,
}

/// Platform abstraction for reading and writing system DNS settings.
/// 读写系统 DNS 设置的平台抽象。
pub trait DnsBackend: Send + Sync {
    /// List interfaces eligible for global takeover. / 列出可参与全局接管的网卡。
    fn list_target_interfaces(&self) -> Vec<NetInterface>;
    /// Read current DNS servers of an interface (empty = DHCP). / 读取网卡当前 DNS（空表示 DHCP）。
    fn read_dns(&self, interface: &str) -> Result<Vec<IpAddr>, String>;
    /// Read raw platform DNS configuration for exact restore (best effort).
    /// 读取平台原始 DNS 配置用于精确恢复（尽力而为）。
    fn read_raw(&self, _interface: &str) -> String {
        String::new()
    }
    /// Replace DNS servers; empty list restores DHCP/automatic. / 替换 DNS，空列表恢复自动获取。
    fn set_dns(&self, interface: &str, servers: &[IpAddr]) -> Result<(), String>;
    /// Restore DNS from a persisted takeover record. / 按持久化记录恢复 DNS。
    fn restore(&self, record: &TakeoverRecord) -> Result<(), String> {
        if record.original_dhcp {
            self.set_dns(&record.interface, &[])
        } else {
            self.set_dns(&record.interface, &record.original_servers)
        }
    }
}

/// Select the interface to take over: matching preferred IP first, else first LAN interface.
/// 选择接管网卡：优先匹配指定 IP，否则取首个活跃局域网网卡。
///
/// Time: O(I) Space: O(1). / 时间复杂度 O(I)，空间复杂度 O(1)。
pub fn select_target_interface(
    interfaces: &[NetInterface],
    preferred_ip: Option<IpAddr>,
) -> Option<NetInterface> {
    if let Some(ip) = preferred_ip {
        if let Some(found) = interfaces.iter().find(|i| i.is_lan && i.ip == ip) {
            return Some(found.clone());
        }
    }
    interfaces.iter().find(|i| i.is_lan).cloned()
}

/// Create the platform-specific DNS backend. / 创建当前平台的 DNS 后端。
pub fn system_backend() -> Box<dyn DnsBackend> {
    #[cfg(target_os = "macos")]
    {
        Box::new(MacosBackend::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(LinuxBackend::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(WindowsBackend)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Box::new(UnsupportedBackend)
    }
}

fn run_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("执行 {program} 失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "{program} 退出码 {:?}: {stderr}",
            output.status.code()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// macOS backend powered by `networksetup`. / 基于 `networksetup` 的 macOS 后端。
#[cfg(target_os = "macos")]
pub struct MacosBackend {
    bin: String,
}

#[cfg(target_os = "macos")]
impl MacosBackend {
    pub fn new() -> Self {
        let bin = std::env::var("HOSTDNS_NETWORKSETUP_BIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "networksetup".to_string());
        Self { bin }
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        run_command(&self.bin, args)
    }

    /// Resolve the primary network service name (Wi-Fi / Ethernet ...).
    /// 解析主网络服务名称（Wi-Fi / Ethernet 等）。
    fn primary_service(&self) -> Result<String, String> {
        let services_raw = self.run(&["-listallnetworkservices"])?;
        let services: Vec<String> = services_raw
            .lines()
            .skip(1)
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty() && !line.starts_with('*'))
            .collect();
        if services.is_empty() {
            return Err("未找到可用的网络服务".to_string());
        }
        if let Some(default_iface) = default_route_interface() {
            if let Ok(order) = self.run(&["-listnetworkserviceorder"]) {
                if let Some(service) = service_for_device(&order, &default_iface) {
                    if services.iter().any(|s| s == &service) {
                        return Ok(service);
                    }
                }
            }
        }
        Ok(services[0].clone())
    }
}

#[cfg(target_os = "macos")]
impl Default for MacosBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
impl DnsBackend for MacosBackend {
    fn list_target_interfaces(&self) -> Vec<NetInterface> {
        let interfaces: Vec<NetInterface> = netif::list_interfaces()
            .into_iter()
            .filter(|i| i.is_lan)
            .collect();
        if interfaces.is_empty() {
            return Vec::new();
        }
        // `networksetup` addresses network services (e.g. "Wi-Fi"), not device names.
        // `networksetup` 使用网络服务名（如 "Wi-Fi"）而非设备名。
        match self.primary_service() {
            Ok(service) => {
                let default_iface = default_route_interface();
                let mut chosen = default_iface
                    .as_ref()
                    .and_then(|name| interfaces.iter().find(|i| &i.name == name).cloned())
                    .unwrap_or_else(|| interfaces[0].clone());
                chosen.name = service;
                vec![chosen]
            }
            Err(_) => interfaces,
        }
    }

    fn read_dns(&self, interface: &str) -> Result<Vec<IpAddr>, String> {
        let output = self.run(&["-getdnsservers", interface])?;
        if output.contains("aren't any DNS Servers") || output.contains("There aren't any") {
            return Ok(Vec::new());
        }
        let mut servers = Vec::new();
        for line in output.lines() {
            let trimmed = line.trim();
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                if !servers.contains(&ip) {
                    servers.push(ip);
                }
            }
        }
        Ok(servers)
    }

    fn set_dns(&self, interface: &str, servers: &[IpAddr]) -> Result<(), String> {
        let mut args: Vec<String> = vec!["-setdnsservers".to_string(), interface.to_string()];
        if servers.is_empty() {
            args.push("Empty".to_string());
        } else {
            args.extend(servers.iter().map(|ip| ip.to_string()));
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&arg_refs).map(|_| ())
    }
}

#[cfg(target_os = "macos")]
fn default_route_interface() -> Option<String> {
    let bin = std::env::var("HOSTDNS_ROUTE_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "route".to_string());
    let output = run_command(&bin, &["-n", "get", "default"]).ok()?;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("interface:") {
            let iface = rest.trim();
            if !iface.is_empty() {
                return Some(iface.to_string());
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn service_for_device(order_output: &str, device: &str) -> Option<String> {
    let mut current_service: Option<String> = None;
    for line in order_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("Hardware Port:") {
            if let Some(rest) = trimmed.split("Device:").nth(1) {
                let dev = rest.trim().trim_end_matches(')').trim();
                if dev == device {
                    return current_service;
                }
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('(') {
            if let Some((idx, name)) = rest.split_once(')') {
                if idx.chars().all(|c| c.is_ascii_digit()) {
                    current_service = Some(name.trim().to_string());
                }
            }
        }
    }
    None
}

/// Linux backend editing `/etc/resolv.conf`. / 编辑 `/etc/resolv.conf` 的 Linux 后端。
#[cfg(target_os = "linux")]
pub struct LinuxBackend;

#[cfg(target_os = "linux")]
impl LinuxBackend {
    pub fn new() -> Self {
        Self
    }

    fn resolv_conf_path() -> std::path::PathBuf {
        std::env::var_os("HOSTDNS_RESOLV_CONF")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/etc/resolv.conf"))
    }
}

#[cfg(target_os = "linux")]
impl DnsBackend for LinuxBackend {
    fn list_target_interfaces(&self) -> Vec<NetInterface> {
        netif::list_interfaces()
            .into_iter()
            .filter(|i| i.is_lan)
            .collect()
    }

    fn read_dns(&self, _interface: &str) -> Result<Vec<IpAddr>, String> {
        let path = Self::resolv_conf_path();
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
        let mut servers = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("nameserver") {
                if let Some(token) = rest.split_whitespace().next() {
                    if let Ok(ip) = token.parse::<IpAddr>() {
                        if !servers.contains(&ip) {
                            servers.push(ip);
                        }
                    }
                }
            }
        }
        Ok(servers)
    }

    fn set_dns(&self, _interface: &str, servers: &[IpAddr]) -> Result<(), String> {
        let path = Self::resolv_conf_path();
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines: Vec<String> = servers
            .iter()
            .map(|ip| format!("nameserver {ip}"))
            .collect();
        for line in existing.lines() {
            if !line.trim_start().starts_with("nameserver") {
                lines.push(line.to_string());
            }
        }
        let mut content = lines.join("\n");
        content.push('\n');
        std::fs::write(&path, content)
            .map_err(|e| format!("写入 {} 失败（需要管理员权限）: {e}", path.display()))
    }

    fn read_raw(&self, _interface: &str) -> String {
        let path = Self::resolv_conf_path();
        std::fs::read_to_string(&path).unwrap_or_default()
    }

    fn restore(&self, record: &TakeoverRecord) -> Result<(), String> {
        if !record.original_raw.is_empty() {
            let path = Self::resolv_conf_path();
            return std::fs::write(&path, &record.original_raw)
                .map_err(|e| format!("恢复 {} 失败: {e}", path.display()));
        }
        self.set_dns(&record.interface, &record.original_servers)
    }
}

/// Parse the registry `NameServer` value (comma or space separated, empty for DHCP).
/// 解析注册表 `NameServer` 值（逗号或空格分隔，为空表示 DHCP）。
#[cfg(any(target_os = "windows", test))]
fn parse_static_nameservers(value: &str) -> Vec<IpAddr> {
    let mut servers = Vec::new();
    for token in value.split(|c: char| c == ',' || c.is_whitespace()) {
        if let Ok(ip) = token.parse::<IpAddr>() {
            if !servers.contains(&ip) {
                servers.push(ip);
            }
        }
    }
    servers
}

/// Windows backend powered by `netsh`. / 基于 `netsh` 的 Windows 后端。
#[cfg(target_os = "windows")]
pub struct WindowsBackend;

#[cfg(target_os = "windows")]
impl DnsBackend for WindowsBackend {
    fn list_target_interfaces(&self) -> Vec<NetInterface> {
        netif::list_interfaces()
            .into_iter()
            .filter(|i| i.is_lan)
            .collect()
    }

    fn read_dns(&self, interface: &str) -> Result<Vec<IpAddr>, String> {
        // `Get-DnsClientServerAddress` also reports DHCP-assigned servers, which would
        // be restored as static ones. Only the registry `NameServer` value is static.
        // `Get-DnsClientServerAddress` 也会返回 DHCP 下发的地址，恢复时会被写成静态 DNS；
        // 只有注册表 `NameServer` 才是手动设置的值。
        let alias = interface.replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $adapter = Get-NetAdapter -IncludeHidden | Where-Object {{ $_.Name -eq '{alias}' }} | Select-Object -First 1; \
             if (-not $adapter) {{ throw 'adapter not found' }}; \
             (Get-ItemProperty -LiteralPath ('HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\' + $adapter.InterfaceGuid)).NameServer"
        );
        let output = run_command("powershell", &["-NoProfile", "-Command", &script])?;
        Ok(parse_static_nameservers(&output))
    }

    fn set_dns(&self, interface: &str, servers: &[IpAddr]) -> Result<(), String> {
        if servers.is_empty() {
            return run_command(
                "netsh",
                &[
                    "interface",
                    "ipv4",
                    "set",
                    "dnsservers",
                    &format!("name={interface}"),
                    "source=dhcp",
                ],
            )
            .map(|_| ());
        }
        run_command(
            "netsh",
            &[
                "interface",
                "ipv4",
                "set",
                "dnsservers",
                &format!("name={interface}"),
                "static",
                &servers[0].to_string(),
                "primary",
            ],
        )?;
        for (index, server) in servers.iter().enumerate().skip(1) {
            run_command(
                "netsh",
                &[
                    "interface",
                    "ipv4",
                    "add",
                    "dnsservers",
                    &format!("name={interface}"),
                    &server.to_string(),
                    &format!("index={}", index + 1),
                ],
            )?;
        }
        Ok(())
    }
}

/// Fallback backend for unsupported platforms. / 不支持平台的后备后端。
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub struct UnsupportedBackend;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
impl DnsBackend for UnsupportedBackend {
    fn list_target_interfaces(&self) -> Vec<NetInterface> {
        Vec::new()
    }

    fn read_dns(&self, _interface: &str) -> Result<Vec<IpAddr>, String> {
        Err("当前平台不支持全局 DNS 接管".to_string())
    }

    fn set_dns(&self, _interface: &str, _servers: &[IpAddr]) -> Result<(), String> {
        Err("当前平台不支持全局 DNS 接管".to_string())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    pub struct FakeBackend {
        pub state: Arc<Mutex<FakeState>>,
    }

    pub struct FakeState {
        pub dns: Vec<IpAddr>,
        pub fail_set: bool,
        pub fail_restore: bool,
    }

    impl FakeBackend {
        pub fn new(initial: Vec<IpAddr>) -> Self {
            Self {
                state: Arc::new(Mutex::new(FakeState {
                    dns: initial,
                    fail_set: false,
                    fail_restore: false,
                })),
            }
        }

        pub fn current(&self) -> Vec<IpAddr> {
            self.state.lock().unwrap().dns.clone()
        }

        pub fn set_fail_restore(&self, fail: bool) {
            self.state.lock().unwrap().fail_restore = fail;
        }
    }

    impl DnsBackend for FakeBackend {
        fn list_target_interfaces(&self) -> Vec<NetInterface> {
            vec![NetInterface {
                name: "fake0".into(),
                ip: "192.168.1.20".parse().unwrap(),
                is_loopback: false,
                is_lan: true,
            }]
        }

        fn read_dns(&self, _interface: &str) -> Result<Vec<IpAddr>, String> {
            Ok(self.current())
        }

        fn set_dns(&self, _interface: &str, servers: &[IpAddr]) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            if state.fail_set {
                return Err("模拟设置失败".to_string());
            }
            state.dns = servers.to_vec();
            Ok(())
        }

        fn restore(&self, record: &TakeoverRecord) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            if state.fail_restore {
                return Err("模拟恢复失败".to_string());
            }
            state.dns = record.original_servers.clone();
            Ok(())
        }
    }

    #[test]
    fn static_nameservers_are_empty_for_dhcp() {
        assert!(parse_static_nameservers("\r\n").is_empty());
        assert_eq!(
            parse_static_nameservers("10.0.0.2,10.0.0.3 10.0.0.2\r\n"),
            vec![
                "10.0.0.2".parse::<IpAddr>().unwrap(),
                "10.0.0.3".parse::<IpAddr>().unwrap()
            ]
        );
    }

    #[test]
    fn select_target_interface_prefers_matching_ip() {
        let interfaces = vec![
            NetInterface {
                name: "lo0".into(),
                ip: "127.0.0.1".parse().unwrap(),
                is_loopback: true,
                is_lan: false,
            },
            NetInterface {
                name: "en0".into(),
                ip: "192.168.1.20".parse().unwrap(),
                is_loopback: false,
                is_lan: true,
            },
            NetInterface {
                name: "en1".into(),
                ip: "10.0.0.5".parse().unwrap(),
                is_loopback: false,
                is_lan: true,
            },
        ];
        let selected = select_target_interface(&interfaces, Some("10.0.0.5".parse().unwrap()));
        assert_eq!(selected.unwrap().name, "en1");
        let fallback = select_target_interface(&interfaces, Some("172.16.0.1".parse().unwrap()));
        assert_eq!(fallback.unwrap().name, "en0");
    }

    #[test]
    fn fake_backend_applies_and_restores() {
        let backend = FakeBackend::new(vec!["10.0.0.2".parse().unwrap()]);
        let original = backend.read_dns("fake0").unwrap();
        assert_eq!(original, vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
        backend.set_dns("fake0", &[LOOPBACK_DNS]).unwrap();
        assert_eq!(backend.current(), vec![LOOPBACK_DNS]);
        let record = TakeoverRecord {
            interface: "fake0".into(),
            original_servers: original.clone(),
            original_dhcp: false,
            original_raw: String::new(),
            applied_at_ms: 1,
        };
        backend.restore(&record).unwrap();
        assert_eq!(backend.current(), original);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn service_for_device_parses_networksetup_order() {
        let order = "An asterisk (*) denotes that a network service is disabled.\n(1) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n\n(2) USB 10/100 LAN\n(Hardware Port: USB 10/100 LAN, Device: en5)\n";
        assert_eq!(service_for_device(order, "en5").as_deref(), Some("USB 10/100 LAN"));
        assert_eq!(service_for_device(order, "en0").as_deref(), Some("Wi-Fi"));
        assert_eq!(service_for_device(order, "en9"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_backend_uses_fake_networksetup() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-networksetup");
        let state_file = dir.path().join("dns.txt");
        std::fs::write(&state_file, "10.0.0.2\n").unwrap();
        let script_body = format!(
            r#"#!/bin/sh
case "$1" in
  -listallnetworkservices)
    echo "An asterisk (*) denotes that a network service is disabled."
    echo "Wi-Fi"
    ;;
  -listnetworkserviceorder)
    echo "(1) Wi-Fi"
    echo "(Hardware Port: Wi-Fi, Device: en0)"
    ;;
  -getdnsservers)
    cat "{state}"
    ;;
  -setdnsservers)
    shift 2
    if [ "$1" = "Empty" ]; then : > "{state}"; else printf '%s\n' "$@" > "{state}"; fi
    ;;
  *)
    exit 1
    ;;
esac
"#,
            state = state_file.display()
        );
        std::fs::write(&script, script_body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let route_script = dir.path().join("fake-route");
        std::fs::write(&route_script, "#!/bin/sh\necho '  interface: en0'\n").unwrap();
        std::fs::set_permissions(&route_script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("HOSTDNS_NETWORKSETUP_BIN", &script);
        std::env::set_var("HOSTDNS_ROUTE_BIN", &route_script);
        let backend = MacosBackend::new();
        let service = backend.primary_service().unwrap();
        assert_eq!(service, "Wi-Fi");
        let original = backend.read_dns(&service).unwrap();
        assert_eq!(original, vec!["10.0.0.2".parse::<IpAddr>().unwrap()]);
        backend.set_dns(&service, &[LOOPBACK_DNS]).unwrap();
        assert_eq!(
            backend.read_dns(&service).unwrap(),
            vec![LOOPBACK_DNS]
        );
        let record = TakeoverRecord {
            interface: service.clone(),
            original_servers: original.clone(),
            original_dhcp: false,
            original_raw: String::new(),
            applied_at_ms: 1,
        };
        backend.restore(&record).unwrap();
        assert_eq!(backend.read_dns(&service).unwrap(), original);
        std::env::remove_var("HOSTDNS_NETWORKSETUP_BIN");
        std::env::remove_var("HOSTDNS_ROUTE_BIN");
    }
}
