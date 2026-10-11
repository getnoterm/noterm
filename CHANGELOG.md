# Changelog

本文件记录 NoTerm 的对外可见变更。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [SemVer](https://semver.org/lang/zh-CN/)。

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
- npx 缓存形态的工具补齐更新动作（`npx -y <pkg>@latest` 刷新缓存，扫描自动取最新缓存目录）——
  此前能检测出新版本但没有更新按钮；卸载仍不提供（缓存清理归 `npm cache clean` 管）。

[0.9.0]: https://github.com/getnoterm/noterm/releases/tag/v0.9.0
