<p align="center">
  <img src="./public/logo.svg" alt="HostDNS logo" width="76" height="76" />
</p>

<h1 align="center">HostDNS</h1>

<p align="center">
  <strong>Desktop local DNS &amp; Hosts manager — switch once, every device follows.</strong><br />
  Built with Rust, Tokio, <code>hickory-proto</code>, Tauri v2, and React 19.
</p>

<p align="center">
  <a href="./README.md"><strong>English</strong></a>
  &nbsp;·&nbsp;
  <a href="./README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="https://qian-lou.github.io/hostdns-desktop/">
    <img src="https://img.shields.io/badge/Website-GitHub%20Pages-5f7a3c?style=flat-square&logo=githubpages&logoColor=white" alt="Website" />
  </a>
  <a href="https://github.com/qian-lou/hostdns-desktop/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/qian-lou/hostdns-desktop/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status" />
  </a>
  <a href="https://github.com/qian-lou/hostdns-desktop/releases">
    <img src="https://img.shields.io/github/v/release/qian-lou/hostdns-desktop?style=flat-square&color=262523" alt="Latest Release" />
  </a>
  <a href="./LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-35689a?style=flat-square" alt="License: MIT" />
  </a>
  <img src="https://img.shields.io/badge/Rust-stable-c4623f?style=flat-square&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Tauri-v2-24C8DB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
  <img src="https://img.shields.io/badge/Platform-macOS%20%7C%20Windows%20%7C%20Linux-555?style=flat-square" alt="Platforms" />
</p>

---

HostDNS is a lightweight desktop local DNS and Hosts manager designed for engineering and QA teams. Point your computer and phones to your machine's DNS, then switch environments once to take effect across every device—with wildcard domains, `CNAME` rules, per-device environment binding, and real-time query observability.

- **Official Website:** https://qian-lou.github.io/hostdns-desktop/
- **Architecture Deep Dive:** [docs/architecture.md](docs/architecture.md)
- **Product Requirements:** [docs/prd.md](docs/prd.md)

## Why HostDNS?

| Capability | HostDNS | System Hosts / SwitchHosts | Packet Proxy / Local VPN |
| --- | :---: | :---: | :---: |
| Mobile devices (iOS / Android) zero-app setup | **Yes (Wi-Fi DNS)** | No | Requires proxy / cert / VPN |
| Wildcard domains (`*.dev.example.com`) | **Yes** | No | Partial |
| `CNAME` rules & dual-stack `A`/`AAAA`/`HTTPS(65)` handling | **Yes** | No | Partial |
| Per-device environment isolation | **Yes** | No | Complex |
| Coexists with corporate VPN / proxy tools | **Yes** | Yes | Often conflicts |
| Real-time query logs, QPS & hit rate | **Yes** | No | Heavyweight |

## Architecture

HostDNS uses a **dual-process privilege-separation model**: the desktop UI runs unprivileged while `hostdns-core` binds port `53` only to your selected LAN interface and loopback.

```mermaid
flowchart LR
  Phone["Mobile (iOS/Android)<br/>Wi-Fi DNS"] --> Core
  Mac["Local Host<br/>/etc/resolver or System DNS"] --> Core
  Core["hostdns-core (Rust / Tokio)<br/>ArcSwap · Radix Trie · RFC 1918 ACL"]
  GUI["Tauri v2 + React 19<br/>(Unprivileged UI)"] <-->|"UDS 0600 + SO_PEERCRED<br/>Win Named Pipe SID ACL"| Core
  Core -->|"Rule Hit · TTL=1s"| Reply["Instant Local Response"]
  Core -->|"Rule Miss · Split DNS"| Upstream["Corporate → Fallback DNS"]
```

Read the full engineering details and security boundaries in [docs/architecture.md](docs/architecture.md).

## Key Features

- **Lock-free DNS rule engine**: `ArcSwap<RuleSnapshot>` with `O(L)` exact `HashMap` lookup and reverse-label wildcard matching.
- **Mobile-first testing**: Built-in QR code guide and embedded HTTP diagnostics page (`check.hostdns.internal`) with live step-by-step status and DoH/private-DNS bypass detection.
- **Per-device environments**: Bind individual phones or test machines to different environments simultaneously.
- **Smart `127.0.0.1` / `::1` mapping**: Rules pointing to loopback on your computer automatically return your LAN IP when queried from other devices.
- **Corporate network friendly**: Snapshots original DHCP DNS, supports `#! forward` Split DNS, prevents leaking internal domains to public DNS, and guards against upstream loops.
- **Team subscriptions (`#!` directives)**: HTTPS-only subscriptions with explicit diff confirmation before changes take effect.
- **Observability built in**: Non-blocking bounded MPSC → `10,000`-record ring buffer → micro-batched virtualized log viewer.
- **SwitchHosts compatibility**: Import system `/etc/hosts` or SwitchHosts files, and export standard or team configuration documents.

## Quick Start

### Prerequisites

- **Rust** (`stable`)
- **Node.js** `22`
- **pnpm** `10`
- [Tauri v2 system prerequisites](https://v2.tauri.app/start/prerequisites/)

### Development & Build

```bash
pnpm install
pnpm tauri:dev
```

To preview the UI in a browser with mock data:

```bash
pnpm dev
```

Tests and production build:

```bash
cargo test --locked -p hostdns-common -p hostdns-core
pnpm sidecar:dev && cargo test --locked -p hostdns-gui
pnpm build
pnpm tauri:build
```

> The UI uses customized [shadcn/ui](https://ui.shadcn.com/) components under `src/components/ui`. Do **not** overwrite existing files when adding new components with `pnpm dlx shadcn@latest add`.

## Port 53 & Privileged System Service

Mobile devices can only use DNS port `53`, which requires elevated privileges.

- **Install System Service (Recommended)**: Open **Settings → General** and click **Install** (prompts once for your password). The service listens on port `53`, starts at boot, keeps running when the UI closes, and migrates existing rules automatically.
- **Without System Service**: Change the DNS port to a high port (e.g. `15353`) for local-only usage. The core process stops when the UI exits.

Operational notes:

- Protected binary paths: `/Library/PrivilegedHelperTools/com.hostdns.core` (macOS), `/usr/local/lib/hostdns/hostdns-core` (Linux), `%ProgramFiles%\HostDNS\hostdns-core.exe` (Windows).
- Only the installing desktop user can connect to the service over local IPC.
- Service configuration paths: `/Library/Application Support/HostDNS` (macOS), `/var/lib/hostdns` (Linux), `%ProgramData%\HostDNS` (Windows). During migration the newer config wins and the other is backed up alongside it.
- Uninstalling inside the app restores rules back into the app and reverts the port to its pre-install value.

CLI installation is also available (`--import-config` is optional):

```bash
cargo build --release -p hostdns-core
sudo scripts/install-service.sh --import-config "$HOME/Library/Application Support/hostdns/config.json"
```

On Windows, run `scripts/install-service.ps1` from an elevated PowerShell. Use `--allow-user` (UID on Unix, SID on Windows) if elevating under a different admin account. Corresponding `uninstall-service` scripts do not migrate rules back to the app.

## Connecting a Phone

1. Click **Connect Phone** in the app and scan the QR code to open the check page.
2. Set your phone's Wi-Fi DNS to the address shown on the page.
3. The desktop dialog updates live as your phone advances, and the phone page automatically switches to **Connected**.

Rules targeting `127.0.0.1` or `::1` resolve to your computer's LAN IP for external devices.

## Local Computer Resolution

Configure which domains on the host computer go through HostDNS in **Settings → Local Resolution**:

- **Specific domains (macOS only)**: Writes entries to `/etc/resolver` only while HostDNS is running, without overwriting files created by other tools.
- **All domains (experimental)**: Points system DNS to `127.0.0.1` and automatically restores original settings on stop, exit, or heartbeat loss. A **Reset System DNS** button is available as a fallback.

## Remote Subscriptions & Team Config

Only **HTTPS** URLs are allowed. New content must be reviewed and confirmed in the diff dialog before taking effect; the last confirmed snapshot remains active until then. Private endpoints may use an access token sent as `Authorization: Bearer`.

Subscriptions accept standard `hosts` files or `#!` directives to distribute complete environments:

```text
# Rules shared across all environments
10.0.0.9 sso.example.com

#! internal example.com
#! forward example.com 10.0.0.2 10.0.0.3

#! environment Development
10.0.1.1 api.example.com

#! environment Staging
10.0.2.1 api.example.com

#! general
10.0.0.8 metrics.example.com
```

| Directive | Description |
| --- | --- |
| `#! environment <name>` | Following rules belong to this environment (up to 64 environments) |
| `#! general` | Following rules apply to all environments again |
| `#! internal <domain>...` | Prevent these domains from falling back to public DNS |
| `#! forward <domain> <dns>...` | Conditionally forward this domain and its subdomains |

The easiest workflow is to configure one workstation and export the team configuration file from **Import / Export**.

Precedence for duplicate domains: personal environment → personal general rules → team environment → subscription shared rules. Exact domains always override wildcards, and the editor highlights rules shadowed by a more specific match.

## Upstream DNS & Internal Domains

Unmatched domains go to corporate DNS first and fall back to public DNS only when all primary servers fail. Single-label hostnames, internal suffixes (`internal`, `local`, `lan`, `corp`, etc.), private reverse lookups, and domains configured in **Settings → Upstream DNS** never fall back to public DNS.

## Releases & Code Signing

1. Bump the version consistently across `Cargo.toml`, `package.json`, and `src-tauri/tauri.conf.json`.
2. Push a matching Git tag (e.g., `v1.0.0`).
3. [release.yml](.github/workflows/release.yml) builds macOS (Apple Silicon & Intel) and Windows installers, generates `SHA256SUMS.txt`, and automatically publishes the GitHub Release (tags containing `-`, such as `v1.1.0-rc.1`, are marked as prereleases).

Configure these Actions secrets to enable automatic signing (unsigned builds trigger OS Gatekeeper/SmartScreen warnings):

| Platform | Secrets |
| --- | --- |
| macOS signing | `APPLE_CERTIFICATE` (Base64 `.p12`), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` |
| macOS notarization | `APPLE_ID`, `APPLE_PASSWORD` (app-specific password), `APPLE_TEAM_ID` |
| Windows signing | `WINDOWS_CERTIFICATE` (Base64 `.pfx`), `WINDOWS_CERTIFICATE_PASSWORD` |

In-app auto-updates are not implemented yet; download new releases manually.

## Corrupt Configuration Recovery

If the configuration file cannot be parsed, HostDNS renames it to `config.json.corrupt-<timestamp>` in the same directory and starts with default settings.

## Community & Governance

- [Contributing Guide](CONTRIBUTING.md)
- [Security Policy](SECURITY.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Changelog](CHANGELOG.md)
- [Issue Tracker](https://github.com/qian-lou/hostdns-desktop/issues)

## License

Licensed under the [MIT License](LICENSE).
