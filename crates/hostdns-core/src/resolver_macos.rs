//! macOS `/etc/resolver/<domain>` per-domain takeover (zero global DNS risk).
//! macOS `/etc/resolver/<domain>` 分域接管（零全局断网风险）。

use std::fs;
use std::path::{Path, PathBuf};

/// Marker comment identifying files managed by HostDNS. / 标识 HostDNS 托管文件的注释。
const MARKER: &str = "# hostdns-managed";

/// Whether the current platform supports `/etc/resolver`. / 当前平台是否支持 `/etc/resolver`。
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Resolver directory, overridable for tests. / 解析器目录，测试时可通过环境变量覆盖。
pub fn resolver_dir() -> PathBuf {
    std::env::var_os("HOSTDNS_RESOLVER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/etc/resolver"))
}

/// Normalize a takeover domain (accepts `*.dev.com` / `Dev.COM.` -> `dev.com`).
/// 规范化接管域名（支持 `*.dev.com` / `Dev.COM.` -> `dev.com`）。
///
/// Time: O(L) Space: O(L). / 时间复杂度 O(L)，空间复杂度 O(L)。
pub fn normalize_resolver_domain(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    let lower = lower.strip_prefix("*.").unwrap_or(&lower);
    let domain = lower.trim_matches('.').to_string();
    if domain.is_empty()
        || domain.len() > 253
        || domain.contains("..")
        || domain.contains('/')
        || domain.contains('\\')
        || !domain
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(format!("无效的接管域名: {raw}"));
    }
    Ok(domain)
}

fn is_managed(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|content| content.starts_with(MARKER))
}

fn managed_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut domains: Vec<String> = entries
        .flatten()
        .filter(|entry| is_managed(&entry.path()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    domains.sort();
    domains
}

/// Domains whose resolver files on disk are managed by HostDNS.
/// 磁盘上由 HostDNS 托管的接管域名。
pub fn managed_domains() -> Vec<String> {
    if SUPPORTED {
        managed_in(&resolver_dir())
    } else {
        Vec::new()
    }
}

/// Make the managed resolver files match `domains`, all pointing at 127.0.0.1:<port>.
/// Files that belong to other software are never modified.
/// 使托管的 resolver 文件与 `domains` 一致并指向 127.0.0.1:<port>，绝不修改其他软件的文件。
///
/// Time: O(D) file writes. Space: O(D). / 时间复杂度 O(D)，空间复杂度 O(D)。
pub fn apply_resolver(domains: &[String], port: u16) -> Result<Vec<String>, String> {
    if !SUPPORTED {
        return Err("仅 macOS 支持 /etc/resolver 分域接管".to_string());
    }
    apply_in(&resolver_dir(), domains, port)
}

fn apply_in(dir: &Path, domains: &[String], port: u16) -> Result<Vec<String>, String> {
    let mut applied: Vec<String> = Vec::with_capacity(domains.len());
    for raw in domains {
        let domain = normalize_resolver_domain(raw)?;
        if !applied.contains(&domain) {
            applied.push(domain);
        }
    }
    // Check everything before writing so that a conflict leaves nothing half-applied.
    // 先整体检查再写入，避免冲突时只应用了一部分。
    let foreign: Vec<&str> = applied
        .iter()
        .filter(|domain| {
            let path = dir.join(domain.as_str());
            path.symlink_metadata().is_ok() && !is_managed(&path)
        })
        .map(String::as_str)
        .collect();
    if !foreign.is_empty() {
        return Err(format!(
            "{} 下已存在其他软件（如 VPN）创建的配置，未做任何修改: {}",
            dir.display(),
            foreign.join("、")
        ));
    }

    let mut content = format!("{MARKER}\nnameserver 127.0.0.1\n");
    if port != 53 {
        content.push_str(&format!("port {port}\n"));
    }
    content.push_str("timeout 2\n");
    if !applied.is_empty() {
        fs::create_dir_all(dir)
            .map_err(|e| format!("创建 {} 失败（需要管理员权限）: {e}", dir.display()))?;
    }
    for domain in &applied {
        let path = dir.join(domain);
        if fs::read_to_string(&path).is_ok_and(|existing| existing == content) {
            continue;
        }
        fs::write(&path, &content)
            .map_err(|e| format!("写入 {} 失败（需要管理员权限）: {e}", path.display()))?;
    }
    let stale: Vec<String> = managed_in(dir)
        .into_iter()
        .filter(|domain| !applied.contains(domain))
        .collect();
    remove_in(dir, &stale)?;
    Ok(applied)
}

/// Remove every resolver file managed by HostDNS. / 删除全部由 HostDNS 托管的 resolver 文件。
///
/// Time: O(D) file operations. Space: O(D). / 时间复杂度 O(D)，空间复杂度 O(D)。
pub fn remove_resolver() -> Result<(), String> {
    if !SUPPORTED {
        return Err("仅 macOS 支持 /etc/resolver 分域接管".to_string());
    }
    let dir = resolver_dir();
    remove_in(&dir, &managed_in(&dir))
}

fn remove_in(dir: &Path, domains: &[String]) -> Result<(), String> {
    for domain in domains {
        let path = dir.join(domain);
        fs::remove_file(&path)
            .map_err(|e| format!("删除 {} 失败（需要管理员权限）: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_domains() {
        assert_eq!(normalize_resolver_domain("*.Dev.COM.").unwrap(), "dev.com");
        assert_eq!(normalize_resolver_domain("api.test.local").unwrap(), "api.test.local");
        assert!(normalize_resolver_domain("../etc/passwd").is_err());
        assert!(normalize_resolver_domain("").is_err());
        assert!(normalize_resolver_domain("a..b").is_err());
    }

    #[test]
    fn apply_replaces_managed_files_and_removes_all() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let applied = apply_in(dir, &["*.dev.com".into(), "corp.internal".into()], 15353).unwrap();
        assert_eq!(applied, vec!["dev.com".to_string(), "corp.internal".to_string()]);
        let content = fs::read_to_string(dir.join("dev.com")).unwrap();
        assert!(content.contains("nameserver 127.0.0.1"));
        assert!(content.contains("port 15353"));

        // A new list drops earlier domains and follows the port. / 新列表移除旧域名并更新端口。
        apply_in(dir, &["dev.com".into()], 53).unwrap();
        assert_eq!(managed_in(dir), vec!["dev.com".to_string()]);
        assert!(!fs::read_to_string(dir.join("dev.com")).unwrap().contains("port"));

        remove_in(dir, &managed_in(dir)).unwrap();
        assert!(managed_in(dir).is_empty());
    }

    #[test]
    fn files_from_other_software_are_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join("corp.internal"), "nameserver 10.0.0.2\n").unwrap();
        let err = apply_in(dir, &["dev.com".into(), "corp.internal".into()], 53).unwrap_err();
        assert!(err.contains("corp.internal"));
        assert!(!dir.join("dev.com").exists());
        remove_in(dir, &managed_in(dir)).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("corp.internal")).unwrap(),
            "nameserver 10.0.0.2\n"
        );
    }
}
