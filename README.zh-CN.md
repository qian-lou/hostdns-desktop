<p align="center">
  <img src="./public/logo.svg" alt="HostDNS 图标" width="76" height="76" />
</p>

<h1 align="center">HostDNS</h1>

<p align="center">
  <strong>桌面端本地 DNS 与 Hosts 管理工具 —— 一次切换，电脑与手机同步生效。</strong><br />
  基于 Rust、Tokio、<code>hickory-proto</code>、Tauri v2 与 React 19 构建。
</p>

<p align="center">
  <a href="./README.md">English</a>
  &nbsp;·&nbsp;
  <a href="./README.zh-CN.md"><strong>简体中文</strong></a>
</p>

<p align="center">
  <a href="https://qian-lou.github.io/hostdns-desktop/">
    <img src="https://img.shields.io/badge/Website-GitHub%20Pages-5f7a3c?style=flat-square&logo=githubpages&logoColor=white" alt="官方网站" />
  </a>
  <a href="https://github.com/qian-lou/hostdns-desktop/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/qian-lou/hostdns-desktop/ci.yml?branch=main&style=flat-square&label=CI" alt="CI 状态" />
  </a>
  <a href="https://github.com/qian-lou/hostdns-desktop/releases">
    <img src="https://img.shields.io/github/v/release/qian-lou/hostdns-desktop?style=flat-square&color=262523" alt="最新版本" />
  </a>
  <a href="./LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-35689a?style=flat-square" alt="MIT 许可证" />
  </a>
  <img src="https://img.shields.io/badge/Rust-stable-c4623f?style=flat-square&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Tauri-v2-24C8DB?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
  <img src="https://img.shields.io/badge/Platform-macOS%20%7C%20Windows%20%7C%20Linux-555?style=flat-square" alt="支持平台" />
</p>

---

HostDNS 是面向研发与测试团队的轻量级桌面端本地 DNS 与 Hosts 管理工具。电脑和手机把 DNS 指向本机后，切换环境即可让所有设备同时生效，支持泛域名、`CNAME`、按设备绑定环境和实时解析日志。

- **官方网站：** https://qian-lou.github.io/hostdns-desktop/
- **技术架构文档：** [docs/architecture.md](docs/architecture.md)
- **完整产品需求：** [docs/prd.md](docs/prd.md)

## 为什么选择 HostDNS？

| 能力 | HostDNS | 系统 Hosts / SwitchHosts | 抓包代理 / 本地 VPN |
| --- | :---: | :---: | :---: |
| 手机端（iOS / Android）零 App 接入 | **支持（Wi-Fi DNS）** | 不支持 | 需装代理 / 证书 / VPN |
| 泛域名（`*.dev.example.com`） | **支持** | 不支持 | 部分支持 |
| `CNAME` 与 `A`/`AAAA`/`HTTPS(65)` 拦截矩阵 | **支持** | 不支持 | 部分支持 |
| 按设备 IP 隔离测试环境 | **支持** | 不支持 | 配置繁琐 |
| 与公司 VPN / 代理软件共存 | **支持** | 支持 | 易产生通道冲突 |
| 实时解析日志、QPS 与命中率 | **支持** | 不支持 | 偏重 |

## 系统架构

HostDNS 采用 **“非特权桌面端 GUI + 极简特权后台 `hostdns-core`”** 双进程解耦架构，仅在选定网卡 IP 与回环地址上精准监听 `53` 端口。

```mermaid
flowchart LR
  Phone["手机 (iOS/Android)<br/>Wi-Fi DNS"] --> Core
  Mac["电脑本机<br/>/etc/resolver 或系统 DNS"] --> Core
  Core["hostdns-core (Rust / Tokio)<br/>ArcSwap · Radix Trie · RFC 1918 ACL"]
  GUI["Tauri v2 + React 19<br/>(非特权界面)"] <-->|"UDS 0600 + SO_PEERCRED<br/>Win Named Pipe SID ACL"| Core
  Core -->|"命中规则 · TTL=1s"| Reply["秒级本地响应"]
  Core -->|"未命中 · Split DNS"| Upstream["公司 DNS → 备用 DNS"]
```

完整架构与安全边界说明见 [docs/architecture.md](docs/architecture.md)。

## 仓库结构

| 目录 | 内容 |
| --- | --- |
| `crates/hostdns-common` | 核心与界面共用的配置模型、团队指令和 IPC 协议 |
| `crates/hostdns-core` | DNS 核心服务：无锁规则引擎、上游转发、诊断 HTTP 服务、系统 DNS 接管 |
| `src-tauri` | Tauri v2 桌面壳、系统托盘与本地 IPC 客户端 |
| `src` | React 19 + TypeScript 桌面端界面 |
| `docs` | 架构设计与产品需求文档 |
| `website` | 零构建双语 GitHub Pages 官方网站 |

## 开发

需要 Rust（stable）、Node.js 22、pnpm 10，以及 [Tauri 的系统依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
pnpm install
pnpm tauri:dev
```

只看界面时运行 `pnpm dev`，浏览器中会使用模拟数据。

界面使用 [shadcn/ui](https://ui.shadcn.com/)，组件位于 `src/components/ui`，配置见 `components.json`。这些组件按本项目的配色和尺寸改过，用 `pnpm dlx shadcn@latest add` 添加新组件时不要覆盖已有文件。

测试与打包：

```bash
cargo test --locked -p hostdns-common -p hostdns-core
pnpm sidecar:dev && cargo test --locked -p hostdns-gui
pnpm build
pnpm tauri:build
```

## 53 端口与系统服务

手机只能使用 53 端口的 DNS，监听该端口需要管理员权限。

- **安装系统服务（推荐）**：在「设置 > 通用」中点击「安装」，输入一次电脑密码即可。服务使用 53 端口、开机启动，退出界面后继续运行，已有规则会自动迁移。
- **不安装服务**：把 DNS 端口改为高位端口（如 15353），仅供这台电脑使用。核心由界面拉起，退出界面时一并停止。

说明：

- 服务运行的是一份受保护的副本，仅管理员可以修改：`/Library/PrivilegedHelperTools/com.hostdns.core`（macOS）、`/usr/local/lib/hostdns/hostdns-core`（Linux）或 `%ProgramFiles%\HostDNS\hostdns-core.exe`（Windows）。
- 应用升级后，如果服务版本不一致，界面会提示更新服务。
- 服务只接受安装它的桌面用户连接。
- 服务的规则位于 `/Library/Application Support/HostDNS`（macOS）、`/var/lib/hostdns`（Linux）或 `%ProgramData%\HostDNS`（Windows）。迁移时保留较新的一份，另一份备份在同一目录。
- 在应用内卸载会把服务中的规则带回应用，端口恢复为安装前的设置。

也可以用命令行安装，`--import-config` 用于迁移已有规则，可以省略：

```bash
cargo build --release -p hostdns-core
sudo scripts/install-service.sh --import-config "$HOME/Library/Application Support/hostdns/config.json"
```

Windows 请在管理员 PowerShell 中运行 `scripts/install-service.ps1`。用其他管理员账户提权时，用 `--allow-user` 指定桌面用户的 UID（Windows 为 SID）。卸载使用对应的 `uninstall-service` 脚本，它不会把规则带回应用。

## 连接手机

点击「连接手机」，用手机扫码打开检查页，再把 Wi-Fi 的 DNS 改为页面上的地址。界面会实时显示手机进行到哪一步，手机上的检查页也会自动变为“连接成功”。

规则里的 `127.0.0.1` 和 `::1` 指这台电脑：其他设备查询时，会得到这台电脑的局域网地址。

## 本机解析

在「设置 > 本机解析」中选择让这台电脑的哪些域名经过 HostDNS：

- **指定域名（仅 macOS）**：在 `/etc/resolver` 写入指定域名。文件只在 DNS 服务运行期间存在，不会覆盖其他软件创建的文件。
- **全部域名（实验）**：把系统 DNS 指向 127.0.0.1，停止服务、退出或界面失去响应时自动恢复。若未恢复，点击「重置系统 DNS」。

## 远程订阅与团队配置

仅支持 HTTPS。新内容需要在变更对话框中确认后才会生效，确认前继续使用上次确认的内容。私有地址可以填写访问令牌，它以 `Authorization: Bearer` 发送。

订阅可以是普通的 hosts 文件，也可以用 `#!` 指令下发整套环境：

```text
# 所有环境共用的规则
10.0.0.9 sso.example.com

#! internal example.com
#! forward example.com 10.0.0.2 10.0.0.3

#! environment 开发
10.0.1.1 api.example.com

#! environment 测试
10.0.2.1 api.example.com

#! general
10.0.0.8 metrics.example.com
```

| 指令 | 作用 |
| --- | --- |
| `#! environment 名称` | 之后的规则属于这个环境，最多 64 个 |
| `#! general` | 之后的规则重新由所有环境共用 |
| `#! internal 域名…` | 这些域名不会发往备用（公共）DNS |
| `#! forward 域名 DNS地址…` | 这个域名及其子域名使用指定的 DNS |

最简单的做法是先在一台电脑上配好，再从「导入导出」中下载团队配置文件。

同一域名命中多条规则时，依次采用：自己的环境、自己的通用规则、团队下发的环境、订阅中的共享规则。精确域名始终优先于泛域名，编辑器会标出因此未被泛域名覆盖的域名。

## 上游 DNS 与内网域名

没有命中规则的域名发往公司 DNS，全部失败时才使用备用（公共）DNS。单段主机名、`internal`、`local`、`lan`、`corp` 等内网后缀、私有地址的反向查询，以及「设置 > 上游 DNS」中的内网域名，都不会发往备用 DNS。

## 发布

1. 把 `Cargo.toml`、`package.json` 和 `src-tauri/tauri.conf.json` 中的版本号改为同一个新版本。
2. 推送对应的标签，例如 `v1.0.0`。
3. [release.yml](.github/workflows/release.yml) 会构建 macOS（Apple 芯片与 Intel）和 Windows 安装包，生成 `SHA256SUMS.txt`，并自动发布正式 GitHub Release（含 `-` 的标签如 `v1.1.0-rc.1` 会自动标记为预发布版本）。

在仓库的 Actions secrets 中配置以下内容后，安装包会自动签名；未配置时安装包没有正式签名，系统会拦截首次打开：

| 平台 | 密钥 |
| --- | --- |
| macOS 签名 | `APPLE_CERTIFICATE`（.p12 的 Base64）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY` |
| macOS 公证 | `APPLE_ID`、`APPLE_PASSWORD`（App 专用密码）、`APPLE_TEAM_ID` |
| Windows 签名 | `WINDOWS_CERTIFICATE`（.pfx 的 Base64）、`WINDOWS_CERTIFICATE_PASSWORD` |

应用内自动更新尚未实现，新版本需要手动下载安装。

## 配置损坏

配置文件无法解析时会改名为 `config.json.corrupt-<时间戳>` 并保留在原目录，应用以默认配置启动。

## 社区与治理

- [贡献指南 (CONTRIBUTING.md)](CONTRIBUTING.md)
- [安全策略 (SECURITY.md)](SECURITY.md)
- [行为准则 (CODE_OF_CONDUCT.md)](CODE_OF_CONDUCT.md)
- [变更日志 (CHANGELOG.md)](CHANGELOG.md)
- [问题反馈](https://github.com/qian-lou/hostdns-desktop/issues)

## 开源许可

本项目基于 [MIT License](LICENSE) 开源。
