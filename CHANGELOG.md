# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Open-source governance suite: `LICENSE` (MIT), `CODE_OF_CONDUCT.md`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`.
- GitHub community templates: Issue forms (`bug_report.yml`, `feature_request.yml`, `config.yml`), `PULL_REQUEST_TEMPLATE.md`, `CODEOWNERS`, and `dependabot.yml`.
- Flagship bilingual documentation: English `README.md`, Simplified Chinese `README.zh-CN.md`, and technical `docs/architecture.md`.
- Zero-build, bilingual, light/dark adaptive GitHub Pages official website under `website/` with an interactive desktop simulator.
- GitHub Pages deployment workflow (`.github/workflows/pages.yml`) and website verification job in CI.

### Changed
- Moved `dns_hosts_prd.md` to `docs/prd.md` to keep the repository root clean.
- Completed workspace metadata in `Cargo.toml` and `package.json` for open-source distribution.

## [0.1.0] - 2026-12-23

### Added
- Dual-process architecture separating the unprivileged Tauri v2 + React 19 GUI from the privileged Rust DNS daemon (`hostdns-core`).
- Lock-free rule engine powered by `ArcSwap<RuleSnapshot>` with exact `HashMap` lookup and reverse-label wildcard matching.
- Wildcard domains (`*.example.com`), exact `CNAME` rules, IPv4/IPv6 dual-stack records, configurable low TTL, and `AAAA`/`HTTPS(65)`/`SVCB(64)` response matrix.
- Privileged port `53` system service installation/uninstallation scripts and in-app administration for macOS, Linux, and Windows.
- Per-device environment binding and live phone connection guide with QR code and embedded HTTP diagnostics server (`check.hostdns.internal`).
- Real-time DNS query observability pipeline using bounded MPSC, `10,000`-entry ring buffer, micro-batching, and virtualized log table.
- Split DNS conditional forwarding, internal domain guards, primary/fallback upstream DNS, and anti-loop blacklisting.
- HTTPS-only remote team subscriptions with `#!` directives (`environment`, `general`, `internal`, `forward`) and explicit diff confirmation.
- Local macOS `/etc/resolver` domain takeover and experimental full-system DNS takeover with automatic rollback.
- SwitchHosts-compatible import/export, system hosts import, and corrupt config backup recovery.
- Brand logo, native dock icons, warm-paper light/dark theme, and collapsible sidebar with keyboard shortcuts.
