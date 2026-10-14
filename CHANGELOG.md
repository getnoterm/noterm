# Changelog

本文件记录 NoTerm 的对外可见变更。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [SemVer](https://semver.org/lang/zh-CN/)。

## [0.9.2] — 待发布

### 新增

- **代理设置（设置 → 网络）**：三态网络通道——**自动**（默认，复刻终端环境：先取 shell
  代理变量，其次 macOS 系统代理并翻译为子进程可用的环境变量，都没有则直连）/ **直接连接** /
  **自定义**（手填 http(s)/socks5 地址，附测试连接）。生效范围：CLI 工具的更新/卸载动作
  （npm/brew/cargo/pnpm/bun/npx 与 git ls-remote 版本兜底）及版本检测请求（npm registry /
  crates.io / formulae.brew.sh / GitHub）。修复 GUI 进程继承 launchd 干净环境导致代理用户
  「终端 3 秒完成、应用 3 分钟超时」的割裂（2026-10-15 apifox/gh 排查定案）；环境探测带
  30 秒缓存，代理工具中途开关可跟上；代理地址含凭据时展示与错误文案自动抹除。

## [0.9.1] — 待发布

### 新增

- **同源升级串行队列**：更新/卸载动作按全局目录族排队（npm 系一条、Homebrew 一条、Cargo 一条），
  杜绝并发安装互踩包管理器半更新窗口（codex 消失事故的同族风险）；动作失败不阻塞队列。
- **全部更新**：「可更新」与「Agents」视图顶部批量入口（≥2 个可更新出现），只更新当前视图内的
  工具；原生弹窗风险确认后逐个串行执行，结果行聚合每项 from → to，失败者保持原版本可单独重试。
- **Agent 缺失态**：名录 Agent 的家目录配置还在但命令行程序不在时，条目保留在清单并标注
  「CLI 未找到」（登录态/MCP 挂载等配置事实照常展示，重装后自动恢复）；缺失条目不提供动作。

### 变更

- 确认弹窗全量切换为**原生 macOS 弹窗**（卸载 / 移到废纸篓 / 全部停止 / 全部更新），
  图标按场景区分（不可撤销=错误、可恢复/可逆=警告、批量更新=信息）；应用内自绘确认组件退役。

## [0.9.0] — 待发布

首个公开预发布版（1.0 候选）。

> **0.x 阶段免责**：0.9.x 为预发布，配置与数据格式（`~/Library/Application Support/run.noterm.desktop/` 下的
> projects / cli-cache / cli-user 等）在 0.x 期间**可能不兼容变更**。跨版本升级前建议备份该目录；
> 降级不保证可读新格式。1.0.0 起进入常规兼容承诺。

### 新增

- **项目域（本地服务控制面板）**：人话状态卡片（运行 / 启动中 / 已停止 / 无法启动）、启停 / 重启 / 批量启停、
  访问入口自动识别（日志学习 + 端口探测兜底，手动填写永不被覆盖）、崩溃自动重启（退避 + 连崩熔断）、
  实时体检（HTTP 探活、CPU 强度条带、进程树内存、逐进程明细）、动态时间线（操作归因到 GUI / API / MCP / 系统）、
  标签与搜索、系统通知、菜单栏托盘常驻。
- **工具域（CLI 工具 / Agent 管理）**：全盘扫描（npm / Homebrew / cargo / pipx / go / 独立安装），版本与可更新
  状态跟踪，一键更新 / 卸载（独立工具删除走废纸篓可撤销）；无注册表工具可绑定 git 仓库或自定义检查 / 升级命令；
  内置 Agent 名录自动识别（Claude Code、Codex、Gemini CLI、opencode 等约 20 个，含登录态与 MCP 挂载探测）；
  安装归因（谁装的，含 Agent 上报与事后取证）与项目↔工具互相索引。
- **AI Agent 接口（第一人格）**：本地 HTTP API + WebSocket（仅 127.0.0.1、令牌走自定义 header、拒绝跨站请求）
  与 MCP server（`noterm-mcp` 瘦客户端，11 个工具：list / create / update / start / stop / restart / status / logs / url / cli_list / cli_report_install）。
  noterm-mcp 随 dmg 分发并由应用启动时自动安装到稳定路径（`~/Library/Application Support/run.noterm.desktop/bin/noterm-mcp`，跨应用更新不变），设置页提供各 Agent 的接入片段。
- **设置独立窗口**（⌘,）：语言（中 / 英，跨窗口即时跟随）、默认终端、MCP 接入信息与各 Agent 配置片段。
- 清单键盘操作（方向键 / ⌘A / Enter，Finder 多选惯例）、右键菜单、卡片 / 列表双视图、深浅双主题、
  自适应辅助功能（降低透明度 / 减弱动态效果）。

### 工程与安全

- 版本检查通道 npm 优先（2026-10-13）：名录 Agent（含 standalone / brew / curl 安装形态）的「最新版查询」
  改走 npm registry（匿名、不受 GitHub API 限流、可用 `NOTERM_NPM_REGISTRY` 换镜像），GitHub releases/tags
  退为无 npm 包工具（go install 等）的兜底；版本历史时间线保留，逐版 release 摘要移除。
- ad-hoc 签名分发（无 Apple Developer ID，首次打开见 README 的 Gatekeeper 说明）；本地构建不受影响。
- 版本发版纪律：单一权威源（workspace `Cargo.toml`）+ CI「tag 与版本一致性」门禁，杜绝 tag 与应用版本漂移
  导致的幽灵更新。
- 测试体系：单测（Vitest / cargo test）、Playwright e2e（截图基准 + parity / 约定契约）随 CI 运行。
- 扫描不再枚举其它 App 的数据区目录（`~/Library/Application Support`、`~/Library/Containers`、
  `~/Library/Group Containers` 之下）——macOS 15+ 的「App 数据」隐私门控会对这类读取逐次弹窗
  （Laravel Herd 案例）；宿主 App 集成的 CLI 因此不进清单，`~/Library/pnpm` 等正常 CLI 目录不受影响。
- 失败归因与命令错误码化：引擎状态携带结构化 `fail_reason`（端口占用 / 缺依赖 / 命令不存在 /
  路径问题 / 权限 / 连崩放弃等封闭集合），命令层错误带机器码——界面文案全部随界面语言渲染，
  根治英文界面下的中英混排；HTTP/MCP 的 Agent 人话口径不变。
- 项目详情与添加 / 编辑弹窗按 detail-optimization / add-edit-project 原型改造：详情页双栏卡片
  （左：运行 / 配置（命令与备注行内编辑、重启策略下拉）/ 动态时间线，右：访问体检 / 资源——
  探活分段条、60 秒曲线、内存按进程、进程树折叠；动态归左栏而非原型通栏），页头合成
  「运行 × 可达」状态胶囊、访问入口升为主链接、动作主按钮随状态切换（可访问→打开 /
  无响应→重启 / 停止→启动）；弹窗字段重排（路径起点 + 命令快捷片 + 访问方式分段 +
  「更多选项」折叠 + 环境变量行编辑器——敏感值打码、.env 整段粘贴导入）。
- 详情二轮裁定（同日）：Info/Logs 页签与 Reveal/编辑收进 TitleBar（⋯ 菜单补 Reveal），
  页头动作行只留对象级动作（停止居重启前）；路径中段截断（~ 缩写 + 末段项目名完整）；
  Resources 卡 CPU/内存双行大数字 + 各自 60 秒曲线（CPU 带峰值点）；配置行内编辑统一
  （手型、无编辑图标、点击值=编辑、复制走显式按钮）；自动重启下拉带箭头；访问方式
  补齐 No UI 第三档（`no_ui` 字段全链路：引擎不学习/不探测访问入口、卡片与详情不出
  「打开」，auto 档保留已学 url 的 `url_auto` 跟踪语义）；弹窗未激活输入底色降一档。
- 详情三轮收尾（同日）：值行交互语言统一（复制 / 编辑两类同款 hover 药丸与尾部符号，
  可编辑药丸几何=输入框几何、文本位置三态连续；复制按钮垂直居中）；TitleBar 页签复用
  SegGroup（滑块动效与全部分段控件同语言）；动作主按钮补图标文字间距
  （「打开」图标维持 ExternalLink——Globe 与设置的语言图标冲突，试验后回退）；
  「崩溃自动重启」简化为「自动重启」；顺带修复日志过滤器 SegGroup 漏导入
  （静默空渲染）。
- UI 全表面审计（14 屏截图 + DOM 实测，浅色 / 深色）：修复深色模式聚焦输入白底
  （`bg-white`/`#fff` 全部收进新 `--nt-field-focus` token——深色下纯白底会把近白
  文字洗成隐形；e2e 新增深色语义色契约锁住回归）；活动卡日期 / 时间随界面语言
  （原先写死 zh-CN）；弹窗「更多选项」在无标签无环境变量时错误展开；var 基 token 的
  /alpha 修饰符（color-mix 破坏 macOS 13 兼容）与硬编码 rgba 全部换语义变量；
  行内编辑边框对齐 hairline 0.5px 规范；详情行 / 卡壳样式抽成 `.drow`/`.dcard`
  组件类去重；移除无引用的 DetailLiveRail；设计文档（UI-RULES / AGENTS.md）与
  详情页新模型同步（fgrid 归工具域、Finder 两域统一收 ⋯、主按钮状态演进留痕）。
- 详情反馈语言改版（2026-10-12 用户裁定）：**值行一键复制退役，复制改鼠标框选**——
  可编辑药丸与一键复制两类 hover 无法统一兼容，`CopyValue` 组件与尾部复制图标删除，
  详情面（项目 / 工具）开放 `select-text` 框选 + 全局统一弱化蓝选区；值行 hover 底只剩
  「可编辑预告」一种（命令 / 备注）；右栏「常用指令」行保留点击框选复制（显式动作）。
  卡头下不再压分隔线（对齐原型 `.ch+.row` 规则，Configuration/Runtime/Resources 头部
  浮起）；动态卡时间改 24 小时制并加回归测试（en 语言 12 小时制 PM 后缀溢出 38px
  时间列、与来源徽章重叠）。
- 详情行内编辑收口（同日裁定）：**命令行内编辑退役**（与路径同口径——重定义字段
  改错打断启动，走弹窗改），行内快捷修改只剩备注（即点即编）与自动重启（下拉）；
  自动重启与设置页终端下拉对齐**系统设置风格**（用户基准图定案，`.nt-select` 两处
  共用）：常态无框、双箭头坐右侧灰药丸、hover 整体灰底、打开系统菜单且不出蓝色
  焦点环；环境变量空态不再出「添加变量」链接（值行不放动作，编辑走卡头入口进
  弹窗）；访问体检卡说明区整块落下一行、超长折行（不截断）。
- npx 缓存形态的工具补齐更新动作（`npx -y <pkg>@latest` 刷新缓存，扫描自动取最新缓存目录）——
  此前能检测出新版本但没有更新按钮；卸载仍不提供（缓存清理归 `npm cache clean` 管）。

[0.9.0]: https://github.com/getnoterm/noterm/releases/tag/v0.9.0
