//! Network interface discovery, outbound IP probing and DHCP DNS snapshots.
//! 网卡枚举、出口 IP 探测与 DHCP DNS 原始快照。

use hostdns_common::NetInterface;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::Path;

use crate::acl::canonical_ip;
use crate::global_dns::TakeoverRecord;
use crate::observability::now_ms;

/// Persisted snapshot of the original system DNS servers. / 持久化的系统原始 DNS 快照。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DnsBackup {
    pub captured_at_ms: u64,
    pub nameservers: Vec<IpAddr>,
    pub source: String,
    pub raw: String,
    /// Active global takeover record; `Some` means dirty state needing rollback.
    /// 已生效的全局接管记录；为 `Some` 表示存在需回滚的脏状态。
    #[serde(default)]
    pub takeover: Option<TakeoverRecord>,
}

/// Whether an interface name looks like a virtual/VPN/tunnel adapter that
/// should not be advertised to phones as a LAN address.
/// 判断网卡名是否为不应作为局域网地址暴露给手机的虚拟/VPN/隧道网卡。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn is_virtual_interface(name: &str) -> bool {
    const VIRTUAL_PREFIXES: [&str; 20] = [
        "lo", "utun", "tun", "tap", "awdl", "llw", "bridge", "docker", "veth", "virbr", "vmnet",
        "vboxnet", "tailscale", "zt", "wg", "ppp", "gif", "stf", "anpi", "ap1",
    ];
    let lower = name.to_ascii_lowercase();
    VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| lower == *prefix || lower.starts_with(prefix))
}

/// Enumerate all network interfaces. / 枚举全部网络接口。
///
/// Time: O(I log I) for sorting I interfaces. Space: O(I). / 时间复杂度 O(I log I)，空间复杂度 O(I)。
pub fn list_interfaces() -> Vec<NetInterface> {
    let mut out = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let ip = match iface.addr {
                if_addrs::IfAddr::V4(v4) => IpAddr::V4(v4.ip),
                if_addrs::IfAddr::V6(v6) => IpAddr::V6(v6.ip),
            };
            let is_loopback = ip.is_loopback();
            let is_lan = matches!(ip, IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified())
                && !is_virtual_interface(&iface.name);
            out.push(NetInterface {
                name: iface.name,
                ip,
                is_loopback,
                is_lan,
            });
        }
    }
    out.sort_by(|a, b| {
        b.is_lan
            .cmp(&a.is_lan)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.ip.cmp(&b.ip))
    });
    out.dedup_by(|a, b| a.name == b.name && a.ip == b.ip);
    out
}

/// Detect the default outbound IP using a no-packet UDP connect.
/// 使用无发包 UDP connect 探测默认出口 IP。
///
/// Time: O(1) Space: O(1). / 时间复杂度 O(1)，空间复杂度 O(1)。
pub fn detect_outbound_ip() -> Option<IpAddr> {
    detect_outbound_ip_via("223.5.5.5:53")
}

/// Probe the outbound IP toward an arbitrary target address. / 探测到任意目标地址的出口 IP。
pub fn detect_outbound_ip_via(target: &str) -> Option<IpAddr> {
    let addr: SocketAddr = target.parse().ok()?;
    let bind = if addr.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(addr).ok()?;
    let local = socket.local_addr().ok()?;
    let ip = local.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        None
    } else {
        Some(ip)
    }
}

/// Select the LAN IP to bind: preferred if still present, else detected outbound,
/// else the first active LAN IPv4.
/// 选择要绑定的局域网 IP：首选仍存在则用之，否则使用探测到的出口 IP，再否则取首个活跃局域网 IPv4。
///
/// Time: O(I) Space: O(1). / 时间复杂度 O(I)，空间复杂度 O(1)。
pub fn select_lan_ip(preferred: Option<IpAddr>, interfaces: &[NetInterface]) -> Option<IpAddr> {
    if let Some(preferred) = preferred {
        if interfaces.iter().any(|i| i.is_lan && i.ip == preferred) {
            return Some(preferred);
        }
    }
    if let Some(detected) = detect_outbound_ip() {
        if interfaces.iter().any(|i| i.is_lan && i.ip == detected) {
            return Some(detected);
        }
    }
    interfaces.iter().find(|i| i.is_lan).map(|i| i.ip)
}

/// All local IPs (interfaces + loopback) used for loop prevention.
/// 用于防环路的本机全部 IP（网卡 + 回环）。
pub fn local_ip_set(interfaces: &[NetInterface]) -> HashSet<IpAddr> {
    let mut set: HashSet<IpAddr> = interfaces
        .iter()
        .map(|i| canonical_ip(i.ip))
        .collect();
    set.insert(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    set.insert(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST));
    set
}

/// Stable fingerprint of interfaces for change detection. / 用于检测网卡变更的稳定指纹。
pub fn interface_fingerprint(interfaces: &[NetInterface]) -> Vec<(String, IpAddr)> {
    let mut fp: Vec<(String, IpAddr)> = interfaces
        .iter()
        .filter(|i| !i.is_loopback)
        .map(|i| (i.name.clone(), i.ip))
        .collect();
    fp.sort();
    fp
}

/// Capture a raw snapshot of the system's current DNS servers. / 抓取当前系统 DNS 原始快照。
///
/// Time: O(S) where S is output size. Space: O(S). / 时间复杂度 O(S)，空间复杂度 O(S)。
pub fn capture_dhcp_dns() -> DnsBackup {
    let (source, raw, nameservers) = platform_dns_servers();
    DnsBackup {
        captured_at_ms: now_ms(),
        nameservers,
        source,
        raw,
        takeover: None,
    }
}

#[cfg(target_os = "macos")]
fn platform_dns_servers() -> (String, String, Vec<IpAddr>) {
    let output = std::process::Command::new("scutil").arg("--dns").output();
    match output {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout).to_string();
            let mut servers = Vec::new();
            for line in raw.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("nameserver[") {
                    if let Some((_, value)) = rest.split_once(':') {
                        if let Ok(ip) = value.trim().parse::<IpAddr>() {
                            push_unique(&mut servers, ip);
                        }
                    }
                }
            }
            ("scutil".to_string(), raw, servers)
        }
        _ => (String::new(), String::new(), Vec::new()),
    }
}

#[cfg(target_os = "linux")]
fn platform_dns_servers() -> (String, String, Vec<IpAddr>) {
    let raw = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let mut servers = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("nameserver") {
            if let Some(token) = rest.split_whitespace().next() {
                if let Ok(ip) = token.parse::<IpAddr>() {
                    push_unique(&mut servers, ip);
                }
            }
        }
    }
    ("resolv.conf".to_string(), raw, servers)
}

#[cfg(target_os = "windows")]
fn platform_dns_servers() -> (String, String, Vec<IpAddr>) {
    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "(Get-DnsClientServerAddress -AddressFamily IPv4 | Where-Object { $_.ServerAddresses }).ServerAddresses",
        ])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let raw = String::from_utf8_lossy(&out.stdout).to_string();
            let mut servers = Vec::new();
            for line in raw.lines() {
                if let Ok(ip) = line.trim().parse::<IpAddr>() {
                    push_unique(&mut servers, ip);
                }
            }
            ("powershell".to_string(), raw, servers)
        }
        _ => (String::new(), String::new(), Vec::new()),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn platform_dns_servers() -> (String, String, Vec<IpAddr>) {
    (String::new(), String::new(), Vec::new())
}

fn push_unique(list: &mut Vec<IpAddr>, ip: IpAddr) {
    let canonical = canonical_ip(ip);
    if !list.contains(&canonical) {
        list.push(canonical);
    }
}

/// Usable (non-loopback, non-unspecified) DNS servers from a backup.
/// 从备份中提取可用的（非回环、非未指定）DNS 服务器。
pub fn usable_nameservers(backup: &DnsBackup) -> Vec<IpAddr> {
    backup
        .nameservers
        .iter()
        .map(|ip| canonical_ip(*ip))
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect()
}

/// Path of `dns_backup.json` inside the config directory. / 配置目录下的备份文件路径。
pub fn backup_path(config_dir: &Path) -> std::path::PathBuf {
    config_dir.join("dns_backup.json")
}

/// Load an existing backup snapshot. / 读取已有备份快照。
pub fn load_backup(config_dir: &Path) -> Option<DnsBackup> {
    let raw = std::fs::read_to_string(backup_path(config_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Save a backup snapshot atomically (temp file + rename). / 原子保存备份快照。
pub fn save_backup(config_dir: &Path, backup: &DnsBackup) -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir)?;
    let path = backup_path(config_dir);
    let tmp = config_dir.join("dns_backup.json.tmp");
    let json = serde_json::to_string_pretty(backup)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Capture and persist a fresh DHCP DNS snapshot, preserving the previous
/// snapshot when the new capture has no usable servers (e.g. after takeover).
/// 抓取并持久化新的 DHCP DNS 快照；若新快照无可用服务器（如已被接管）则保留旧快照。
///
/// Time: O(S). Space: O(S). / 时间复杂度 O(S)，空间复杂度 O(S)。
pub fn refresh_dhcp_snapshot(config_dir: &Path) -> DnsBackup {
    let previous = load_backup(config_dir);
    // While global takeover is active, never overwrite the original snapshot.
    // 全局接管生效期间绝不覆盖原始快照。
    if let Some(prev) = &previous {
        if prev.takeover.is_some() {
            return prev.clone();
        }
    }
    let fresh = capture_dhcp_dns();
    if usable_nameservers(&fresh).is_empty() {
        if let Some(previous) = previous {
            return previous;
        }
    }
    let _ = save_backup(config_dir, &fresh);
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_prefers_configured_lan_ip_then_falls_back() {
        let interfaces = vec![
            NetInterface {
                name: "lo0".into(),
                ip: "127.0.0.1".parse().unwrap(),
                is_loopback: true,
                is_lan: false,
            },
            NetInterface {
                name: "en0".into(),
                ip: "192.168.50.10".parse().unwrap(),
                is_loopback: false,
                is_lan: true,
            },
            NetInterface {
                name: "en1".into(),
                ip: "10.1.2.3".parse().unwrap(),
                is_loopback: false,
                is_lan: true,
            },
        ];
        assert_eq!(
            select_lan_ip(Some("10.1.2.3".parse().unwrap()), &interfaces),
            Some("10.1.2.3".parse().unwrap())
        );
        // Stale preference falls back to detected/first LAN interface.
        let fallback = select_lan_ip(Some("172.16.0.9".parse().unwrap()), &interfaces);
        assert!(fallback.is_some());
        assert_ne!(fallback, Some("172.16.0.9".parse().unwrap()));
    }

    #[test]
    fn backup_roundtrip_and_usable_filter() {
        let dir = tempfile::tempdir().unwrap();
        let backup = DnsBackup {
            captured_at_ms: 123,
            nameservers: vec![
                "127.0.0.1".parse().unwrap(),
                "10.0.0.2".parse().unwrap(),
                "223.5.5.5".parse().unwrap(),
            ],
            source: "test".into(),
            raw: "raw".into(),
            takeover: None,
        };
        save_backup(dir.path(), &backup).unwrap();
        let loaded = load_backup(dir.path()).unwrap();
        assert_eq!(loaded, backup);
        assert_eq!(
            usable_nameservers(&loaded),
            vec![
                "10.0.0.2".parse::<IpAddr>().unwrap(),
                "223.5.5.5".parse::<IpAddr>().unwrap()
            ]
        );
    }

    #[test]
    fn list_interfaces_includes_loopback_and_sorted_lan_first() {
        let ifaces = list_interfaces();
        assert!(!ifaces.is_empty());
        let first_non_lan = ifaces.iter().position(|i| !i.is_lan);
        let last_lan = ifaces.iter().rposition(|i| i.is_lan);
        if let (Some(nl), Some(ll)) = (first_non_lan, last_lan) {
            assert!(ll < nl, "LAN interfaces should sort first");
        }
    }

    #[test]
    fn virtual_interfaces_are_excluded_from_lan() {
        assert!(is_virtual_interface("utun4"));
        assert!(is_virtual_interface("lo0"));
        assert!(is_virtual_interface("docker0"));
        assert!(is_virtual_interface("tailscale0"));
        assert!(is_virtual_interface("bridge0"));
        assert!(!is_virtual_interface("en0"));
        assert!(!is_virtual_interface("en1"));
        assert!(!is_virtual_interface("eth0"));
        assert!(!is_virtual_interface("wlan0"));
        assert!(!is_virtual_interface("Wi-Fi"));
    }

    #[test]
    fn outbound_probe_returns_non_loopback_or_none() {
        if let Some(ip) = detect_outbound_ip() {
            assert!(!ip.is_loopback());
            assert!(!ip.is_unspecified());
        }
    }
}
