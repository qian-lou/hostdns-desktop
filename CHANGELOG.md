# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-12-28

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
- Open-source governance suite: `LICENSE` (MIT), `CODE_OF_CONDUCT.md`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, Issue forms, PR template, `CODEOWNERS`, and `dependabot.yml`.
- Flagship bilingual documentation (`README.md`, `README.zh-CN.md`, `docs/architecture.md`) and zero-build bilingual GitHub Pages official website under `website/`.
- Automated GitHub Pages deployment workflow (`.github/workflows/pages.yml`) and automated GitHub Release publishing workflow (`.github/workflows/release.yml`).

### Changed
- Moved `dns_hosts_prd.md` to `docs/prd.md` to keep the repository root clean.
- Completed workspace metadata in `Cargo.toml` and `package.json` for open-source distribution.
- Configured `.github/workflows/release.yml` to publish formal releases automatically on `v*` tags (marking tags containing `-` as prereleases) and fixed `SHA256SUMS.txt` generation.
