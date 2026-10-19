# AGENTS.md — NoTerm 工作区指令

## 项目是什么

NoTerm（noterm.run）是面向 AI 编程时代的**本地服务控制面板**（macOS 桌面应用，开源免费）：让 AI Agent 启动的本地服务对人可见、可控。核心命题：人和 Agent 共用的"本地服务是否存活、如何访问"的唯一公共视图。明确不是终端替代品、不是服务器运维工具。

**仓库当前状态**：工程代码已落地（`src/` Vue 前端、`src-tauri/` Tauri 壳、`crates/` Rust workspace），在现有代码库上继续开发；`docs/design/` 下的 UI 原型（v4 为当前有效版本）仅作改界面时参考。

## 技术栈（已定案）

主架构：**Tauri 2 + Rust + TypeScript + Vue 3 + Vite + Pinia + Tailwind CSS v4 + @lucide/vue + shadcn-vue**。无历史包袱，兼容前提下一律用最新稳定版；UI 组件按需引入，不预先安装整库。

- **工程结构**：cargo workspace——`noterm-engine`（进程管理/日志管道/端口检测的纯 Rust 库，**不得依赖 Tauri**）+ `noterm-app`（Tauri 壳 + Vue 前端）；Phase 2 预留 `noterm-mcp`（独立 stdio 二进制）。**架构铁律**：`noterm-mcp` 必须是瘦客户端——只通过本地 HTTP API 与常驻引擎实例对话，引擎状态权威源唯一，严禁出现两份互不知情的进程管理状态（详见开发规划 Phase 2 第一优先决策）。
- **工具链**：包管理器 pnpm；前端 lint/format 用 Biome，Rust 用 clippy + rustfmt；最低支持 macOS 13+（`.cargo/config.toml`）；bundle identifier `run.noterm.desktop`。
- **Rust crate 默认项**（可按需调整）：axum（本地 HTTP/WS）、rmcp（MCP SDK）、tokio::process（进程）。
- **Tailwind v4 注意**：设计 token 在 `src/style.css` 的 `@theme`（app-bg / card-bg / ink / status-* / ease-smooth）；设计系统文档与原型按 v3 写法，参考时注意换算；shadcn-vue 组件未适配 v4 的直接按设计规范手写。
- 引擎层通过 Tauri command/event 与前端通信；前端状态用 Pinia 管理（`src/stores/`）。
- 开源协议**已定案 MIT OR Apache-2.0 双协议**（2026-10-19，取代此前的"暂定 MIT"）：MIT 保最大采用度，Apache-2.0 补专利授权与专利反制条款（NoTerm 的本地 API / MCP / 代理设置可能进企业采购清单，专利是法务必问项）。权威源是 workspace `Cargo.toml` 的 SPDX 表达式，全文见 `LICENSE-MIT` / `LICENSE-APACHE`，`scripts/check-license.sh` + CI `license-guard` 门禁强制三者不漂移（改协议要同步改这三处）；README 徽章与 License 段也要跟着改。**加 SPDX 版权头时两个协议都可以声明**（双协议项目的通行写法）。
- 分发签名**现阶段裁定 ad-hoc（2026-09-20）**：不加 Apple Developer 账号、不签名公证；用户放行说明已写进 README Install 段。将来用户量需要时再上 Developer ID + 公证（维护者本机钥匙串 + 环境变量公证，参考 anywhere-labs/dsh-desktop 的 release-mac 模式），不要提前引入证书配置。

## 开发命令

```bash
pnpm install          # 前端依赖
pnpm tauri:dev        # 桌面应用开发模式（= pnpm tauri dev，日常启动用这个）
pnpm check:all        # 提交前一键检查：Biome + vue-tsc + cargo check
pnpm lint             # Biome（lint + 格式检查）
pnpm format           # Biome 格式化
pnpm check:ts         # vue-tsc 类型检查
pnpm check:rust       # cargo check --workspace
pnpm test:rust        # cargo test --workspace
pnpm build            # vue-tsc + vite 构建（CI 用）
pnpm tauri:build      # 打包桌面应用（dmg/app）
cargo fmt             # Rust 格式化
cargo clippy --workspace --all-targets -- -D warnings
```

## 验收辅助钩子

- `NOTERM_SEED_DEMO=1 pnpm tauri:dev`：启动时注入演示项目（python http.server）并自启，用于无 UI 交互的端到端验收；环境变量不设则完全无感，正式包不受影响。

## 已知坑

- **bundle identifier 绝不能以 `.app` 结尾（打包版系统通知静默失效的根因，2026-09-14 踩过）**：Tauri 按 identifier 命名数据目录——`~/Library/Application Support/<id>`、`~/Library/WebKit/<id>`、`~/Library/Caches/<id>`。旧 id `run.noterm.app` 使这些目录名长得像 App 壳，LaunchServices 扫描时把它们注册成幽灵 bundle 认领通知身份，真身（含从 target 目录直接打开的正规 .app）反而建不起授权，通知全静默。修复：id 改为 `run.noterm.desktop`，setup 开头 `migrate_legacy_identifier_dirs` 搬存档（projects.json/locale/agent-token）并删除旧 id 命名的全部目录；MCP 读 token 路径同步（新路径优先旧路径兜底）。**换回 .app 结尾的 id 等于复发**；验证手段：`lsregister -dump | grep <id>` 看认领路径、`defaults read com.apple.ncprefs.plist apps | grep noterm` 看授权记录是否存在。
- **dev 模式系统通知挂终端图标**：通知图标由投递身份决定，逐条自定义做不到。mac-notification-sys 内部的身份查询（AppleScript `get id of application "use_default"`）必然失败，写死回退 `com.apple.Terminal`，裸二进制的通知就挂终端图标。修复：setup 里调 `mac_notification_sys::set_application(identifier)` 显式声明身份，且 LaunchServices 须能解析该 id——dev 环境靠图标壳 `~/Applications/NoTerm-dev-icon.app`（同 id（现为 `run.noterm.desktop`）+ NoTerm icns + LSUIElement，`lsregister -f` 注册）；打包安装正式版后同 id 由真身取代，壳可删。
- **窗口标题栏三件套**：`tauri.conf.json` 里 `titleBarStyle: "Overlay"` + `hiddenTitle: true`（隐藏系统标题文字）+ `trafficLightPosition {x:16, y:28}`。**y 的实测语义 ≈ 灯中心 = y − 2.2**（y=28 → 中心 ≈25.8，恰为 52px 通条中线；改工具条高度须重算并实测）。布局为 v5 原生结构：**全宽 52px 工具条**（bg-sidebar-bg + 底 hairline；红绿灯悬左上 16..68，工具条 pl-[80px] 让位，侧栏开关紧随灯后；动作/搜索在右）→ **平铺侧栏**（190px，bg-sidebar-bg + 右 hairline，无浮岛，收起宽度归零）+ 内容区平铺 → **底部状态栏全宽贴底 26px**，侧栏与内容列都终止在其顶线上。详情标题行（项目名/状态胶囊/访问入口主链接）在 ServiceDetail 页头内部（形变锚点内，随盒子揭示）；**Info/Logs 页签自 2026-10-11 迁 TitleBar**（复用 SegGroup tablist，与 ⋯ 菜单同驻工具条右区，页头只留对象级动作）。**设置是第二个 Overlay 窗口**（2026-10-05 起独立窗口化）：settings.html 独立 webview、`label: "settings"` 静态定义 visible:false、红绿灯 y=24（44px 拖拽条中线，SettingsWindow.vue 的 `[data-os]` 分支承载平台差异——Windows 扩展只动 conf + CSS）；打开走 `open_settings`（单例置前），关闭走全局 CloseRequested→hide 不销毁；跨窗口语言同步经 `locale-changed` 事件（两 webview 是隔离 JS 上下文，localStorage 只管下次启动）。
- **打包后启动服务 exit 127（dev 模式正常）**：双击启动的 GUI 继承的是 launchd 窄 PATH（/usr/bin:/bin:/usr/sbin:/sbin），且 `$SHELL -l -c` 只吃 .zprofile 级 rc，覆盖不到 .zshrc 里 nvm/brew 的 PATH 注入。修复在 `crates/noterm-engine/src/shellenv.rs`：首次 spawn 前用 `$SHELL -l -i -c /usr/bin/env` 抓用户 shell 的真实 PATH 并进程内缓存，`launch_session` 显式注入（项目自配 PATH 在其后可覆盖）。改进程启动逻辑时保持这条注入链（2026-09-14 踩过）。
- **红绿灯位置运行中漂移（贴顶）**：`trafficLightPosition` 由 tao 在自家内容视图 `drawRect` 时应用（语义：x=按钮左缘，y 只撑高标题栏容器、按钮 y 不归它管；实测 y=28 新鲜启动 → 按钮中心 ≈(23,26)，恰在 52px 工具条中线）。但 macOS 在 hide/show、激活切换等时机重排标题栏会把按钮打回默认贴顶位 (8,8)，且不再触发 tao 的 drawRect——位置就永久漂了。修复：`src-tauri/lib.rs` 的 `force_content_redraw`（setNeedsDisplay 强制重绘让 tao 重应用 inset），挂在 Focused/Resized 事件 + 启动后延迟补刀。改工具条高度时按「y=高度/2+2」重算并实测（2026-09-14 踩过）。
- **TypeScript 锁定 ~5.9**：TS 7（原生重写版）与 vue-tsc 不兼容（不再导出 `typescript/lib/tsc`）。升级前先验证 vue-tsc 支持情况。
- **图标包是 `@lucide/vue`**：`lucide-vue-next` 已于 2026-03 废弃，不要装回来。
- **Biome 范围排除了 `docs/` 与 `src-tauri/`**（biome.json `files.includes` 负向规则）：设计原型 HTML 绝不允许被格式化改动。
- Biome 对 `.vue` 模板变量分析有限，noUnused 规则对 `.vue` 已关闭，真正的未用变量检查由 vue-tsc（noUnusedLocals）在 build 时做。
- **`.vue` 模板根元素之前不能放 HTML 注释**：dev 编译保留注释节点使组件成为 fragment，test-utils 对根元素的事件派发（trigger keydown/contextmenu）会静默失效——注释放根元素内部（ProjectCard 2026-09-11 踩过）。
- **模板引用未导入的组件会静默渲染为空**：Vue 对无法解析的组件运行时不报错、只输出空自定义元素；vue-tsc 的 noUnusedLocals 又不检查模板里"用了但没 import"的名字——结果就是图标消失且两道检查全绿（ExternalLink 2026-09-12 踩过）。删共享导入前先 grep 模板。
- **View Transitions 形变禁止"第二动画时钟"（卡片↔详情展开/收回尾部 pop 的根因）**：`startViewTransition` 生效的整段时间里真实 DOM 被快照盖住，同一次状态切换若还触发 CSS/Vue 过渡（`transition-colors`、`<Transition mode="out-in">` 等），会在快照底下不可见走完、且让新快照截到过渡起点的旧长相，揭幕瞬间硬切（pop/拖尾）。铁律：卡片↔详情切换路径上的元素——TitleBar 标题区/工具栏/返回键、形变回调内挂载的组件（如 LogPanel）——一律瞬时落位，动画全交给快照交叉淡化（编排契约见 `src/lib/vt.ts` 头注释）；给任何元素加过渡前，先确认它不在 `withViewTransition` 回调的切换路径上。命名图层两态高度有差时，快照需 `object-fit:none` + `mix-blend-mode:normal`、组加兜底底色（配方见 `style.css` 的 app-header 规则）。诊断教训：页面线程 60fps 满帧 ≠ 没问题——pop 是编排冲突，调时长/换 transform 治不了（2026-09 踩过三轮无效修复）；另外提交说明与 diff 可能不符，验收修复前先确认代码真的落了。**连带坑**：`view-transition-name` 会让所在元素成为独立 stacking context，内部子元素的 z-index 不再与页面其余部分竞争——锚点类上移到 TitleBar 根容器后，层级必须由该容器自己扛（`relative z-40`），否则工具栏下拉菜单会被 main 的 mask 滚动容器（同为 stacking context、DOM 靠后）盖住。
- **WKWebView 焦点链四坑（2026-09-18 连环排查定案，改画廊/焦点交互前必读）**：① **焦点丢回 body = 区域键盘全灭**：窗口失活时 WKWebView 可能把 DOM 焦点丢回 body；"webview 无聚焦元素"状态下 ⌘A 会被 Edit 菜单预定义 Select All 的键等效先认领，根本到不了 JS 的 keydown，方向键/⌘A/Space 随之全部失灵，只有 Tab 重新进区才恢复。修复（`src/App.vue`）：focusin 持续追踪最后一个有效焦点持有者（不能在 blur 瞬间捕获——失焦事件到达 JS 时焦点可能已被丢回 body），`onFocusChanged(true)` 时 activeElement 为 body 则恢复之（断链回落画廊容器），即 Finder 的 first responder 语义。② **任何路径都不得把焦点"按住不动"或 blur 到 body**：画廊空白 mousedown 一律不 `preventDefault`（阻默认会连 WebKit"点击恢复键盘 first responder"一起取消，切走再切回点空白即死键）；"点空白清除选中"后也不要 blur 收尾——放行默认行为，焦点自然落进画廊容器（最近可聚焦祖先），侧栏游标环等外部视觉由各自的 pointerdown 兜底收起。这两个机制叠加曾重新制造 ① 的 body-死键（⌘A→点侧栏→点画廊空白→键盘全灭）。③ **画廊"区域激活"视觉态（选中蓝框/灰框）＝"最近一次交互落点"说了算**（App.vue 的 `galleryFocused` 单信号量，写点只有三处事实信号：pointerdown 落点、focusin 落点（Tab 进出区/程序聚焦/窗口失活丢回 body 都走它）、画廊 keydown 到达（键盘落在容器＝区域持有键盘语境）；窗口级失焦另由 `app-window-blurred` 兜底置灰）。**不能用 focus-within ∥ 按压落点的纯 computed**——WebKit 点击非聚焦骨架（工具栏空白）可能不移走焦点，焦点信号滞留真值，"或"出来会把"⌘A→点工具栏"误判为仍在区域内（蓝框不转灰，2026-09-18 实测翻车）。曾用五个监听器命令式写同一个 ref、各带例外分支，每修一处就在另一路径开洞（遗留 bug 即其产物）——禁止加第四个写点或例外分支。按压期间防选中闪强调色用 `.is-pressing` 状态类（pointerdown 置、click/pointercancel 清，CSS 规则同 `gallery-unfocused`，且仅左键——右键菜单期间选中保持原色），不要回到 preventDefault。诊断技术可复用：Rust 侧 NSEvent 本地监视器（objc2-app-kit + block2，原生层先于 webview）+ 前端 pointerdown/keydown 打点带 `focus=` 标签，三层对照定位事件死在哪一层。④ **透明窗口点击不激活**：`transparent: true` 时点击可能只激活而不投递进视图（NSView `acceptsFirstMouse` 语义），方向键仍打到上一个应用。修复＝tauri.conf 窗口配 `acceptFirstMouse: true`（首击同时投递进 webview）+ App.vue document pointerdown 在 `windowFocused` 为 false 时 `getCurrentWindow().setFocus()` 强制激活（capabilities 需 `core:window:allow-set-focus`）。两者缺一不可：没有 acceptFirstMouse 首击进不了 JS，兜底没机会跑；没有 setFocus 兜底，透明窗口激活链路偶发失效时无药可救。
- **CLI 清单「一轮扫描没扫到」绝不能直接删条目（2026-10-05 codex 消失事故，改扫描/合并逻辑前必读）**：npm 系包管理器更新/安装的 reify 阶段会先把旧 bin 软链改名挪走（如 `codex` → `.codex-XXXX`，点文件又被扫描过滤跳过）、数秒后才建新链——恰在间隙里运行或收尾的扫描读不到该工具。事故链：A 工具动作完成触发全量重扫（耗时数分钟）→ 扫描期间 B 工具（codex）的更新正处于间隙 → 扫描收尾 apply_scan 把 B 整条缓存条目无条件删除（用户视角：更新完版本，工具从清单消失）；B 自己动作后的重扫又被 CAS 防重入静默吞掉，此后再无扫描，条目永不自愈。修复双层，改扫描/合并逻辑时必须保持：① **apply_scan 消失保护**（`cli/mod.rs`，回归测试 `apply_scan_keeps_unscanned_entry_*`）：该键有动作在途，或二进制路径仍在盘上（`symlink_metadata`，不跟随软链——链接自身在场即算）→ 保旧一轮；真卸载链路（npm/brew uninstall、废纸篓）必删路径，不受影响；空路径条目与 pending 存根不适用。② **run_cli_scan 补跑循环**（`engine.rs`）：CAS 早退不再直接 return，置 `scan_redrive` 标记，当前扫描收尾后由持有者续跑一轮——被挡下的最后一个请求者的扫描一定落地。

## 必读文档（改代码前先读）

产品与设计的权威来源在仓库外的知识库，不在本仓库：

- `/Users/wuguofeng/Documents/knowledges.localized/doc-vault/03_Personal/项目/NoTerm/NoTerm-产品文档.md` — 定位、用户、功能优先级（P0–P3）、MVP 范围、风险、待决策事项。涉及功能取舍时以此为准。
- 同目录 `NoTerm Design System.md` — 设计规范（2026-09-11 起内容已整体替换为 v5 DESIGN-SPEC，与仓库 `docs/design/v5/DESIGN-SPEC.md` 一致，仓库内版本为权威）。写任何界面前必须读。
- 同目录 `NoTerm-开发规划.md` — 开发 Phase 规划与验收标准。
- 本仓库 `docs/design/v5/`（DESIGN-SPEC.md + 两张参考页）— **v5 为当前有效设计规范**（macOS 原生工具质感 + 平铺布局/通条工具栏）；`docs/design/noterm_prototype_vue_v4.html` 为历史稿。
- 本仓库 `docs/design/UI-RULES.md` — **实现层规则**（布局骨架/交互约定/反馈语言/动效/一致性自检清单，2026-09 CLI 域五轮验收沉淀；2026-09-28 起跨版本生效；§3.1 为 2026-09-29 v6 迁移定稿的动作归位模型：对象级高频驻详情页头动作行、TitleBar 只留记录级管理）。写任何界面前与 DESIGN-SPEC 一起必读；新增页面须走其 §7 自检清单（data-parity 锚点 + 截图基准 + 约定契约）。

## 产品不变量（不可违背的设计决策）

1. **AI Agent 接口是第一人格**：HTTP API + WebSocket + MCP Server 是 P0，UI 是"旁观 Agent 在做什么的窗口"。
2. **"启动方式"与"访问方式"分离建模**：用户关心的是"怎么打开"，不是"什么命令启动"。每个服务有独立的启动命令字段和访问入口字段。
3. **简易/极客是同一张卡片的双密度，不是两套界面**：卡片常驻人话状态与关键信息（端口/路径/运行时长；2026-09-03 修订，"默认极简"方案实测失败），"详情"展开露出 PID/命令/日志等全部信息。两模式共用同一数据模型。
4. **人话状态**：用"✅ 正常运行 / ❌ 无法启动 / ⏳ 正在启动"——状态文案**只做描述**，不内嵌"点这里看看"这类不可点击的引导语（2026-08-29 修订）；不显示 `running · pid 48213` 这类原始状态。

## 设计系统硬规则（写 UI 时）

权威规范：`docs/design/v5/DESIGN-SPEC.md`（视觉，随版本演进）+ `docs/design/UI-RULES.md`（交互与实现，跨版本；含一致性自检清单）。以下为速查摘要，冲突时以两份文档为准。

- **双主题**：语义色全走 `src/style.css` 的 `--nt-*` CSS 变量（light + `prefers-color-scheme: dark` 覆盖），`@theme inline` 映射成 Tailwind token——写界面只用语义 token（`bg-card-bg` / `text-ink-secondary` / `border-hairline` / `bg-fill` 等），**禁止新增 `black/xx`、`#0071e3` 这类硬编码**；基于变量的 token 不要用 `/alpha` 修饰符（编译成 color-mix，macOS 13.0 的 Safari 16.1 不支持），需要透明度变体时在 style.css 定义专用变量。
- 分层背景：window/content（实色内容层）/ card（抬升面白）/ panel（分组底）为实色；**sidebar（侧栏+工具栏材质）保留半透明 vibrancy**（2026-09-30 对齐 apple-design：材质只给浮在内容之上的功能层）；fill / fill-hover / fill-active 为官方 gray-alpha 填充与 hover/按压系。
- 系统字体栈 `-apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", sans-serif`；基准 `text-[13px]`；mono 栈 `"SF Mono", ui-monospace, Menlo`。层级靠字重和文本三级 token（ink / ink-secondary / ink-muted），不放大字号、不用全大写字距标签。
- **边框一律 0.5px hairline**（`border-[0.5px] border-hairline`，hover 用 `hairline-strong`），禁 1px 实体灰边框与纯黑文本。
- 五级圆角：控件/页签 `6px`、按钮/输入框 `8px`、**卡片/列表分组容器 `10px`**、浮层/菜单 `12px`、**模态窗口/大面板 `16px`**（2026-09-30 对齐 apple-design 刻度，含同心规则：内层 = 外层 − 内边距档）。
- 状态色：运行 `#34c759`、错误 `#ff3b30`、警告 `#ff9500`（文字用 `-deep` 变体，暗色自动回基色）；已停止 `#8e8e93`。卡片/密集列表用「色点 + 文字」（`StatusBadge dense`），胶囊徽章只出现在详情页头。
- **启停按钮禁止按状态着色**（v5 反模式）：一律中性 `--control-bg` 灰底 + `currentColor` 图标，仅按压透 accent（`.control-btn`）；方向（启动/停止）由图标形状表达。**唯一例外（2026-10-11 detail-optimization 用户裁定）**：项目详情页头的**唯一主按钮**随状态切换（打开/启动/重启）用 accent 实底——该铁律反的是"绿色启动钮"，状态驱动的单一强调位是页头语言；卡片/列表行启停钮仍守本铁律。
- 布局骨架（v5 project-list.html）：全宽 52px 工具条（红绿灯 + 侧栏开关在左、动作/搜索在右，底 hairline）→ 平铺侧栏（190px，bg-sidebar + 右 hairline）+ 内容区平铺（卡片直接铺底）→ 26px 状态栏全宽贴底。工具栏只放动作，计数只在状态栏；画廊态无大标题（身份由侧栏承载）。
- 技术栈固定配色（`src/lib/stacks.ts`，每栈一色不复用）；标签徽章只在详情页与侧栏出现，**不在密集卡片网格上重复**。
- 动效缓动一律 `cubic-bezier(0.2, 0.8, 0.2, 1)`，过渡 0.15–0.3s；卡片 hover 只加阴影 + 加深边（不上浮位移）；View Transitions 旧快照需 `object-fit: none` + `overflow: hidden` 防拉伸。
- 阴影走变量：卡片 hover `--nt-shadow-card-hover`，浮层 `--nt-shadow-float`（暗色自动加重）。
- **shadcn-vue 默认主题必须整套覆盖**：引入任何组件时，把 `--radius`、`--primary` 等 shadcn CSS 变量映射到上述 token，禁止带着自带 zinc/slate 配色与默认圆角上线——装出来必须是 NoTerm 的长相，不是 shadcn 的。

## 约定与注意

- **语言策略（2026-10-19 起，开源就绪定案）**：代码注释、测试名（describe/it）、CHANGELOG、开发日志（eprintln）、面向 Agent 的接口文案（MCP 描述与 instructions、HTTP API 错误消息、引擎 Display 串）默认**英文**，且注释**只写约束与理由**——不写日期、裁定过程、"取代此前的 X"式叙事（决策历史归 AGENTS.md/CHANGELOG/git history）；UI 文案一律走 i18n 双语（zh 权威键集，en 缺键编译期报错；新增用户可见错误走错误码 + `errors.*` / `errorHints.*` 词典，禁止裸字符串直通界面）；面向中文用户的 `README.zh-CN.md` 与维护者工作文档（AGENTS.md / PRODUCT.md / docs/design/）保持中文；代码标识符与提交说明英文（既有纪律）。
- 原型 HTML 依赖 CDN（tailwindcss cdn、Vue CDN），仅作设计参考，不可直接当生产代码。**要预览页面视觉效果时，直接在浏览器打开 `docs/design/noterm_prototype_vue_v4.html`**（用户指定的预览方式）。
- 平台目标 MVP 仅 macOS（Windows/Linux 明确排除，社区相关 PR 不收）；涉及进程树杀灭、SIGTERM→等待→SIGKILL 优雅退出等引擎行为时注意 Darwin 特性。
- **本地 HTTP API 安全面**（Phase 2）：仅绑定 127.0.0.1 不够，需校验 Origin/Referer 拒绝跨站请求；令牌只走自定义 header，禁止 URL 参数与 cookie。
- 知识库文档（doc-vault）在仓库外，修改它们不会出现在 git 状态里；仓库内改动才提交。
