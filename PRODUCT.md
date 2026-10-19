# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **AI Agent（Claude Code / Cursor 等编程 Agent）**：在用户本机启动开发服务，需要结构化接口（HTTP API / WebSocket / MCP Server）上报与查询服务状态，而不是每次进 shell 拼 `ps`/`lsof`。Agent 接口是产品第一人格，UI 定位是"旁观 Agent 在做什么的窗口"。
- **非技术 vibe coder**：用 AI 写程序、完全不懂命令行，终端对他们不是"门槛高"而是完全不可用。需要一眼知道"我的程序是不是还活着"、点一下就能打开看效果，全程不接触命令行痕迹。
- **极客 / 专业开发者**：本地并行多服务（前端+后端+DB+AI 工具），要端口、PID、命令、日志、资源占用等细节的掌控力，但不想重复 `lsof`、翻 history。与小白要的是同一件事——双密度同一张卡片同时服务两类人，不做取舍。
- **团队技术负责人（次要）**：一份配置导入即用，为新成员标准化本地开发环境（对应 P2 导入/导出）。

## Product Purpose

NoTerm（noterm.run）是面向 AI 编程时代的**本地服务控制面板**（macOS 桌面应用，开源免费）：让 AI Agent 启动的本地服务对人可见、可控，也让不懂终端的人能启动、查看、访问自己电脑上跑的程序。核心命题：人和 Agent 共用的、关于"本地服务是否存活、如何访问"的唯一公共视图。成功 = 开源采用度（GitHub star / 真实活跃安装量）、生态接入（被 Claude Code / Cursor 等收录为推荐 MCP Server 的工具数量）、社区健康度、留存；明确不采用营收类指标，不设功能墙、不收集非必要数据。

## Positioning

桌面端"本地服务状态中枢"，同时服务人与 Agent。相邻产品无法如实复制的组合：① **AI Agent 原生可读写**——HTTP API + WebSocket + MCP 是 P0 第一人格，任何 Agent 都能查询/启动/停止服务并拿到结构化反馈；② **跨工具聚合**——不管哪个 Agent 或手动启动的服务，注册进 NoTerm 即统一可见可管，独立于任何 IDE/Agent 厂商；③ **零终端可视化管理**——不是"简化版终端"，而是完全不暴露终端痕迹的默认体验。明确不是：终端替代品（iTerm/Warp）、服务器运维工具（PM2/systemd 替代品）、"更好看的进程管理器"（护城河太浅）。开源、免费、不收集数据本身是建立信任的机制而非商业模式。

## Operating Context

- 用户在 macOS 本机用 AI 编程工具开发；Agent 在终端里启动 dev server / 数据库 / 模型服务。NoTerm 以桌面应用常驻（关窗即隐藏窗口），人通过面板旁观与操作，Agent 经 HTTP/WS/MCP 读写同一份常驻引擎状态（权威源唯一）。
- 权威产品/设计文档在仓库外 doc-vault（路径见 AGENTS.md）；仓库内 `docs/design/noterm_prototype_vue_v4.html` 为当前有效 UI 原型（v2/v3 为历史稿）。
- 进度（2026-08 注记）：MVP 1–3 与 P1 大部分已落地——HTTP API + WS + MCP（8 tools，瘦客户端）、创建项目双入口、访问入口双通道识别（日志识别 + lsof 端口探测兜底，手动填写永不覆盖）、崩溃自动重启（连续 5 次快速崩溃熔断）、系统通知、进程树资源占用、拖入文件夹添加、标签分组、全部启动/停止。尚未完成：应用设置（语言/MCP Token 管理）、菜单栏托盘快速启停、右键菜单、技术栈/版本显示、进程编排依赖链。

## Capabilities and Constraints

- 仅 macOS 13+（Windows/Linux 明确排除，社区相关 PR 不收）；Tauri 2 + Rust（`noterm-engine` 纯 Rust 库、不得依赖 Tauri）+ Vue 3 + Pinia + Tailwind CSS v4；`noterm-mcp` 必须瘦客户端——只经本地 HTTP API 与常驻引擎对话，严禁出现两份互不知情的进程管理状态。
- **"启动方式"与"访问方式"分离建模**：用户关心"怎么打开"而非"什么命令启动"，两字段独立。
- **简易/极客是同一张卡片的双密度**：卡片常驻人话状态与关键信息（端口/路径/运行时长），"详情"展开端口/PID/命令/日志；共用同一数据模型，不是两套界面。
- **人话状态只做描述不引导**：✅ 正常运行 / ❌ 无法启动 / ⏳ 正在启动；禁止 `running · pid 48213` 这类原始状态与不可点击的引导语。
- **本地 HTTP API 安全面**：仅绑定 127.0.0.1 不够，须校验 Origin/Referer 拒绝跨站请求；令牌只走自定义 header（`x-noterm-token`），禁止 URL 参数与 cookie。
- 已定案：开源协议 **MIT OR Apache-2.0 双协议**（2026-10-19）。
- 明确待决策（不得擅自定案）：贡献者治理与 CLA、i18n 实现方案（vue-i18n vs 轻量字典）、托盘展示策略（全部项目 vs 仅运行中）、技术栈识别数据源边界（仅清单文件 vs 加运行时探测）、非商业可持续机制。

## Brand Commitments

- 名称 **NoTerm**；域名 **noterm.run**（域名即产品主张：no term(inal) + .run）；Slogan **「不用终端，也能运行。/ No terminal. Just run.」**
- 文档、注释、UI 文案默认使用中文，代码标识符用英文。
- 开源、免费、不收集数据是面向用户的公开信任承诺，涉及发布与 README 时不得违背。

## Evidence on Hand

- 仓库内：可运行工程（`pnpm tauri:dev`；`NOTERM_SEED_DEMO=1` 可注入演示项目做端到端验收）、`docs/design/noterm_prototype_vue_v4.html` + prototype.png。
- 仓库外：doc-vault 产品文档（定位/用户/P0–P3/MVP/风险/待决策事项）、NoTerm Design System（完整设计规范 + UI 生成提示词模板）、开发规划（Phase 规划与验收标准）。
- 无真实用户数据、testimonials、媒体报道或案例研究——未来工作不得虚构。

## Product Principles

1. **AI Agent 接口是第一人格**：接口能力（HTTP/WS/MCP）优先级不低于 UI，UI 是旁观窗口；功能取舍先问 Agent 能不能用了。
2. **一切围绕"是否存活、如何访问"的公共视图**：任何功能不偏离该核心命题，警惕被贡献者需求拖成大杂烩。
3. **双密度不分家**：关键信息常驻卡片、全部细节随"详情"展开，同一数据模型同一张卡片，不按身份分界面。
4. **人话优先**：状态与文案面向完全不懂终端的人，只描述、不引导、不暴露原始术语。
5. **信任先行**：本地优先、开源免费、不收集数据；接管启停权限的工具，信任是第一体验。

## Accessibility & Inclusion

- 核心包容目标：让完全不懂命令行的用户独立可用（零终端痕迹的默认体验）。
- 界面语言中文为主，English 切换为 P1（覆盖全部 UI 文案，选择需持久化）；实现方案待决策。
- 无既定 WCAG 等级要求。
