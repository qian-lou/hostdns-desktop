# Contributing to HostDNS / 贡献指南

Thank you for your interest in contributing to HostDNS! This guide covers local setup, architecture boundaries, coding standards, and the pull request workflow.

感谢你关注并参与 HostDNS 开源项目！本文档介绍本地开发环境、仓库结构、编码规范与 PR 提交流程。

---

## Prerequisites / 环境要求

- **Rust** (`stable` toolchain, edition 2021)
- **Node.js** `22.x`
- **pnpm** `10.x`
- [Tauri v2 system prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform

---

## Repository Layout / 仓库结构

| Path | Description |
| --- | --- |
| `crates/hostdns-common` | Shared configuration models, rule/team directives, and IPC protocol |
| `crates/hostdns-core` | DNS core daemon: rule engine, upstream forwarding, diagnostics HTTP server, system DNS takeover |
| `src-tauri` | Unprivileged Tauri v2 desktop shell, system tray, and local IPC client |
| `src` | React 19 + TypeScript + Tailwind CSS v4 desktop UI |
| `scripts` | Sidecar build script and privileged service install/uninstall scripts |
| `docs` | Technical architecture and product design documents |
| `website` | Zero-build bilingual GitHub Pages official website |

---

## Development Workflow / 开发流程

```bash
# Install frontend dependencies / 安装前端依赖
pnpm install

# Run the desktop app (builds debug sidecar + starts Vite + launches Tauri)
# 启动完整桌面应用
pnpm tauri:dev

# UI-only preview in browser using mock data / 仅使用模拟数据在浏览器预览界面
pnpm dev
```

> **Note on `src/components/ui`:** The shadcn/ui components under `src/components/ui` are customized for HostDNS's warm-paper palette and compact sizing. When adding new components via `pnpm dlx shadcn@latest add`, do **not** overwrite existing files.

---

## Testing & Verification / 测试与验证

Run the relevant checks before opening a pull request:

```bash
# Core Rust crates (locked against Cargo.lock)
cargo test --locked -p hostdns-common -p hostdns-core

# Desktop shell (requires debug sidecar binary)
pnpm sidecar:dev && cargo test --locked -p hostdns-gui

# TypeScript type check & frontend production build
pnpm build

# Official website script syntax check (if website/ changed)
node --check website/app.js
```

Optional load test (ignored by default):

```bash
pnpm loadtest
```

---

## Coding Standards / 编码规范

1. **Performance & Safety / 性能与安全**
   - Keep DNS lookup hot paths lock-free (`ArcSwap<RuleSnapshot>`) and avoid unbounded allocations or blocking I/O on packet paths.
   - **Never bind blindly to `0.0.0.0:53`**; always bind explicitly to selected LAN interface IP(s) and loopback.
   - Never weaken IPC permission checks (`0600` + `SO_PEERCRED` / Windows user SID ACL), RFC 1918 source ACLs, or HTTPS-only subscription enforcement without an explicit security review.
2. **Bilingual Comments & Complexity Notes / 双语注释与复杂度说明**
   - Follow the repository convention of concise bilingual (English / Chinese) comments for non-trivial public APIs and invariants.
   - Document algorithmic complexity (`Time: O(?) Space: O(?)`) on hot-path data structures and non-trivial algorithms.
3. **Commit Messages / 提交规范**
   - Use [Conventional Commits](https://www.conventionalcommits.org/):
     - `feat:` new feature / 新功能
     - `fix:` bug fix / 缺陷修复
     - `docs:` documentation / 文档更新
     - `style:` visual or formatting changes / 样式与排版
     - `refactor:` code refactoring / 重构
     - `perf:` performance improvement / 性能优化
     - `test:` tests / 测试
     - `chore:` tooling, CI, or dependencies / 工程化与依赖
4. **Pull Request Guidelines / PR 准则**
   - Keep PRs focused and small.
   - Explain the *why* and attach screenshots or screen recordings for UI changes.
   - Fill out the PR template checklist completely, especially for privileged daemon or IPC changes.
   - Ensure all CI jobs (`frontend`, `core`, `desktop`, `website`) pass before requesting review.

---

## Security Issues / 安全问题

If you discover a security vulnerability, please follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

如发现安全漏洞，请按照 [SECURITY.md](SECURITY.md) 私密上报，勿在公开 Issue 中披露。

---

## License

By contributing to HostDNS, you agree that your contributions will be licensed under the [MIT License](LICENSE).
