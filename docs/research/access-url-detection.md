# 访问入口自动识别：准确率评估与手动兜底边界（Phase 3 技术预研）

> 依据开发规划 Phase 3 范围第 5 条："识别准确率上限评估文档，明确哪些项目类型必须走手动兜底"。
> 结论先行：**常见本地 dev 服务器（Vite / Next / Uvicorn / Flask / Rails / CRA / Astro / Django / python http.server）
> 的启动行都包含一行本机 URL，通用模式可覆盖；必须走手动兜底的是"不打印 URL 的服务"与"非 HTTP 服务"。**

## 一、识别方案（已实现于 `crates/noterm-engine/src/url_detect.rs`）

不做逐框架的模板匹配，而是**通用模式 + 行级启发式**：

1. **主机白名单**：只认 `localhost` / `127.0.0.1` / `0.0.0.0` / `[::1]`（浏览器语义等价，统一归一化为 `localhost`）；
2. **行级提示词优先**：`local / listening / running on / available / serving / ready / started / address`
   命中的行优先采用（框架宣布"本机入口"的惯用输出）；
3. **干扰行排除**：`inspect / debugger / devtools / docs / hmr`（Node inspector、文档服务等假阳性）；
4. **双流扫描**：stdout 与 stderr 都喂识别器（Uvicorn / Flask 的地址行打在 stderr）。

## 二、框架覆盖矩阵（实测输出格式）

| 框架 | 典型启动行 | 是否可识别 |
|---|---|---|
| Vite | `➜  Local:   http://localhost:5173/` | ✅（提示词 Local） |
| Next.js (dev) | `- Local: http://localhost:3000` | ✅ |
| Create React App | `Local: http://localhost:3000` | ✅ |
| Uvicorn (FastAPI) | `Uvicorn running on http://0.0.0.0:8000`（stderr） | ✅（归一化 0.0.0.0） |
| Flask | ` * Running on http://127.0.0.1:5000`（stderr） | ✅ |
| Rails | `* Listening on http://127.0.0.1:3000` | ✅ |
| Astro | `┃ Local    http://localhost:4321/` | ✅ |
| Django | `Starting development server at http://127.0.0.1:8000/` | ✅ |
| python http.server | `Serving HTTP on 0.0.0.0 port 8123 (http://0.0.0.0:8123/)` | ✅ |
| npm run dev 透传 | 子框架输出原样透传 | ✅（跟随子框架） |
| Node `--inspect` | `Debugger listening on ws://127.0.0.1:9229` | 🚫 排除（ws 协议 + 排除词） |
| 本地文档服务 | `docs at http://localhost:9999/docs` | 🚫 排除（排除词 docs） |

## 三、必须走手动兜底的类型（边界）

1. **不打印 URL 的服务**：如 `node server.js` 自写监听、老版本框架——无 URL 行可解析；
2. **非 HTTP 服务**：数据库（Postgres 5432）、Redis（6379）、消息队列等——它们监听端口但没有"访问入口 URL"语义；
3. **自定义端口/域名重写**：通过反代或 hosts 别名访问的场景（`myapp.local`）——主机不在白名单，且属于用户意图而非程序输出；
4. **容器/远程端口映射**：`docker run -p 8080:80` 的输出不含宿主机 URL（Phase 5 模板识别再议）。

以上场景的兜底 UX 已就位：详情页"端口 —"处提供"未识别到？手动填写访问入口"引导，
手动填写一次后 `url_auto=false` 永久生效，自动识别永不覆盖（集成测试断言）。

## 四、准确率预估与验证方式

- 对"打印 URL 的主流 dev 服务器"（上表 ✅ 项）：预期 **≈100%**——模式是精确子串匹配而非模糊推断，
  误报被白名单 + 排除词 + 提示词三层约束；
- 规划验收"测试项目集 ≥80% 自动识别"：只要测试集主流框架占比过半即可达成；
- **已知局限**（记录为 Phase 5 候选）：
  - 端口冲突自动漂移（Vite 5173→5174）在 `url_auto=true` 时会跟踪更新（已支持），但两次启动之间无通知；
  - 纯端口无 URL 的输出（老版 python http.server 的 `Serving HTTP on 0.0.0.0 port 8123` 无括号形式）
    依赖 lsof 级端口检测兜底——**未在本期实现**，列为 Phase 3 后续增量；
  - 慢启动服务（首次输出在数秒后）：URL 识别跟随日志流，无固定延迟问题。

## 五、工程细节备忘

- 学习结果 `url_auto=true` 随停止/增删改惰性落盘（`Engine::stop` 尾部 `persist()`），
  崩溃丢失的 URL 下次启动重新学到，无需额外可靠性机制；
- `ConfigEvent` 三路广播：Tauri `service-config` 事件（GUI）、WS `service-config` 消息（Agent）、HTTP 轮询（兜底）；
- 集成测试用 perl 模拟服务输出（python3 CLT 冷启动慢导致竞态，见进度记录踩坑）。
