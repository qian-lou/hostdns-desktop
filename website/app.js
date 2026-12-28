/**
 * HostDNS Official Website Interactive Controller.
 * HostDNS 官方网站交互控制器（双态主题、响应式导航、双语切换、桌面模拟器、一键复制）。
 */

const COLOR_SCHEME_KEY = "color-scheme";
const LANG_KEY = "hostdns-site-lang";

/** @type {Record<string, Record<string, string>>} */
const I18N = {
  "zh-CN": {
    "page.title": "HostDNS — 桌面端本地 DNS 与 Hosts 管理工具",
    "page.desc":
      "HostDNS 是一款轻量级桌面端本地 DNS 与 Hosts 管理工具，基于 Rust、Tokio、Tauri v2 与 React 19 构建。一次切换环境，电脑与手机同步生效。",
    skip: "跳转到主要内容",
    "nav.menu": "菜单",
    "nav.preview": "实景体验",
    "nav.features": "核心能力",
    "nav.architecture": "架构安全",
    "nav.team": "团队订阅",
    "nav.quickstart": "快速上手",
    "nav.faq": "FAQ",
    "nav.langToggle": "EN",
    "nav.langAria": "Switch language to English",
    "nav.toDark": "切换为深色主题",
    "nav.toLight": "切换为浅色主题",
    "hero.badge": "开源 · Rust + Tauri v2 + React 19 · MIT 协议",
    "hero.title": "一次切换，<br class=\"title-break\" />电脑与手机同步生效",
    "hero.subtitle":
      "轻量级桌面端本地 DNS 与 Hosts 管理工具。无需 VPN 隧道或抓包证书，把设备 Wi-Fi DNS 指向本机，即可秒级切换泛域名、CNAME 与按设备隔离的测试环境。",
    "hero.download": "下载安装包",
    "hero.github": "查看 GitHub 源码",
    "common.copy": "复制",
    "common.copied": "已复制",
    "metrics.bundleLabel": "桌面端外壳",
    "metrics.bundleSub": "Tauri v2",
    "metrics.lookupLabel": "无锁匹配复杂度",
    "metrics.lookupSub": "ArcSwap + Trie",
    "metrics.ttlLabel": "默认规则 TTL",
    "metrics.ttlSub": "0–60s 可调",
    "metrics.logLabel": "日志环形缓冲",
    "metrics.logSub": "50ms 微批流",
    "preview.title": "交互式桌面端实景预览",
    "preview.subtitle":
      "点击左侧互斥环境或叠加通用规则，实时查看语法高亮、行内冲突提示、手机连接状态与解析日志。",
    "sim.running": "53 端口运行中",
    "sim.devices": "台设备",
    "sim.envSection": "环境切换（互斥）",
    "sim.envDev": "开发环境",
    "sim.envStaging": "测试环境",
    "sim.envPre": "预发环境",
    "sim.generalSection": "通用规则（叠加）",
    "sim.generalShared": "基础网关",
    "sim.generalDebug": "本机联调",
    "sim.filterAll": "全部",
    "sim.filterRule": "规则",
    "sim.filterUpstream": "转发",
    "sim.filterBlocked": "拦截",
    "sim.pause": "暂停",
    "sim.resume": "继续",
    "sim.colTime": "时间",
    "sim.colDevice": "来源设备",
    "sim.colDomain": "请求域名",
    "sim.colType": "状态",
    "sim.colResult": "结果 / 目标",
    "sim.colCost": "耗时",
    "compare.title": "为什么团队选择 HostDNS？",
    "compare.subtitle": "告别手机端繁琐抓包代理与改 Hosts 不生效的排查黑洞。",
    "compare.colFeature": "能力维度",
    "compare.colHosts": "系统 Hosts / SwitchHosts",
    "compare.colProxy": "抓包代理 / 本地 VPN",
    "compare.r1": "手机端零 App 接入 (iOS / Android)",
    "compare.r1a": "支持 · 仅改 Wi-Fi DNS",
    "compare.r1b": "不支持",
    "compare.r1c": "需安装证书 / VPN App",
    "compare.r2": "泛域名匹配 (*.dev.example.com)",
    "compare.r2a": "支持 · 逆序 Trie 最长后缀",
    "compare.r2b": "不支持",
    "compare.r2c": "部分支持",
    "compare.r3": "CNAME 与 HTTPS(65)/SVCB(64) 矩阵",
    "compare.r3a": "完整支持 · 防止 QUIC 绕过",
    "compare.r3b": "不支持",
    "compare.r3c": "部分支持",
    "compare.r4": "按设备 IP 隔离测试环境",
    "compare.r4a": "支持 · 多手机并行测试",
    "compare.r4b": "不支持",
    "compare.r4c": "配置复杂",
    "compare.r5": "与公司 VPN / 代理软件共存",
    "compare.r5a": "良好 · 仅绑定选定网卡",
    "compare.r5b": "支持",
    "compare.r5c": "易发生通道抢占",
    "compare.r6": "实时解析日志 / QPS / 命中率",
    "compare.r6a": "内置 · 虚拟列表零卡顿",
    "compare.r6b": "不支持",
    "compare.r6c": "体积与开销较大",
    "features.title": "为现代研发与测试团队打造",
    "features.subtitle": "从底层 DNS 协议细节到团队协作分发，每一处设计都围绕真实内网与多端联调场景。",
    "features.f1k": "规则引擎",
    "features.f1t": "泛域名、CNAME 与精确优先",
    "features.f1d":
      "兼容标准 hosts 语法，支持 IPv4/IPv6 双栈、泛域名 (*.example.com) 与精确域名 CNAME。精确匹配始终优先于泛域名，编辑器实时标出被覆盖规则与语法错误行，保存时按行容错热重载。",
    "features.f2k": "手机直连",
    "features.f2t": "扫码诊断 check.hostdns.internal",
    "features.f2d":
      "内置轻量 HTTP 诊断服务，避开 .local mDNS 组播劫持。桌面端实时显示手机进行到哪一步，并自动识别 iCloud 专用代理、Android 私人 DNS 或浏览器 DoH 绕过。",
    "features.f3k": "多机并行",
    "features.f3t": "按设备 IP 绑定不同环境",
    "features.f3d":
      "A 手机测开发环境，B 手机同时测预发环境，互不干扰。规则中的 127.0.0.1 与 ::1 会在其他设备查询时自动映射为这台电脑的局域网地址。",
    "features.f4k": "企业内网",
    "features.f4t": "Split DNS 与防内网泄露",
    "features.f4d":
      "自动快照原始 DHCP DNS，未命中规则优先发往公司 DNS。单段主机名、internal / local / lan / corp 及私有反向 PTR 永远不会发往公共备用 DNS。",
    "features.f5k": "权限与稳定性",
    "features.f5t": "受保护的 53 端口服务与异常自动回滚",
    "features.f5d":
      "只需输入一次密码即可安装受保护的后台服务（macOS / Linux / Windows），退出界面后依然稳定服务手机请求；全局系统 DNS 接管会在停止、退出或心跳中断时自动恢复原始配置。",
    "arch.title": "双进程权限隔离与纵深防御",
    "arch.subtitle": "桌面端界面始终以普通用户权限运行，仅将最小化的 Rust 核心服务置于受保护路径监听 53 端口。",
    "arch.g1t": "来源 IP ACL 护栏",
    "arch.g1d": "默认仅放行回环与 RFC 1918 私有网段，杜绝开放解析器（Open Resolver）滥用。",
    "arch.g2t": "令牌桶限流与熔断",
    "arch.g2d": "单来源 IP 默认 200 QPS 限流，上游请求 2s 超时与并发 Semaphore 保护，防止弱网 OOM。",
    "arch.g3t": "精准绑口与防环路",
    "arch.g3d": "禁止盲绑 0.0.0.0:53；强制将 127.0.0.0/8、::1 及本机全部网卡 IP 加入上游黑名单。",
    "arch.g4t": "非阻塞观测链路",
    "arch.g4d": "热路径仅做 try_send 写入有界 4,096 MPSC，托盘隐藏时暂停推送，永不拖慢 DNS 解析。",
    "team.title": "团队 #! 订阅与安全 Diff 确认",
    "team.subtitle":
      "仅支持 HTTPS。通过一份标准文本下发整套环境、内网域名守卫与条件转发规则，变更前必须人工确认。",
    "team.colDir": "指令",
    "team.colDesc": "作用说明",
    "team.d1": "声明后续规则所属环境，最多支持 64 个环境。",
    "team.d2": "恢复为所有环境共享的通用规则区。",
    "team.d3": "禁止这些域名降级发往公共备用 DNS。",
    "team.d4": "指定该域名及其子域名使用的上游 DNS。",
    "team.precedence":
      "优先级：个人环境 → 个人通用规则 → 团队下发环境 → 订阅共享规则；精确域名始终高于泛域名。",
    "qs.title": "三步快速上手",
    "qs.subtitle": "从安装到手机联调生效，通常不超过两分钟。",
    "qs.s1t": "安装并启用 53 端口服务",
    "qs.s1d":
      "下载安装包（macOS / Windows）或在「设置 → 通用」中点击安装系统服务，输入一次密码即可开机自启并监听 53 端口。",
    "qs.s2t": "编写规则与泛域名",
    "qs.s2d":
      "支持导入系统 hosts 或 SwitchHosts 文件。新建开发/测试环境，使用 *.dev.example.com 或 CNAME 一键覆盖整组服务。",
    "qs.s3t": "手机扫码验证接入",
    "qs.s3d":
      "点击「连接手机」扫码访问检查页，将手机 Wi-Fi DNS 改为页面提示的局域网 IP，两侧状态实时变为「连接成功」。",
    "qs.buildTitle": "从源码本地构建（Rust stable · Node.js 22 · pnpm 10）",
    "faq.title": "常见问题",
    "faq.subtitle": "涵盖 53 端口权限、移动端排查、企业内网与开源许可。",
    "faq.q1": "为什么手机必须使用 53 端口？不安装系统服务可以吗？",
    "faq.a1":
      "iOS 与 Android 的系统 Wi-Fi DNS 设置仅支持标准 53 端口，监听该端口需要管理员权限。如果仅在本机使用，可以不安装系统服务，在设置中改用高位端口（如 15353），核心将随界面启停。",
    "faq.q2": "切换环境后，手机 App 还在请求旧 IP 怎么办？",
    "faq.a2":
      "HostDNS 默认返回 TTL = 1 秒以消除 DNS 缓存黑洞，但部分 App 会复用 HTTP/2 或 HTTP/3 (QUIC) 长连接。断开 Wi-Fi 重连，或强制关闭并重新打开 App 即可立即生效。",
    "faq.q3": "iPhone / Android 改完 Wi-Fi DNS 后没有效果？",
    "faq.a3":
      "Android 请关闭「设置 → 网络和互联网 → 私人 DNS」；iPhone 请关闭 Wi-Fi 代理与 iCloud「专用代理」；Chrome/Edge/Firefox 请关闭「安全 DNS (DoH)」。扫码诊断页也会自动提示绕过原因。",
    "faq.q4": "开启「全部域名接管」后应用意外退出会导致断网吗？",
    "faq.a4":
      "不会。接管前会自动持久化原始 DHCP/静态 DNS 快照，停止服务、正常退出或心跳超时都会触发自动恢复，同时在设置页提供一键「重置系统 DNS」兜底。",
    "faq.q5": "公司内网域名会被发送到公共 DNS 吗？",
    "faq.a5":
      "不会。单段主机名、internal / local / lan / corp 等常见内网后缀、私有地址反向 PTR 查询以及你通过 #! internal 或设置页指定的内网域名，均禁止降级到公共备用 DNS。",
    "faq.q6": "项目如何开源授权？下载的安装包未签名怎么办？",
    "faq.a6":
      "HostDNS 基于 MIT 协议开源，可自由用于个人与企业内部环境。若某个 GitHub Release 尚未配置苹果或 Windows 代码签名密钥，请核对 SHA256SUMS.txt 后再放行，或从源码自行构建。",
    "footer.tagline": "桌面端本地 DNS 与 Hosts 管理工具 · MIT 开源协议",
    "footer.docs": "文档",
    "footer.arch": "技术架构",
    "footer.changelog": "变更日志",
    "footer.community": "社区与安全",
    "footer.contrib": "贡献指南",
    "footer.security": "安全策略",
  },
  en: {
    "page.title": "HostDNS — Desktop Local DNS & Hosts Manager",
    "page.desc":
      "Lightweight desktop local DNS & Hosts manager built with Rust, Tokio, Tauri v2, and React 19. Switch once and every device follows.",
    skip: "Skip to main content",
    "nav.menu": "Menu",
    "nav.preview": "Preview",
    "nav.features": "Features",
    "nav.architecture": "Architecture",
    "nav.team": "Team Config",
    "nav.quickstart": "Quick Start",
    "nav.faq": "FAQ",
    "nav.langToggle": "中文",
    "nav.langAria": "切换界面语言为简体中文",
    "nav.toDark": "Switch to dark theme",
    "nav.toLight": "Switch to light theme",
    "hero.badge": "Open Source · Rust + Tauri v2 + React 19 · MIT License",
    "hero.title": "Switch once.<br class=\"title-break\" />Every device follows.",
    "hero.subtitle":
      "A lightweight desktop local DNS & Hosts manager. No VPN tunnels or proxy certificates—point your Wi-Fi DNS to your machine and switch wildcards, CNAME rules, and per-device environments instantly.",
    "hero.download": "Download Releases",
    "hero.github": "View on GitHub",
    "common.copy": "Copy",
    "common.copied": "Copied",
    "metrics.bundleLabel": "Desktop Shell",
    "metrics.bundleSub": "Tauri v2",
    "metrics.lookupLabel": "Lock-Free Lookup",
    "metrics.lookupSub": "ArcSwap + Trie",
    "metrics.ttlLabel": "Default Rule TTL",
    "metrics.ttlSub": "0–60s adjustable",
    "metrics.logLabel": "Log Ring Buffer",
    "metrics.logSub": "50ms micro-batch",
    "preview.title": "Interactive Desktop Preview",
    "preview.subtitle":
      "Switch exclusive environments or stack general rules to inspect syntax highlighting, inline conflict hints, phone diagnostics, and live DNS logs.",
    "sim.running": "Port 53 Active",
    "sim.devices": "devices",
    "sim.envSection": "Environments (Exclusive)",
    "sim.envDev": "Development",
    "sim.envStaging": "Staging",
    "sim.envPre": "Pre-release",
    "sim.generalSection": "General Rules (Stacked)",
    "sim.generalShared": "Shared Gateway",
    "sim.generalDebug": "Local Debug",
    "sim.filterAll": "All",
    "sim.filterRule": "Rule",
    "sim.filterUpstream": "Upstream",
    "sim.filterBlocked": "Blocked",
    "sim.pause": "Pause",
    "sim.resume": "Resume",
    "sim.colTime": "Time",
    "sim.colDevice": "Client IP",
    "sim.colDomain": "Domain",
    "sim.colType": "Action",
    "sim.colResult": "Result / Target",
    "sim.colCost": "Latency",
    "compare.title": "Why teams choose HostDNS",
    "compare.subtitle": "Ditch fragile mobile proxy setups and stale DNS cache debugging.",
    "compare.colFeature": "Capability",
    "compare.colHosts": "System Hosts / SwitchHosts",
    "compare.colProxy": "Packet Proxy / Local VPN",
    "compare.r1": "Mobile zero-app setup (iOS / Android)",
    "compare.r1a": "Yes · Wi-Fi DNS only",
    "compare.r1b": "No",
    "compare.r1c": "Needs cert / VPN app",
    "compare.r2": "Wildcard matching (*.dev.example.com)",
    "compare.r2a": "Yes · Reverse Trie suffix",
    "compare.r2b": "No",
    "compare.r2c": "Partial",
    "compare.r3": "CNAME & HTTPS(65)/SVCB(64) matrix",
    "compare.r3a": "Full · Prevents QUIC bypass",
    "compare.r3b": "No",
    "compare.r3c": "Partial",
    "compare.r4": "Per-device environment binding",
    "compare.r4a": "Yes · Parallel testing",
    "compare.r4b": "No",
    "compare.r4c": "Complex",
    "compare.r5": "Coexists with corporate VPN / proxy",
    "compare.r5a": "Clean · Interface-scoped",
    "compare.r5b": "Yes",
    "compare.r5c": "Frequent tunnel conflicts",
    "compare.r6": "Real-time query logs / QPS / hit rate",
    "compare.r6a": "Built-in · Virtualized list",
    "compare.r6b": "No",
    "compare.r6c": "Heavy overhead",
    "features.title": "Engineered for modern dev & QA workflows",
    "features.subtitle": "From modern DNS record semantics to team distribution, built for real LAN and enterprise environments.",
    "features.f1k": "RULE ENGINE",
    "features.f1t": "Wildcards, CNAME & exact priority",
    "features.f1d":
      "Standard hosts syntax plus IPv4/IPv6 dual-stack, wildcard rules (*.example.com), and exact CNAME records. Exact matches always override wildcards, with inline shadowing warnings and fault-tolerant per-line reload.",
    "features.f2k": "MOBILE CHECK",
    "features.f2t": "QR diagnostics at check.hostdns.internal",
    "features.f2d":
      "An embedded HTTP check server avoids .local mDNS hijacking. The desktop UI tracks phone onboarding live and detects iCloud Private Relay, Android Private DNS, or browser DoH bypass.",
    "features.f3k": "MULTI-DEVICE",
    "features.f3t": "Bind devices to separate environments",
    "features.f3d":
      "Test Development on phone A and Pre-release on phone B at the same time. Loopback targets (127.0.0.1 / ::1) automatically resolve to your computer's LAN IP for external devices.",
    "features.f4k": "ENTERPRISE LAN",
    "features.f4t": "Split DNS & internal domain guard",
    "features.f4d":
      "Snapshots original DHCP DNS automatically and queries corporate DNS first. Single-label hostnames, internal / local / lan / corp suffixes, and private PTR lookups never leak to public fallback DNS.",
    "features.f5k": "PRIVILEGE & SAFETY",
    "features.f5t": "Protected port 53 service & safe rollback",
    "features.f5d":
      "Install a protected background daemon once (macOS / Linux / Windows) so port 53 stays alive after closing the UI. Full-system DNS takeover rolls back cleanly on stop, exit, or heartbeat loss.",
    "arch.title": "Dual-process isolation & defense in depth",
    "arch.subtitle": "The desktop GUI stays unprivileged; only the minimal Rust core runs from a protected path to serve port 53.",
    "arch.g1t": "Source IP ACL",
    "arch.g1d": "Allows only loopback and RFC 1918 private ranges by default, preventing open-resolver abuse.",
    "arch.g2t": "Rate Limit & Timeout",
    "arch.g2d": "200 QPS per-client token bucket, 2s upstream timeout, and bounded Semaphore protect against weak networks.",
    "arch.g3t": "Scoped Bind & Loop Guard",
    "arch.g3d": "Never binds 0.0.0.0:53 blindly; excludes 127.0.0.0/8, ::1, and all local interface IPs from upstreams.",
    "arch.g4t": "Non-Blocking Telemetry",
    "arch.g4d": "Hot path uses try_send into a bounded 4,096 MPSC channel and pauses pushing when hidden in the tray.",
    "team.title": "Team #! subscriptions with diff review",
    "team.subtitle":
      "HTTPS-only remote configs distribute full environments, internal domain guards, and conditional forwarding—with explicit confirmation before apply.",
    "team.colDir": "Directive",
    "team.colDesc": "Purpose",
    "team.d1": "Assign following rules to an environment (up to 64 environments).",
    "team.d2": "Return to shared rules applied across every environment.",
    "team.d3": "Block listed domains from falling back to public DNS.",
    "team.d4": "Forward a domain and its subdomains to dedicated DNS servers.",
    "team.precedence":
      "Precedence: personal environment → personal general rules → team environment → shared subscription rules. Exact domains always beat wildcards.",
    "qs.title": "Up and running in three steps",
    "qs.subtitle": "Go from install to verified mobile DNS switching in under two minutes.",
    "qs.s1t": "Install & enable port 53",
    "qs.s1d":
      "Download an installer (macOS / Windows) or install the system service from Settings → General with one password prompt.",
    "qs.s2t": "Write hosts & wildcards",
    "qs.s2d":
      "Import your system hosts or SwitchHosts files, then group overrides with *.dev.example.com and CNAME rules.",
    "qs.s3t": "Scan QR from your phone",
    "qs.s3d":
      "Click Connect Phone, scan the QR check page, set Wi-Fi DNS to the displayed LAN IP, and watch both sides turn Connected.",
    "qs.buildTitle": "Build from source (Rust stable · Node.js 22 · pnpm 10)",
    "faq.title": "Frequently Asked Questions",
    "faq.subtitle": "Port 53 permissions, mobile troubleshooting, corporate DNS, and licensing.",
    "faq.q1": "Why does mobile require port 53? Can I skip the system service?",
    "faq.a1":
      "iOS and Android Wi-Fi DNS settings only support port 53, which requires elevated privileges. For local-only testing you can skip the system service and bind a high port such as 15353.",
    "faq.q2": "Why does a mobile app still hit the old IP after switching?",
    "faq.a2":
      "HostDNS responds with TTL = 1s by default, but apps often reuse HTTP/2 or HTTP/3 (QUIC) connections. Toggle Wi-Fi off/on or force-close and relaunch the app.",
    "faq.q3": "My iPhone or Android ignores the new Wi-Fi DNS setting.",
    "faq.a3":
      "On Android disable Private DNS; on iPhone disable Wi-Fi proxies and iCloud Private Relay; in browsers disable Secure DNS (DoH). The QR check page automatically flags bypasses.",
    "faq.q4": "Will full-system DNS takeover leave me offline if the app crashes?",
    "faq.a4":
      "No. Original DHCP/static DNS settings are snapshotted before modification and automatically restored on stop, exit, or heartbeat loss, alongside a one-click Reset System DNS button.",
    "faq.q5": "Can corporate internal domains leak to public DNS?",
    "faq.a5":
      "No. Single-label hostnames, suffixes like internal/local/lan/corp, private reverse PTR lookups, and domains marked with #! internal never fall back to public DNS.",
    "faq.q6": "What license is used, and what about unsigned builds?",
    "faq.a6":
      "HostDNS is MIT licensed for personal and enterprise use. If a release was built without signing certificates, verify SHA256SUMS.txt before bypassing OS warnings—or build directly from source.",
    "footer.tagline": "Desktop local DNS & Hosts manager · MIT License",
    "footer.docs": "Documentation",
    "footer.arch": "Architecture",
    "footer.changelog": "Changelog",
    "footer.community": "Community & Security",
    "footer.contrib": "Contributing",
    "footer.security": "Security Policy",
  },
};

const SIM_ENVS = {
  dev: {
    name: { "zh-CN": "开发环境", en: "Development" },
    phone: {
      "zh-CN": "已连接 · iPhone 16 → 开发环境",
      en: "Connected · iPhone 16 → Development",
    },
    ip: "10.0.1.10",
    wildcardIp: "10.0.1.11",
    cnameTarget: "gw-dev.internal",
    hitRate: "81%",
    qps: 14,
  },
  staging: {
    name: { "zh-CN": "测试环境", en: "Staging" },
    phone: {
      "zh-CN": "已连接 · Pixel 9 → 测试环境",
      en: "Connected · Pixel 9 → Staging",
    },
    ip: "10.0.2.10",
    wildcardIp: "10.0.2.11",
    cnameTarget: "gw-stage.internal",
    hitRate: "76%",
    qps: 11,
  },
  pre: {
    name: { "zh-CN": "预发环境", en: "Pre-release" },
    phone: {
      "zh-CN": "已连接 · iPhone 16 → 预发环境",
      en: "Connected · iPhone 16 → Pre-release",
    },
    ip: "10.0.3.20",
    wildcardIp: "10.0.3.21",
    cnameTarget: "gw-pre.internal",
    hitRate: "84%",
    qps: 9,
  },
};

const state = {
  lang: detectInitialLang(),
  env: "dev",
  sharedOn: true,
  localOn: false,
  logFilter: "all",
  paused: false,
  logs: [],
  toastTimer: null,
};

/**
 * Determine initial language from localStorage or browser preference.
 * 根据本地存储或浏览器语言偏好确定初始界面语言。
 *
 * Time: O(1) Space: O(1)
 *
 * Returns:
 *   "zh-CN" or "en".
 */
function detectInitialLang() {
  try {
    const saved = localStorage.getItem(LANG_KEY);
    if (saved === "zh-CN" || saved === "en") return saved;
  } catch {}
  return navigator.language.toLowerCase().startsWith("zh") ? "zh-CN" : "en";
}

/**
 * Resolve the currently rendered color scheme (stored override or OS preference).
 * 解析当前实际生效的主题模式（手动覆盖优先，否则遵循系统）。
 *
 * Time: O(1) Space: O(1)
 *
 * Returns:
 *   "dark" or "light".
 */
function getRenderedScheme() {
  const meta = document.querySelector('meta[name="color-scheme"]');
  if (meta && (meta.content === "dark" || meta.content === "light")) {
    return meta.content;
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

/**
 * Initialize two-state color scheme toggle following modern-web-guidance rules.
 * 初始化两态主题切换器：当目标主题与当前系统偏好一致时清除存储以恢复跟随系统。
 *
 * Time: O(1) Space: O(1)
 */
function initThemeToggle() {
  const meta = document.querySelector('meta[name="color-scheme"]');
  const toggleBtn = document.getElementById("theme-toggle");
  if (!meta || !toggleBtn) return;

  const applyStored = (value) => {
    meta.content = value === "dark" || value === "light" ? value : "light dark";
  };

  toggleBtn.addEventListener("click", () => {
    const systemDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
    const systemScheme = systemDark ? "dark" : "light";
    const target = getRenderedScheme() === "dark" ? "light" : "dark";

    try {
      if (target === systemScheme) {
        localStorage.removeItem(COLOR_SCHEME_KEY);
        meta.content = "light dark";
      } else {
        localStorage.setItem(COLOR_SCHEME_KEY, target);
        meta.content = target;
      }
    } catch {
      meta.content = target === systemScheme ? "light dark" : target;
    }
  });

  window.addEventListener("storage", (event) => {
    if (event.key === COLOR_SCHEME_KEY) {
      applyStored(event.newValue);
    }
  });
}

/**
 * Synchronize single-tree navbar between collapsed popover and wide inline mode.
 * 通过 ResizeObserver 动态切换导航栏的宽屏内联模式与窄屏原生 Popover 模式。
 *
 * Time: O(1) Space: O(1)
 */
function initResponsiveNavbar() {
  const header = document.getElementById("site-header");
  const inner = header?.querySelector(".header-inner");
  const menu = document.getElementById("site-menu");
  if (!header || !inner || !menu) return;

  let lastCollapsedWidth = 0;

  const syncLayout = (forceMeasure = false) => {
    const wasWide = header.classList.contains("is-wide");
    const currentWidth = header.clientWidth;

    if (!forceMeasure && !wasWide && currentWidth <= lastCollapsedWidth) {
      return;
    }

    const wasOpen = !wasWide && menu.matches(":popover-open");
    header.classList.add("is-measuring");
    header.classList.add("is-wide");
    menu.removeAttribute("popover");

    const fits = inner.scrollWidth <= inner.clientWidth;

    if (fits) {
      lastCollapsedWidth = 0;
    } else {
      header.classList.remove("is-wide");
      menu.setAttribute("popover", "auto");
      lastCollapsedWidth = currentWidth;
      if (wasOpen && typeof menu.showPopover === "function") {
        try {
          menu.showPopover();
        } catch {}
      }
    }

    requestAnimationFrame(() => {
      header.classList.remove("is-measuring");
    });
  };

  menu.addEventListener("click", (event) => {
    if (event.target.closest("a") && !header.classList.contains("is-wide")) {
      if (typeof menu.hidePopover === "function") {
        try {
          menu.hidePopover();
        } catch {}
      }
    }
  });

  if (typeof ResizeObserver !== "undefined") {
    const observer = new ResizeObserver(() => syncLayout(false));
    observer.observe(header);
    observer.observe(menu);
  }
  syncLayout(true);
}

/**
 * Show a brief polite toast message.
 * 显示轻量级无障碍 Toast 提示。
 *
 * Time: O(1) Space: O(1)
 *
 * @param {string} message Text to announce.
 */
function showToast(message) {
  const el = document.getElementById("toast-region");
  if (!el) return;
  el.textContent = message;
  el.classList.add("is-visible");
  if (state.toastTimer) clearTimeout(state.toastTimer);
  state.toastTimer = setTimeout(() => {
    el.classList.remove("is-visible");
  }, 2200);
}

/**
 * Update the primary download CTA label based on detected visitor OS.
 * 根据访问者操作系统自适应更新主下载按钮文案。
 *
 * Time: O(1) Space: O(1)
 */
function updateDownloadLabel() {
  const el = document.getElementById("download-label");
  if (!el) return;
  const ua = navigator.userAgent.toLowerCase();
  const isZh = state.lang === "zh-CN";
  if (ua.includes("mac")) {
    el.textContent = isZh ? "下载 macOS 版" : "Download for macOS";
  } else if (ua.includes("win")) {
    el.textContent = isZh ? "下载 Windows 版" : "Download for Windows";
  } else {
    el.textContent = isZh ? "下载安装包" : "Download Releases";
  }
}

/**
 * Apply i18n dictionary across DOM elements and simulator views.
 * 应用中英文文案字典并同步文档元信息与模拟器视图。
 *
 * Time: O(K) Space: O(1), where K is the number of [data-i18n] nodes.
 */
function applyLanguage() {
  const dict = I18N[state.lang];
  document.documentElement.lang = state.lang;
  document.title = dict["page.title"];

  const descMeta = document.querySelector('meta[name="description"]');
  if (descMeta) descMeta.content = dict["page.desc"];

  for (const node of document.querySelectorAll("[data-i18n]")) {
    const key = node.getAttribute("data-i18n");
    if (!key || !(key in dict)) continue;
    if (key === "hero.title") {
      node.innerHTML = dict[key];
    } else {
      node.textContent = dict[key];
    }
  }

  const langBtn = document.getElementById("lang-toggle");
  if (langBtn) {
    langBtn.setAttribute("aria-label", dict["nav.langAria"]);
  }

  updateDownloadLabel();
  updatePauseButton();
  renderSimulator();
}

/**
 * Update the Pause/Resume label without aria-pressed (WCAG 2.2.2).
 * 更新实时日志流暂停/继续按钮文本。
 *
 * Time: O(1) Space: O(1)
 */
function updatePauseButton() {
  const btn = document.getElementById("sim-pause-btn");
  if (!btn) return;
  btn.textContent = state.paused
    ? I18N[state.lang]["sim.resume"]
    : I18N[state.lang]["sim.pause"];
}

/**
 * Format current wall-clock time as HH:MM:SS.
 * 格式化当前时间为 HH:MM:SS。
 *
 * Time: O(1) Space: O(1)
 *
 * @returns {string} Formatted timestamp.
 */
function nowClock() {
  const d = new Date();
  return [d.getHours(), d.getMinutes(), d.getSeconds()]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
}

/**
 * Build syntax-highlighted hosts lines for the simulator editor.
 * 为交互模拟器生成带语法高亮与冲突提示的规则行。
 *
 * Time: O(L) Space: O(L), where L is the number of visible rule lines.
 */
function renderEditor() {
  const container = document.getElementById("sim-editor");
  const titleEl = document.getElementById("sim-editor-title");
  const metaEl = document.getElementById("sim-editor-meta");
  if (!container || !titleEl || !metaEl) return;

  const env = SIM_ENVS[state.env];
  const isZh = state.lang === "zh-CN";
  titleEl.textContent = `${env.name[state.lang]} · hosts`;
  metaEl.textContent = isZh ? "ArcSwap 快照已热更新" : "ArcSwap snapshot reloaded";

  const lines = [
    { type: "comment", text: isZh ? "# 精确域名优先于泛域名，默认 TTL=1s" : "# Exact domains override wildcards, default TTL=1s" },
    { type: "rule", ip: env.ip, domain: "api.example.com", wildcard: false },
    { type: "rule", ip: env.wildcardIp, domain: "*.dev.example.com", wildcard: true, conflict: state.localOn },
    { type: "cname", source: "web.test", target: env.cnameTarget },
  ];

  if (state.sharedOn) {
    lines.push({ type: "rule", ip: "10.0.0.9", domain: "sso.example.com", wildcard: false });
  }
  if (state.localOn) {
    lines.push({
      type: "rule",
      ip: "127.0.0.1",
      domain: "auth.dev.example.com",
      wildcard: false,
      note: isZh ? "手机解析 → 192.168.1.42" : "LAN clients → 192.168.1.42",
    });
  }

  container.textContent = "";
  lines.forEach((line, index) => {
    const row = document.createElement("div");
    row.className = `code-line${line.conflict ? " is-conflict" : ""}`;

    const num = document.createElement("span");
    num.className = "line-num";
    num.textContent = String(index + 1);
    row.appendChild(num);

    const content = document.createElement("span");
    if (line.type === "comment") {
      const c = document.createElement("span");
      c.className = "tok-comment";
      c.textContent = line.text;
      content.appendChild(c);
    } else if (line.type === "cname") {
      content.append(`${line.source} `);
      const kw = document.createElement("span");
      kw.className = "tok-cname";
      kw.textContent = "CNAME";
      content.appendChild(kw);
      content.append(` ${line.target}`);
    } else {
      const ip = document.createElement("span");
      ip.className = "tok-ip";
      ip.textContent = line.ip;
      content.appendChild(ip);
      content.append(" ");
      const dom = document.createElement("span");
      if (line.wildcard) dom.className = "tok-wc";
      dom.textContent = line.domain;
      content.appendChild(dom);

      if (line.conflict) {
        const badge = document.createElement("span");
        badge.className = "inline-warn";
        badge.textContent = isZh
          ? "auth.dev.example.com 被精确规则覆盖"
          : "auth.dev.example.com shadowed by exact rule";
        content.appendChild(badge);
      } else if (line.note) {
        const badge = document.createElement("span");
        badge.className = "inline-warn";
        badge.textContent = line.note;
        content.appendChild(badge);
      }
    }

    row.appendChild(content);
    container.appendChild(row);
  });
}

/**
 * Seed realistic DNS query logs for the active environment.
 * 为当前激活环境生成拟真的解析日志样本。
 *
 * Time: O(1) Space: O(1)
 */
function seedLogs() {
  const env = SIM_ENVS[state.env];
  const base = nowClock();
  state.logs = [
    {
      time: base,
      client: "192.168.1.86",
      domain: "api.example.com",
      action: "rule",
      result: env.ip,
      cost: "0.2ms",
    },
    {
      time: base,
      client: "192.168.1.86",
      domain: state.localOn ? "auth.dev.example.com" : "sso.dev.example.com",
      action: "rule",
      result: state.localOn ? "192.168.1.42" : env.wildcardIp,
      cost: "0.1ms",
    },
    {
      time: base,
      client: "192.168.1.91",
      domain: "api.example.com",
      action: "blocked",
      result: "HTTPS(65) NODATA",
      cost: "0.1ms",
    },
    {
      time: base,
      client: "127.0.0.1",
      domain: "crates.io",
      action: "upstream",
      result: "Corp DNS",
      cost: "18ms",
    },
    {
      time: base,
      client: "192.168.1.86",
      domain: "web.test",
      action: "rule",
      result: `CNAME → ${env.cnameTarget}`,
      cost: "0.3ms",
    },
  ];
}

/**
 * Push a synthetic DNS log record while the simulator is running.
 * 在模拟器未暂停时追加一条拟真解析日志（上限 24 条）。
 *
 * Time: O(1) Space: O(1)
 */
function pushSampleLog() {
  const env = SIM_ENVS[state.env];
  const pool = [
    { client: "192.168.1.86", domain: "api.example.com", action: "rule", result: env.ip, cost: "0.2ms" },
    { client: "192.168.1.91", domain: "pay.dev.example.com", action: "rule", result: env.wildcardIp, cost: "0.1ms" },
    { client: "192.168.1.86", domain: "api.example.com", action: "blocked", result: "AAAA NODATA", cost: "0.1ms" },
    { client: "127.0.0.1", domain: "github.com", action: "upstream", result: "Corp DNS", cost: "21ms" },
    {
      client: "192.168.1.86",
      domain: state.sharedOn ? "sso.example.com" : "metrics.internal",
      action: state.sharedOn ? "rule" : "upstream",
      result: state.sharedOn ? "10.0.0.9" : "Internal Guard",
      cost: state.sharedOn ? "0.2ms" : "9ms",
    },
  ];
  const pick = pool[Math.floor(Math.random() * pool.length)];
  state.logs.unshift({ time: nowClock(), ...pick });
  if (state.logs.length > 24) state.logs.pop();
}

/**
 * Render filtered log records into the simulator panel.
 * 渲染经过状态筛选后的解析日志列表。
 *
 * Time: O(N) Space: O(N), where N <= 24.
 */
function renderLogs() {
  const list = document.getElementById("sim-logs");
  const metrics = document.getElementById("sim-metrics");
  if (!list || !metrics) return;

  const env = SIM_ENVS[state.env];
  metrics.textContent = `Hit ${env.hitRate} · ${env.qps} QPS`;

  const actionLabels = {
    rule: I18N[state.lang]["sim.filterRule"],
    upstream: I18N[state.lang]["sim.filterUpstream"],
    blocked: I18N[state.lang]["sim.filterBlocked"],
  };

  const visible = state.logs.filter(
    (item) => state.logFilter === "all" || item.action === state.logFilter,
  );

  list.textContent = "";
  for (const item of visible) {
    const li = document.createElement("li");
    li.className = "log-row";

    const cells = [
      { text: item.time, cls: "" },
      { text: item.client, cls: "" },
      { text: item.domain, cls: "" },
      { text: actionLabels[item.action], cls: `log-status-${item.action}` },
      { text: item.result, cls: "" },
      { text: item.cost, cls: "log-cost" },
    ];
    for (const cell of cells) {
      const span = document.createElement("span");
      span.textContent = cell.text;
      if (cell.cls) span.className = cell.cls;
      li.appendChild(span);
    }
    list.appendChild(li);
  }
}

/**
 * Render all simulator regions (sidebar state, phone card, editor, logs).
 * 同步渲染模拟器全部区域状态。
 *
 * Time: O(N) Space: O(N)
 */
function renderSimulator() {
  const env = SIM_ENVS[state.env];
  const phoneStatus = document.getElementById("sim-phone-status");
  const phoneNote = document.getElementById("sim-phone-note");
  if (phoneStatus) phoneStatus.textContent = env.phone[state.lang];
  if (phoneNote) {
    phoneNote.textContent =
      state.lang === "zh-CN"
        ? "127.0.0.1 自动映射为 192.168.1.42"
        : "127.0.0.1 maps to 192.168.1.42 for LAN";
  }

  for (const btn of document.querySelectorAll(".env-item")) {
    const active = btn.getAttribute("data-env") === state.env;
    btn.classList.toggle("is-active", active);
    btn.setAttribute("aria-checked", String(active));
  }

  for (const chip of document.querySelectorAll(".filter-chip")) {
    chip.classList.toggle("is-selected", chip.getAttribute("data-filter") === state.logFilter);
  }

  renderEditor();
  renderLogs();
}

/**
 * Wire up interactive simulator controls and live log ticker.
 * 绑定模拟器交互事件与实时日志定时器。
 *
 * Time: O(1) Space: O(1)
 */
function initSimulator() {
  seedLogs();

  for (const btn of document.querySelectorAll(".env-item")) {
    btn.addEventListener("click", () => {
      const next = btn.getAttribute("data-env");
      if (!next || !(next in SIM_ENVS)) return;
      state.env = next;
      seedLogs();
      renderSimulator();
    });
  }

  const sharedToggle = document.getElementById("toggle-shared");
  if (sharedToggle) {
    sharedToggle.addEventListener("change", (event) => {
      state.sharedOn = Boolean(event.target.checked);
      renderSimulator();
    });
  }

  const localToggle = document.getElementById("toggle-local");
  if (localToggle) {
    localToggle.addEventListener("change", (event) => {
      state.localOn = Boolean(event.target.checked);
      seedLogs();
      renderSimulator();
    });
  }

  for (const chip of document.querySelectorAll(".filter-chip")) {
    chip.addEventListener("click", () => {
      const filter = chip.getAttribute("data-filter");
      if (!filter) return;
      state.logFilter = filter;
      renderSimulator();
    });
  }

  const pauseBtn = document.getElementById("sim-pause-btn");
  if (pauseBtn) {
    pauseBtn.addEventListener("click", () => {
      state.paused = !state.paused;
      updatePauseButton();
    });
  }

  // Honor reduced-motion preference by starting live ticker only when allowed
  if (!window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    setInterval(() => {
      if (state.paused || document.hidden) return;
      pushSampleLog();
      renderLogs();
    }, 2600);
  }
}

/**
 * Bind copy-to-clipboard buttons with graceful fallback.
 * 绑定一键复制按钮并兼容无 Clipboard API 环境。
 *
 * Time: O(1) Space: O(1)
 */
function initCopyButtons() {
  for (const btn of document.querySelectorAll(".copy-btn")) {
    btn.addEventListener("click", async () => {
      const targetId = btn.getAttribute("data-copy-target");
      const target = targetId ? document.getElementById(targetId) : null;
      const text = target?.textContent?.trim() ?? "";
      if (!text) return;

      let ok = false;
      try {
        await navigator.clipboard.writeText(text);
        ok = true;
      } catch {
        const helper = document.createElement("textarea");
        helper.value = text;
        helper.style.position = "fixed";
        helper.style.opacity = "0";
        document.body.appendChild(helper);
        helper.select();
        try {
          ok = document.execCommand("copy");
        } catch {}
        helper.remove();
      }

      if (ok) {
        showToast(I18N[state.lang]["common.copied"]);
      }
    });
  }
}

/**
 * Initialize language switcher button.
 * 初始化中英双语切换按钮。
 *
 * Time: O(1) Space: O(1)
 */
function initLanguageToggle() {
  const btn = document.getElementById("lang-toggle");
  if (!btn) return;
  btn.addEventListener("click", () => {
    state.lang = state.lang === "zh-CN" ? "en" : "zh-CN";
    try {
      localStorage.setItem(LANG_KEY, state.lang);
    } catch {}
    applyLanguage();
  });
}

// Bootstrap page interactions
initThemeToggle();
initResponsiveNavbar();
initLanguageToggle();
initCopyButtons();
initSimulator();
applyLanguage();
