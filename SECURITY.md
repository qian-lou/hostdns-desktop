# Security Policy / 安全策略

## Supported Versions / 支持的版本

| Version | Supported |
| --- | --- |
| `0.1.x` | :white_check_mark: |
| `< 0.1.0` | :x: |

We recommend always running the latest released version and keeping the privileged `hostdns-core` system service updated to match the desktop app version.

建议始终使用最新版本，并在升级桌面应用后同步更新特权 `hostdns-core` 系统服务版本。

---

## Reporting a Vulnerability / 上报安全漏洞

**Please do NOT report security vulnerabilities through public GitHub issues, pull requests, or discussions.**

**请勿通过公开的 GitHub Issue、PR 或讨论区披露安全漏洞。**

Please submit a private report via GitHub Security Advisories:

- **URL:** https://github.com/qian-lou/hostdns-desktop/security/advisories/new

Include as much of the following as possible:

1. Affected version(s), operating system, and DNS service mode (system service vs. unprivileged high port).
2. Clear reproduction steps or a minimal proof of concept.
3. Expected security impact (e.g., privilege escalation, IPC bypass, DNS spoofing outside ACL, config tampering).
4. Optional suggested remediation.

### Response SLA / 响应时间目标

| Stage | Target |
| --- | --- |
| Initial acknowledgement / 首次确认 | Within **48 hours** |
| Triage & severity assessment / 评估与分级 | Within **7 days** |
| Patch & coordinated disclosure / 修复与协调披露 | Based on severity (Critical/High prioritized) |

---

## Security Architecture & Boundaries / 安全架构与边界

Because HostDNS optionally runs a privileged background daemon (`hostdns-core`) to bind UDP/TCP port `53`, it enforces defense-in-depth boundaries:

由于 HostDNS 可选安装特权后台服务（`hostdns-core`）以监听 `53` 端口，项目内置了以下纵深防御边界：

1. **Privilege Separation / 权限隔离**
   - The desktop UI (`Tauri v2 + React`) runs as an unprivileged standard user.
   - Only `hostdns-core` runs with elevated privileges and resides in a root/admin-only path (`/Library/PrivilegedHelperTools/com.hostdns.core` on macOS, `/usr/local/lib/hostdns/hostdns-core` on Linux, `%ProgramFiles%\HostDNS\hostdns-core.exe` on Windows).
2. **Authenticated Local IPC / 本地 IPC 鉴权**
   - macOS / Linux: Unix Domain Socket with `0600` permissions and `SO_PEERCRED` verification ensuring only the installing desktop UID can connect.
   - Windows: Named Pipe protected by an ACL restricted to the installing user's SID.
3. **DNS Abuse & Loop Protection / DNS 滥用与环路防护**
   - Source IP ACL defaults to loopback and RFC 1918 private LAN ranges (preventing open-resolver exposure).
   - Per-source token-bucket rate limiting (default `200 QPS`).
   - Upstream loop-prevention blacklist automatically excludes `127.0.0.0/8`, `::1`, and all local interface IPs.
   - Upstream requests enforce a strict timeout and bounded concurrency (`Semaphore`).
4. **Remote Subscription Safety / 远程订阅安全**
   - HTTPS-only transport (`http://` is rejected).
   - Response size and timeout limits enforced.
   - Changes require explicit review and confirmation in the diff dialog before taking effect; bearer tokens are sent solely over HTTPS `Authorization: Bearer`.
5. **Safe System DNS Rollback / 系统 DNS 安全回滚**
   - Full-system DNS takeover snapshots original DHCP/static DNS settings before modification and automatically restores them on stop, exit, or heartbeat loss.
6. **Desktop Webview Hardening / 桌面端 Webview 加固**
   - Strict CSP configured in `src-tauri/tauri.conf.json` (`default-src 'self'`, `script-src 'self'`, `object-src 'none'`, `base-uri 'none'`).

## Scope Notes / 范围说明

- Issues involving intentionally misconfigured corporate networks, untrusted public Wi-Fi AP isolation, or ad-hoc unsigned local builds without code-signing secrets are generally considered operational notes rather than vulnerabilities.
- Prebuilt releases built without signing secrets will trigger OS Gatekeeper/SmartScreen warnings; always verify release artifacts against the published `SHA256SUMS.txt`.
