## Summary / 变更概述

<!-- Briefly describe what this PR does and why. / 简要说明本次变更内容与动机。 -->

## Related Issue / 关联 Issue

Closes #

## Type of Change / 变更类型

- [ ] `feat` — New feature / 新功能
- [ ] `fix` — Bug fix / 缺陷修复
- [ ] `docs` — Documentation / 文档更新
- [ ] `style` — UI or styling / 样式与排版
- [ ] `refactor` — Refactoring / 重构
- [ ] `perf` — Performance / 性能优化
- [ ] `test` — Tests / 测试
- [ ] `chore` — CI, build, or dependencies / 工程化与依赖

## Verification / 测试验证

<!-- Paste or describe the commands you ran and their results. / 记录实际执行的验证命令与结果。 -->

- [ ] `cargo test --locked -p hostdns-common -p hostdns-core`
- [ ] `pnpm sidecar:dev && cargo test --locked -p hostdns-gui` (if `src-tauri` changed)
- [ ] `pnpm build` (if `src` changed)
- [ ] `node --check website/app.js` (if `website` changed)

## Security & Quality Checklist / 安全与质量检查表

- [ ] Code comments and docs stay accurate (bilingual + complexity notes where applicable).
- [ ] Privileged daemon (`hostdns-core`), IPC auth (`0600` + `SO_PEERCRED` / Windows SID ACL), and RFC 1918 ACL boundaries are preserved (or explicitly reviewed).
- [ ] No blind binding to `0.0.0.0:53` was introduced.
- [ ] No secrets, tokens, or private internal hostnames were committed.
- [ ] UI changes attach screenshots for both light and dark modes (if applicable).
