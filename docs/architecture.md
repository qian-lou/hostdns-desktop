# HostDNS Technical Architecture

> 中文摘要：本文档面向开源贡献者与企业安全评审人员，阐述 HostDNS 的双进程权限隔离设计、无锁规则引擎、RRType 响应决策矩阵、分层上游转发及微批可观测日志链路。完整产品需求见 [prd.md](prd.md)。

HostDNS separates an **unprivileged desktop UI** from a **minimal privileged DNS daemon (`hostdns-core`)**. This architecture allows desktop developers and mobile test devices (iOS / Android) to share port `53` DNS resolution without VPN tunnels, proxy conflicts, or repeated admin prompts.

---

## 1. Dual-Process Privilege Separation

```mermaid
flowchart TB
  subgraph Clients["Clients / 接入终端"]
    Phone["Mobile Device (iOS / Android)<br/>Wi-Fi DNS → Host LAN IP"]
    Local["Local Computer<br/>macOS /etc/resolver or System DNS"]
  end

  subgraph Core["Privileged Core Daemon · hostdns-core (Rust / Tokio)"]
    Listener["Interface-Scoped Listeners<br/>Selected LAN IP + 127.0.0.1 :53 (UDP/TCP)"]
    Guard["Security Guardrails<br/>RFC 1918 ACL · 200 QPS Token Bucket"]
    Engine["Lock-Free Rule Engine<br/>ArcSwap&lt;RuleSnapshot&gt; · O(L)"]
    Matrix["RRType Response Matrix<br/>A / AAAA / HTTPS(65) / SVCB(64)"]
    Upstream["Layered Upstream Forwarder<br/>Split DNS · Loop Guard · Timeout & Semaphore"]
    Diag["Embedded Diagnostics HTTP (:5380)<br/>check.hostdns.internal"]
    Obs["Observability Pipeline<br/>try_send → MPSC(4096) → Ring(10,000)"]
  end

  subgraph GUI["Unprivileged Desktop GUI · Tauri v2 + React 19"]
    Shell["Tauri Shell & System Tray<br/>(Standard User Permissions)"]
    UI["Rule Editor (CodeMirror 6)<br/>Virtualized Logs (TanStack Virtual)"]
  end

  Phone -->|"DNS :53"| Listener
  Phone -.->|"QR Check :5380"| Diag
  Local -->|"DNS :53"| Listener
  Listener --> Guard --> Engine
  Engine -->|"Rule Hit"| Matrix
  Engine -->|"Rule Miss"| Upstream
  Matrix -.->|"Non-blocking"| Obs
  Upstream -.->|"Non-blocking"| Obs
  Shell <-->|"Local IPC<br/>UDS 0600 + SO_PEERCRED<br/>Win Named Pipe User SID ACL"| Core
  Obs -->|"50ms / 50 records<br/>Micro-batch Channel"| Shell
  Shell <--> UI
```

### Security & Isolation Boundaries

| Boundary | Mechanism |
| --- | --- |
| **Executable Location** | Protected root/admin-only path when installed as a system service: `/Library/PrivilegedHelperTools/com.hostdns.core` (macOS), `/usr/local/lib/hostdns/hostdns-core` (Linux), `%ProgramFiles%\HostDNS\hostdns-core.exe` (Windows). |
| **Local IPC Authentication** | macOS/Linux: Unix Domain Socket (`0600`) with `SO_PEERCRED` UID verification. Windows: Named Pipe restricted via ACL to the installing user's SID. |
| **Network Binding** | Explicit binding to the selected LAN interface IP and `127.0.0.1` (UDP & TCP). Never binds blindly to `0.0.0.0:53`, avoiding conflicts with `systemd-resolved`, Docker, VPN/proxy clients, or OS hotspots. |
| **Abuse Protection** | Source IP ACL defaults to loopback + RFC 1918 private LAN ranges. Per-source token bucket rate limit defaults to `200 QPS`. |
| **Webview Hardening** | Strict CSP in `src-tauri/tauri.conf.json` (`default-src 'self'`, `script-src 'self'`, `object-src 'none'`, `base-uri 'none'`). |

---

## 2. Lock-Free Rule Engine

Hot-path DNS resolution reads an immutable snapshot through `ArcSwap<RuleSnapshot>` without acquiring any mutex or RwLock. Configuration updates compile a fresh snapshot off the hot path and swap it atomically.

### Precedence Order

When multiple active sources match the same domain:

1. Personal active environment (mutually exclusive radio group)
2. Personal general rule groups (stackable checkboxes)
3. Team environment delivered via subscription (`#! environment`)
4. Team shared rules (`#! general` or top-level subscription rules)

Within the same precedence tier, **exact domain matches always take priority over wildcard matches**, and longer wildcard suffixes win over shorter ones. Following RFC semantics, `*.example.com` does **not** match the apex `example.com`.

### Complexity

| Operation | Data Structure | Time | Space |
| --- | --- | --- | --- |
| Exact match | `HashMap<CompactString, SmallVec<[IpAddr; 2]>>` | `O(L)` | `O(N · L)` |
| Wildcard match | Reverse-label radix trie (longest suffix) | `O(L)` | `O(N · L)` |
| Snapshot reload | Background build + `ArcSwap::store` | `O(1)` swap | `O(N · L)` |

*(Where `L` is domain length in bytes/labels and `N` is the number of active rules.)*

### Fault-Tolerant Reload

Rule editing is debounced and parsed line-by-line. A malformed line is highlighted inline in CodeMirror and skipped without disrupting any valid rule in the same group or environment.

---

## 3. RRType Response Matrix

Custom rules return a configurable low TTL (default **`1s`**, adjustable `0–60s`) to eliminate browser/OS cache black holes while avoiding retry storms triggered by `TTL = 0`.

| Configured Rule | `A` | `AAAA` | `HTTPS (65)` / `SVCB (64)` | Other (`TXT`, `MX`, `SRV`, …) |
| --- | --- | --- | --- | --- |
| IPv4 only | IPv4 (`TTL=1`) | `NOERROR` NODATA (`TTL=1`) | `NOERROR` NODATA (`TTL=1`) | Forward upstream |
| IPv6 only | `NOERROR` NODATA (`TTL=1`) | IPv6 (`TTL=1`) | `NOERROR` NODATA (`TTL=1`) | Forward upstream |
| IPv4 & IPv6 | IPv4 (`TTL=1`) | IPv6 (`TTL=1`) | `NOERROR` NODATA (`TTL=1`) | Forward upstream |

Returning short-TTL `NOERROR` NODATA for `HTTPS(65)` and `SVCB(64)` prevents modern mobile/browser clients (such as iOS and Chromium) from bypassing local IPv4 overrides via QUIC/ESNI hints.

---

## 4. Layered Upstream Forwarding & Loop Prevention

Unmatched queries follow a strict enterprise-friendly pipeline:

1. **Conditional Forwarding (`#! forward`)** — Domains and subdomains matching configured forwarding rules route directly to their designated DNS servers.
2. **Primary (Corporate / DHCP) DNS** — Snapshotted prior to system DNS takeover and queried first.
3. **Internal Domain Guard (`#! internal`)** — Single-label hostnames, common internal suffixes (`internal`, `local`, `lan`, `corp`, etc.), private reverse PTR lookups, and configured internal domains are **never** leaked to fallback public DNS.
4. **Fallback Public DNS** — Used only when primary upstreams fail/timeout for non-internal queries.
5. **Anti-Loop & Circuit Breaker** — `127.0.0.0/8`, `::1`, and all local interface IPs are forcibly excluded from upstreams. Upstream requests enforce a strict timeout (`2000ms`) and bounded concurrency (`Semaphore`).

---

## 5. Non-Blocking Observability Pipeline

```text
DNS Hot Path
  └─ try_send() (non-blocking, drops counted when full)
       └─ Bounded MPSC Channel (4,096)
            └─ Ring Buffer (10,000 records)
                 └─ Micro-Batch Flusher (50ms or 50 records)
                      └─ Tauri IPC Channel (paused when window hidden in tray)
                           └─ TanStack Virtual Log Table
```

This guarantees that bursts of DNS traffic or a paused/minimized UI never stall packet resolution.

---

## 6. Local Device & Phone Diagnostics Flow

Rules pointing to `127.0.0.1` or `::1` automatically resolve to the host computer's LAN IP when queried from another device on the network.

The embedded HTTP diagnostics server (`check.hostdns.internal`, default port `5380`, auto-incrementing on conflict) avoids `.local` mDNS hijacking on iOS/Android. When a user scans the QR code in HostDNS, the desktop UI tracks real-time progress across page load, DNS resolution, and DoH/private-DNS bypass detection.

---

## 7. Team Configuration & Subscriptions

Remote subscriptions enforce **HTTPS-only** transport, size/timeout limits, and explicit user confirmation via a diff dialog before applying changes. They accept standard `hosts` syntax as well as `#!` directives (`environment`, `general`, `internal`, `forward`).

For detailed directive syntax and operational paths, see [README.md](../README.md) and [README.zh-CN.md](../README.zh-CN.md).
