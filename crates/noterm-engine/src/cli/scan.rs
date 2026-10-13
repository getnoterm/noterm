//! CLI 清单扫描：PATH 发现、来源归因、版本补齐、安装时间与取证证据接线。
//!（最近使用时间已移除——Spotlight 探测在多数机器拿不到数据，不足以支撑展示）
//!
//! 清单的价值在「用户主动装了什么」，不是机器上全部可执行文件的倒出——
//! 降噪三层（2026-09-21 用户反馈"几百个包换谁谁懵逼"后确立）：
//! 1. 系统目录（/usr/bin、/bin 等）与运行时/SDK 目录（SDKMAN、rustup、
//!    pyenv、mise/volta 垫片、flutter、Android SDK…）不扫——后者是语言运行时
//!    的组成部分，一个 SDK 目录就带几百个二进制；
//! 2. Homebrew 只收 `installed_on_request` 的公式（读 INSTALL_RECEIPT.json，
//!    零子进程）——被依赖带进来的公式不进清单，brew 依赖树是噪音大头；
//! 3. npm/cargo/pnpm/bun 的全局 bin 与运行时自带二进制同目录或相邻：
//!    npm 只收全局清单命中的 bin（node/npm/corepack 及其借名 shim 滤掉），
//!    cargo 只收 `cargo install --list` 命中的（rustup shim 滤掉），
//!    pnpm/bun 按软链目标归因（`.pnpm` 虚拟存储 / `install/global` 目录）。
//!
//! 来源归因的证据强度（2026-09 定案"安装来源与版本来源解耦"后补全）：
//! 软链目标 > 包管理器清单 > 目录前缀。`~/.local/bin`、`/usr/local/bin` 这类
//! 公共下水道一律先看软链（pipx venv / pnpm store / bun global），看不出的
//! 才落 Standalone——目录前缀是最弱证据，不再当定论。
//!
//! PATH 之外还有一路：npx 缓存（`~/.npm/_npx`）——服务经 `npx pkg` 拉起时
//! 版本事实在缓存 package.json 里（npx 裸调用会一直用缓存不跟进新版，
//! npm/cli#700），作为 npm 系第四类证据源独立收集；与 npm 全局清单同包时
//! 只留真全局一条（见 npx_cache_tools 的去重说明）。
//!
//! 版本两层获取：
//! 1. **包管理器元数据优先**（brew 链接 / npm 清单 / cargo list / pnpm 软链 /
//!    pipx metadata / go buildinfo，零或一次子进程）；
//! 2. 元数据缺位的工具（独立安装、brew 本体等）**用 `--version`/`-V` 探测**。
//!    探测曾在 2026-09-22 被整体禁用（jconsole 事故：GUI 启动器被拉起 +
//!    超时留孤儿），2026-09-23 owner 裁决恢复——"版本未知"让常用工具失去
//!    升级判断，后果比受控探测的风险大。事故的三个成因逐一加固为防护：
//!    GUI 误启动 → 探测子进程注入 headless（Java 系启动器直接抛异常不弹窗）；
//!    孤儿进程 → 2s 超时 + 进程组击杀（见 run_child：kill_on_drop 只够到
//!    直接子进程，包装脚本的孙进程靠 killpg 兜底）；危险面 → 只探无元数据条目
//!    （SDKMAN 等运行时目录本就整目录排除）。残余风险（对用户自放二进制
//!    执行 `--version`）经 owner 接受。

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::agent;
use super::attribution::{self, Evidence, HistoryHit, NpmLogHit};
use super::{AgentConfidence, Attribution, CliSource, CliTool};

/// 发现结果（事实，未做归因合并）
#[derive(Debug, Clone)]
pub struct RawTool {
    pub name: String,
    pub path: String,
    pub source: CliSource,
    pub package: Option<String>,
    /// 同包其余命令名（聚合时填充；主命令是 name，不在此列）
    pub bins: Option<Vec<String>>,
    pub version: Option<String>,
    /// birthtime（epoch ms）
    pub installed_at_ms: Option<u64>,
    /// 取证归因（None = 无证据）
    pub attribution: Option<Attribution>,
    /// curl|sh 归因推断的来源仓库（版本追踪通道；见 attribution.rs）
    pub repository: Option<String>,
    /// 归因捕获的安装命令原文（复制式升级建议用）
    pub install_cmd: Option<String>,
    /// Homebrew cask（Caskroom 软链认定；见 CliTool::cask）
    pub cask: bool,
    /// Agent 识别结论（detect 阶段填充：只认内置名录 Known；依赖嗅探已按
    /// 2026-09-29 裁定删除）
    pub agent_confidence: Option<AgentConfidence>,
    /// 独立安装工具的文件大小（字节；discover 的 fs metadata 顺手取）
    pub file_size: Option<u64>,
    /// 独立安装工具的代码签名（codesign 探测阶段填充；None = 不可判定/未探）
    pub code_signed: Option<bool>,
}

/// 系统目录前缀：这些目录里的二进制是操作系统的一部分，不属于"用户装的 CLI"
const SYSTEM_DIR_PREFIXES: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/System",
    "/Library/Apple",
];

/// 运行时/SDK 目录特征：这些目录里的二进制是语言运行时、版本管理器或
/// 开发 SDK 的组成部分（SDKMAN 的 java 工具族、rustup 工具链、flutter
/// 自带工具……一个目录就是上百个），不是用户主动安装的独立工具，整目录
/// 不收。npm 全局 bin 与 cargo bin 豁免——它们与运行时自带二进制同目录，
/// 由 discover 按包管理器元数据逐文件过滤。`.nvm` 也不在此列：nvm 的
/// node bin 目录就是 npm 全局 bin，走同样的元数据过滤。
const RUNTIME_DIR_PATTERNS: &[&str] = &[
    "/.sdkman/",
    "/.rustup/",
    "/.pyenv/",
    "/.rbenv/",
    "/.rvm/",
    "/.jenv/",
    "/.gvm/",
    "/.volta/",
    "/.nodenv/",
    "/.asdf/",
    "/.local/share/mise/",
    "/.ghcup/",
    "/.opam/",
    // 整个 ~/.cache（XDG_CACHE_HOME 语义）：缓存里不会有用户装的 CLI——
    // corepack 的 node-gyp-bin、各家包管理器的内部缓存都住这里，还会与
    // 真实来源（npx 缓存等）产生重复条目（2026-09-23 owner 裁定整目录排除）
    "/.cache/",
    "/flutter/bin",
    "/platform-tools",
    "/Android/sdk",
    "/android-sdk",
    "/Library/Developer/",
    "/Library/Java/",
    "/Applications/",
    // Laravel Herd 托管的 PHP 工具链（~/Library/Application Support/Herd/bin）：
    // app 自管的运行时组成部分（2026-09-23 owner 裁定整目录排除）
    "/Application Support/Herd/",
];

/// 项目本地依赖目录特征：`npm install`/虚拟环境落在**具体项目里**的 bin
/// （node_modules/.bin 的 playwright、.venv/bin 的工具……），不是用户装的
/// 全局 CLI——归属项目域（待规划），全局清单不收
const PROJECT_DEP_DIR_PATTERNS: &[&str] = &["/node_modules/", "/.venv/", "/venv/"];

fn is_project_dep_dir(dir: &str) -> bool {
    PROJECT_DEP_DIR_PATTERNS.iter().any(|p| dir.contains(p))
}

/// 其它 App 的数据区目录：`$HOME/Library/Application Support/`、
/// `$HOME/Library/Containers/`、`$HOME/Library/Group Containers/` 之下
/// 即命中（纯词法前缀判断，无 fs 访问；Path::starts_with 按组件比较，
/// `/Users/x` 骗不过 `/Users/x-y` 的前缀）。注意**不能一刀切整个
/// `~/Library`**——pnpm 默认 PNPM_HOME 是 `~/Library/pnpm`，正常 CLI 目录。
fn is_other_app_data_dir(dir: &Path, home: &Path) -> bool {
    [
        "Library/Application Support",
        "Library/Containers",
        "Library/Group Containers",
    ]
    .iter()
    .any(|rel| dir.starts_with(home.join(rel)))
}

/// 目录是否落在运行时/SDK 特征里（目录级豁免 npm/cargo 全局 bin）
fn is_runtime_dir(dir: &str, npm_bin_dir: Option<&Path>, cargo_bin: &Path) -> bool {
    if npm_bin_dir.is_some_and(|p| p == Path::new(dir)) || Path::new(dir) == cargo_bin {
        return false;
    }
    RUNTIME_DIR_PATTERNS.iter().any(|p| dir.contains(p))
}

/// 身份键：`{来源}:{包名或规范名}:{bin 名}`。独立二进制无包名时用所在目录
/// 防同名撞车。不用绝对路径——nvm 切 Node 大版本后 bin 路径整体迁移，
/// 路径键会让人工标注全部失联（真机实测确认）。
pub fn identity_key(source: CliSource, package: Option<&str>, name: &str, path: &str) -> String {
    match package {
        Some(p) => format!("{}:{}:{}", source.tag(), p, name),
        None if matches!(source, CliSource::Standalone | CliSource::Unknown) => {
            let dir = Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            format!("{}:{}:{}", source.tag(), name, dir)
        }
        None => format!("{}:{}:{}", source.tag(), name, name),
    }
}

/// Agent 上报的待认领存根键（扫描找到真身时按 name+package 收编）
pub fn stub_key(name: &str, package: Option<&str>) -> String {
    format!("pending:{}:{}", name, package.unwrap_or(""))
}

/// 一次完整扫描：发现 → 元数据补齐 → 时间戳 → 取证归因 → Agent 识别 →
/// 独立工具取证（签名）。全程只读文件系统与本机子进程，无网络。
/// `signed_known`：已有签名结论且**文件大小未变**的身份键 → 字节大小
/// （引擎侧传入，跳过重探——codesign 是子进程不值得每轮全量重跑；独立
/// 工具自升级换二进制后大小变化即失效重探，旧结论对不上新二进制）。
pub async fn full_scan(
    shell_path: &str,
    signed_known: &std::collections::HashMap<String, u64>,
) -> HashMap<String, CliTool> {
    let home = std::env::var("HOME").unwrap_or_default();
    let cargo_bin = std::env::var("CARGO_HOME")
        .map(|h| PathBuf::from(h).join("bin"))
        .unwrap_or_else(|_| PathBuf::from(&home).join(".cargo/bin"));

    // 元数据清单的子进程阶段（包管理器 CLI；失败降级为 None/空表）
    let npm_root = npm_global_root(shell_path).await;
    let npm_bin_dir = npm_root.as_deref().and_then(npm_bin_dir_of);
    let cargo_map = cargo_installed_map(shell_path).await;

    // PATH 遍历 + npm 全局清单 + npx 缓存：同步 fs 大读（PATH 目录逐条
    // metadata/read_link、npm 全局根逐包读 package.json、_npx 逐 hash 读
    // 清单），与下方 buildinfo/取证同纪律——打包进一个 spawn_blocking，
    // 别占共享 runtime 线程；panic 时 fallback 无损
    let shell = shell_path.to_string();
    let home_scan = home.clone();
    let (raw, npx_extra, npm_map, cargo_map) = tokio::task::spawn_blocking(move || {
        // npm 全局清单先收集：npx 缓存收集要拿它对"真全局已认领的包名"去重
        let npm_map = read_npm_global_map(npm_root.as_deref().unwrap_or(Path::new("")));
        let raw = discover(
            &shell,
            npm_bin_dir.as_deref(),
            &npm_map,
            &cargo_bin,
            &cargo_map,
            &home_scan,
        );
        (
            raw,
            npx_cache_tools(&home_scan, &npm_map),
            npm_map,
            cargo_map,
        )
    })
    .await
    .unwrap_or_else(|_| (Vec::new(), Vec::new(), HashMap::new(), HashMap::new()));
    // PATH 之外的第四路：npx 缓存（服务经 npx 拉起的版本事实源）
    let mut raw = raw;
    raw.extend(npx_extra);
    // 元数据补齐：npm/cargo 的包名与版本对到 bin 上
    for t in &mut raw {
        match t.source {
            CliSource::Npm => {
                if let Some(entry) = npm_map.get(&t.name) {
                    t.package = Some(entry.package.clone());
                    if t.version.is_none() {
                        t.version = Some(entry.version.clone());
                    }
                }
            }
            CliSource::Cargo => {
                if let Some((pkg, ver)) = cargo_map.get(&t.name) {
                    t.package = Some(pkg.clone());
                    if t.version.is_none() {
                        t.version = Some(ver.clone());
                    }
                }
            }
            _ => {}
        }
    }

    // Go 工具：`go version -m` 读内嵌 module/版本（比 --version 探测准，
    // 且 module path 直接接上 GitHost 版本追踪）
    enrich_go_tools(&mut raw, shell_path).await;

    // buildinfo 仓库补齐（同步大读 60MB 级二进制，放 spawn_blocking；
    // 只送路径进出——清单本体不进闭包，panic 时 fallback 无损）
    {
        let targets: Vec<usize> = raw
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.repository.is_none()
                    && matches!(t.source, CliSource::Standalone | CliSource::Unknown)
                    && !t.path.is_empty()
            })
            .map(|(i, _)| i)
            .collect();
        let paths: Vec<String> = targets.iter().map(|&i| raw[i].path.clone()).collect();
        let n = paths.len();
        let repos = tokio::task::spawn_blocking(move || {
            paths
                .iter()
                .map(|p| read_go_buildinfo_module(p).and_then(|m| go_module_repo(&m)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_else(|_| vec![None; n]);
        for (i, repo) in targets.into_iter().zip(repos) {
            if let Some(url) = repo {
                raw[i].repository = Some(url);
            }
        }
    }

    // 取证归因（同步 fs 大读——history 可达数十 MB、npm 日志至多 200 份，
    // 放 spawn_blocking 别占共享 runtime 线程）
    let (history, npm_logs) = tokio::task::spawn_blocking(move || {
        let history = history_hits(&home);
        let logs = npm_log_hits(&home);
        (history, logs)
    })
    .await
    .unwrap_or_else(|_| (Vec::new(), Vec::new()));
    for t in &mut raw {
        t.attribution = forensics(t, &history, &npm_logs);
    }
    // curl|sh 脚本安装的仓库归因：命令不点名目标 bin，靠"仓库尾段含 bin 名 +
    // birthtime 时间窗"配对（保守：只给还没有任何归因的独立/未知工具补）
    for t in &mut raw {
        if t.attribution.is_none()
            && matches!(t.source, CliSource::Standalone | CliSource::Unknown)
            && let Some(hit) = history.iter().find(|h| script_matches_tool(h, t))
        {
            t.attribution = Some(attribution::merge(
                Attribution::unknown(),
                Evidence::History {
                    command: hit.command.clone(),
                    at_ms: hit.at_ms,
                },
            ));
            t.repository = hit.script_repo.clone();
            t.install_cmd = Some(hit.command.clone());
        }
    }

    // 按包聚合：多 bin 的 formula/包（ffmpeg → ffmpeg/ffprobe/…）合并为一条，
    // 其余命令名挂 bins——逐 bin 枚举会把清单撑爆（真机 136 条的根因之一）
    let mut raw = aggregate_packages(raw);

    // 版本探测：元数据缺位的工具（独立安装、brew 本体等）跑 `--version`/`-V`
    //（三重防护见 probe_version）；有元数据的（brew/npm/cargo）不探测。
    // 每轮扫描都重探——这类工具的版本只能来自探测，重扫即保鲜
    probe_missing_versions(&mut raw, shell_path).await;

    // Agent 识别（纯函数，见 agent.rs）：只认内置名录（Known）；人工层
    // kind 在快照合并时终局覆盖，不经过这里（依赖嗅探已按 2026-09-29
    // 裁定删除）。名录同时携带经核实的官方仓库（known_repo，2026-10-05）：
    // standalone 安装的 Agent 借此自动获得版本检查来源（写自动层
    // repository，人工层 repo_url 终局覆盖）——不覆盖安装脚本取证来的
    // 仓库（机器证据比产品名录更贴近这台机器的事实）
    for t in &mut raw {
        t.agent_confidence = agent::detect(&t.name, t.package.as_deref());
        if t.repository.is_none() {
            t.repository = agent::known_repo(&t.name, t.package.as_deref()).map(String::from);
        }
    }

    // 独立安装工具的代码签名（仅无包管理器元数据者；已有结论的身份键
    // 不重探——signed_known 由引擎侧传入）
    probe_standalone_signatures(&mut raw, signed_known).await;

    raw.into_iter()
        .map(|t| {
            let key = identity_key(t.source, t.package.as_deref(), &t.name, &t.path);
            let attribution = t.attribution.clone().unwrap_or_else(Attribution::unknown);
            (
                key.clone(),
                CliTool {
                    key,
                    name: t.name,
                    path: t.path,
                    source: t.source,
                    package: t.package,
                    bins: t.bins,
                    version: t.version,
                    latest: None,
                    checked_at_ms: None,
                    repository: t.repository,
                    install_cmd: t.install_cmd,
                    cask: t.cask,
                    installed_at_ms: t.installed_at_ms,
                    agent_confidence: t.agent_confidence,
                    file_size: t.file_size,
                    code_signed: t.code_signed,
                    // Agent 元数据（login_state/mcp_servers）不在这里产出：
                    // 管线尾部由 agent_meta::enrich 回填（run_cli_scan 调用）
                    login_state: None,
                    mcp_servers: None,
                    description: None,
                    license: None,
                    // 版本历史（server 查询产物）与 used_by（dep_index 挂载）
                    // 同样不在扫描产出：前者保旧、后者由 run_cli_scan 的
                    // dep_index 接线挂到 fresh 上
                    version_history: None,
                    used_by: None,
                    // 缺失标记只在 apply_scan 的缺失支路写入（0.9.1 ④）：
                    // 管线产物是"盘上事实"，恒为常态
                    cli_missing: false,
                    attribution,
                },
            )
        })
        .collect()
}

/// 脚本安装命中与工具的配对：仓库尾段包含 bin 名（tapd-cli ← tapd），
/// 且安装时间窗吻合（history_matches_birthtime 的同一容差）。名字过短的
/// （<2 字符）匹配太松，拒绝——宁可少归因不误归因。
fn script_matches_tool(hit: &HistoryHit, tool: &RawTool) -> bool {
    let Some(repo) = &hit.script_repo else {
        return false;
    };
    let Some((_, repo_id)) = super::parse_repo_url(repo) else {
        return false;
    };
    let last = repo_id.rsplit('/').next().unwrap_or("");
    tool.name.len() >= 2
        && last.to_lowercase().contains(&tool.name.to_lowercase())
        && attribution::history_matches_birthtime(hit.at_ms, tool.installed_at_ms)
}

/// PATH 目录扫描（同步、纯 fs）。同一名字多处出现时 PATH 顺序靠前者胜出。
/// npm_map/cargo_map 用于同目录的运行时自带二进制过滤（见模块头注释）；
/// map 拿不到（对应工具链不在/失败）时不按目录过滤，退回全收。
fn discover(
    path_env: &str,
    npm_bin_dir: Option<&Path>,
    npm_map: &HashMap<String, NpmGlobalEntry>,
    cargo_bin: &Path,
    cargo_map: &HashMap<String, (String, String)>,
    home: &str,
) -> Vec<RawTool> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in path_env.split(':').filter(|d| !d.is_empty()) {
        let dir_path = PathBuf::from(dir);
        let dir_str = dir;
        if SYSTEM_DIR_PREFIXES.iter().any(|p| dir_str.starts_with(p)) {
            continue;
        }
        // TCC「App 数据」门控（macOS 15+，26 上更激进）：宿主 App 把自家 bin
        // 塞进 ~/Library/{Application Support,Containers,Group Containers}/
        //（如 Laravel Herd 的 ~/Library/Application Support/Herd/bin 进了用户
        // PATH），逐目录 read_dir 枚举会在这些目录上触发「"NoTerm"想访问其他
        // App 的数据」系统弹窗——每次启动一遍（2026-10-09 dogfood 实录），隐私
        // 面也说不过去。命中即整目录跳过（read_dir 之前，无任何 fs 访问）：
        // 宿主 App 集成的 CLI 不进清单——它们是宿主的运行时组成部分，与
        // RUNTIME_DIR_PATTERNS 的 Herd 条目同理，这里把同类宿主一网打尽
        if is_other_app_data_dir(&dir_path, Path::new(home)) {
            continue;
        }
        if is_runtime_dir(dir_str, npm_bin_dir, cargo_bin) || is_project_dep_dir(dir_str) {
            continue;
        }
        // npm 全局 bin：与 node 自带二进制（node/npm/npx）同目录，
        // 按全局清单过滤——清单命中的才是 `npm i -g` 装的
        let is_npm_bin = npm_bin_dir.is_some_and(|p| p == Path::new(dir_str))
            || dir_str.contains("/.nvm/versions/node/");
        let is_cargo_bin = Path::new(dir_str) == cargo_bin;
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !seen.insert(format!("{dir}/{name}")) {
                continue;
            }
            let full = entry.path();
            let Ok(meta) = std::fs::metadata(&full) else {
                continue;
            };
            if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
            let installed_at_ms = meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let path_str = full.to_string_lossy().to_string();

            // 软链目标解析一次，三处消费：brew Cellar、pnpm/bun 虚拟存储、pipx venv
            //（链接目标自带包名与版本线索，比目录前缀强一个量级）
            let link_target = std::fs::read_link(&full).ok().map(|link| {
                let resolved = if link.is_absolute() {
                    link
                } else {
                    dir_path.join(link)
                };
                resolved.to_string_lossy().to_string()
            });

            // brew：符号链接指向 Cellar，链接目标自带 formula 与版本；
            // 依赖带进来的公式（installed_on_request=false）不进清单
            if let Some(resolved) = &link_target
                && let Some((formula, version)) = parse_cellar_path(resolved)
            {
                if brew_explicitly_installed(resolved) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Homebrew,
                        package: Some(formula),
                        bins: None,
                        version: Some(version),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            // brew cask：符号链接指向 Caskroom（`brew install --cask`）。
            // cask 不参与 formula 依赖树（恒为用户显式动作），全收、无需回执；
            // 版本查询走 cask API、升级命令带 --cask（cask 标记驱动）
            if let Some(resolved) = &link_target
                && let Some((token, version)) = parse_caskroom_path(resolved)
            {
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Homebrew,
                    package: Some(token),
                    bins: None,
                    version: Some(version),
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: true,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // pnpm 全局 bin：软链指向 global/.pnpm/<pkg>@<ver>/…（垫片可落在
            // PNPM_HOME 之外的 PATH 目录，按目标归因而非目录猜）
            if let Some(resolved) = &link_target
                && let Some((pkg, ver)) = parse_pnpm_link(resolved)
            {
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Pnpm,
                    package: Some(pkg),
                    bins: None,
                    version: Some(ver),
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // bun 全局 bin：软链指向 install/global/node_modules/<pkg>/…
            if let Some(resolved) = &link_target
                && let Some(pkg) = parse_bun_link(resolved)
            {
                // 包目录里的 package.json：读版本（依赖嗅探已删除）
                let version = bun_package_meta(resolved);
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Bun,
                    package: Some(pkg),
                    bins: None,
                    version,
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // pipx：软链指向 pipx venv（默认 ~/.local/bin，但 PIPX_BIN_DIR 可
            // 配到别处）；版本读 venv 里的 pipx_metadata.json
            if let Some(resolved) = &link_target
                && let Some(venv_dir) = pipx_venv_dir(resolved)
            {
                let (pkg, ver) = pipx_venv_meta(&venv_dir);
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Pipx,
                    package: pkg,
                    bins: None,
                    version: ver,
                    installed_at_ms,
                    attribution: None,
                    repository: None,
                    install_cmd: None,
                    cask: false,
                    agent_confidence: None,
                    file_size: None,
                    code_signed: None,
                });
                continue;
            }

            // cargo bin 里的 rustup shim（rustc/rustup/cargo 等工具链本体）
            // 不是用户 `cargo install` 装的：只收 install 清单命中的
            if is_cargo_bin && !cargo_map.is_empty() {
                if let Some((pkg, ver)) = cargo_map.get(&name) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Cargo,
                        package: Some(pkg.clone()),
                        bins: None,
                        version: Some(ver.clone()),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            // npm 全局 bin：清单命中才收（node/npm/npx/corepack 不在清单里）
            if is_npm_bin && !npm_map.is_empty() {
                if let Some(entry) = npm_map.get(&name) {
                    out.push(RawTool {
                        name: name.clone(),
                        path: path_str,
                        source: CliSource::Npm,
                        package: Some(entry.package.clone()),
                        bins: None,
                        version: Some(entry.version.clone()),
                        installed_at_ms,
                        attribution: None,
                        repository: None,
                        install_cmd: None,
                        cask: false,
                        agent_confidence: None,
                        file_size: None,
                        code_signed: None,
                    });
                }
                continue;
            }

            let source = classify_dir(dir_str, npm_bin_dir, cargo_bin, home);
            // 独立安装（无包管理器元数据）顺手取文件大小——fs metadata 已在
            // 手上；代码签名是子进程，探测阶段统一跑
            let file_size = match source {
                CliSource::Standalone | CliSource::Unknown => Some(meta.len()),
                _ => None,
            };
            out.push(RawTool {
                name: name.clone(),
                path: path_str,
                source,
                package: None,
                bins: None,
                version: None,
                installed_at_ms,
                attribution: None,
                repository: None,
                install_cmd: None,
                cask: false,
                agent_confidence: None,
                file_size,
                code_signed: None,
            });
        }
    }
    out
}

/// Homebrew 安装回执判定：`installed_on_request=false` 是被其它公式依赖
/// 带进来的（brew 依赖树常上百个公式），不是用户敲 install 装的。
/// 回执缺失/字段缺失时保守收录——宁可多显不误删用户工具。
fn brew_explicitly_installed(resolved: &str) -> bool {
    let parts: Vec<&str> = resolved.split('/').collect();
    let Some(i) = parts.iter().position(|p| *p == "Cellar") else {
        return true;
    };
    if parts.len() < i + 3 {
        return true;
    }
    let receipt = format!("{}/INSTALL_RECEIPT.json", parts[..i + 3].join("/"));
    match std::fs::read_to_string(&receipt) {
        Ok(json) => serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| v["installed_on_request"].as_bool())
            .unwrap_or(true),
        Err(_) => true,
    }
}

/// `/opt/homebrew/Cellar/gh/2.97.0/bin/gh` → ("gh", "2.97.0")
fn parse_cellar_path(resolved: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = resolved.split('/').collect();
    let i = parts.iter().position(|p| *p == "Cellar")?;
    let formula = parts.get(i + 1)?;
    let version = parts.get(i + 2)?;
    if formula.is_empty() || version.is_empty() {
        return None;
    }
    Some((formula.to_string(), version.to_string()))
}

/// `/opt/homebrew/Caskroom/flutter/3.47.2/flutter/bin/flutter` → ("flutter", "3.47.2")。
/// cask 版本段可含逗号重打包序号（musescore 真例 `4.7.2.260525085,4.7.2`），
/// 取逗号前主段——与 cask API 的 version 字段同口径归一，比较才有意义。
fn parse_caskroom_path(resolved: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = resolved.split('/').collect();
    let i = parts.iter().position(|p| *p == "Caskroom")?;
    let token = parts.get(i + 1)?;
    let raw_version = parts.get(i + 2)?;
    if token.is_empty() || raw_version.is_empty() {
        return None;
    }
    let version = raw_version.split(',').next().unwrap_or(raw_version);
    Some((token.to_string(), version.to_string()))
}

/// pnpm 全局 bin 软链目标：
/// `~/Library/pnpm/global/5/.pnpm/<name>@<ver>/node_modules/<pkg>/…` → (包名, 版本)。
/// scoped 包在 .pnpm 目录名里编码为 `_@scope+pkg@ver`（v11 换全局目录位置也不
/// 影响——按 `.pnpm/<seg>@<ver>` 特征匹配，与具体层级无关）。
fn parse_pnpm_link(resolved: &str) -> Option<(String, String)> {
    let idx = resolved.find("/.pnpm/")? + "/.pnpm/".len();
    let seg = resolved[idx..].split('/').next()?;
    // 版本取最后一个 '@' 之后（包名可含 @，scoped 编码名也含 @）
    let at = seg.rfind('@')?;
    let (raw_name, ver) = seg.split_at(at);
    let ver = &ver[1..];
    if raw_name.is_empty() || ver.is_empty() || !ver.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let name = match raw_name.strip_prefix('_') {
        // `_@scope+pkg` → `@scope/pkg`
        Some(s) => s.replace('+', "/"),
        None => raw_name.to_string(),
    };
    Some((name, ver.to_string()))
}

/// bun 全局 bin 软链目标：`~/.bun/install/global/node_modules/<pkg>/…` → 包名。
/// scoped 包按 node_modules 惯例两段（@scope/pkg）。
fn parse_bun_link(resolved: &str) -> Option<String> {
    let marker = "/install/global/node_modules/";
    let idx = resolved.find(marker)? + marker.len();
    let segs: Vec<&str> = resolved[idx..].split('/').collect();
    let first = segs.first()?;
    if first.is_empty() {
        return None;
    }
    if first.starts_with('@') && segs.len() >= 2 {
        Some(format!("{}/{}", first, segs[1]))
    } else {
        Some((*first).to_string())
    }
}

/// bun 包目录（软链目标剥到包名层）里的 package.json：读本地版本
fn bun_package_meta(resolved: &str) -> Option<String> {
    let pkg = parse_bun_link(resolved)?;
    let marker = "/install/global/node_modules/";
    let idx = resolved.find(marker)?;
    let dir = Path::new(&resolved[..idx + marker.len()]).join(&pkg);
    read_package_json_meta(&dir)
}

/// `<dir>/package.json` 的版本字段。读失败/解析失败 = None；读到清单后
/// version 字段缺失同样只是版本未知（P2-7 的解耦语义保留：字段缺失与
/// 读失败是两回事，调用方按 None 保旧）
fn read_package_json_meta(dir: &Path) -> Option<String> {
    let json = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&json).ok()?;
    v["version"].as_str().map(str::to_string)
}

/// pipx venv 软链目标 → venv 目录（`…/pipx/venvs/<name>` 整段）
fn pipx_venv_dir(resolved: &str) -> Option<String> {
    let marker = "/pipx/venvs/";
    let idx = resolved.find(marker)? + marker.len();
    let venv = resolved[idx..].split('/').next()?;
    if venv.is_empty() {
        return None;
    }
    Some(format!("{}/{}", &resolved[..idx - 1], venv))
}

/// venv 的 pipx_metadata.json：(main_package 名, 版本)。
/// 旧版 pipx 无此文件时返回 (None, None)——来源身份仍然成立（软链指向 venv），
/// 只是包名/版本缺位。
fn pipx_venv_meta(venv_dir: &str) -> (Option<String>, Option<String>) {
    let Ok(json) = std::fs::read_to_string(format!("{venv_dir}/pipx_metadata.json")) else {
        return (None, None);
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
        return (None, None);
    };
    let main = &v["main_package"];
    (
        main["package"].as_str().map(str::to_string),
        main["package_version"].as_str().map(str::to_string),
    )
}

/// `go version -m <bin>` 输出的主模块行：
/// `mod\tgithub.com/o/r\tv1.2.3\th1:…`（字段 tab 分隔，首列是键）→ (module, 版本)。
/// Go 1.13+ 的二进制都内嵌 buildinfo——`go install` 装的工具版本与仓库
/// 一次子进程全拿到（含 module path → GitHost 版本追踪）。
fn parse_go_version_m(text: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 && parts[0] == "mod" {
            let version = parts[2].trim_start_matches('v');
            if !parts[1].is_empty() && !version.is_empty() {
                return Some((parts[1].to_string(), version.to_string()));
            }
        }
    }
    None
}

/// go module path → 仓库 URL（剥 `/vN` 主版本后缀）。只认 git 托管域名：
/// `golang.org/x/…` 这类 vanity 路径不是 git 服务器，ls-remote 查不到，
/// 回推出去只会制造永远"未检查"的假希望——不硬猜。内网 GitLab
/// （`gitlab.` 前缀任意 host，如 gitlab.alibaba-inc.com）是真 git 服务，
/// 但仓库根段数不定（嵌套 group）——按最常见形态截前两段（group/project），
/// 截错只是 ls-remote 落空（None），无副作用。
fn go_module_repo(module: &str) -> Option<String> {
    let mut m = module;
    if let Some((head, tail)) = m.rsplit_once('/')
        && let Some(digits) = tail.strip_prefix('v')
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        m = head;
    }
    let mut segs: Vec<&str> = m.split('/').collect();
    let host = *segs.first()?;
    let known = matches!(
        host,
        "github.com" | "cnb.cool" | "gitlab.com" | "gitee.com" | "bitbucket.org" | "codeberg.org"
    );
    let internal_gitlab = host.starts_with("gitlab.");
    if !known && !internal_gitlab {
        return None;
    }
    // 内网 GitLab 嵌套 group 常见，module path 常带仓库内子目录
    //（gitlab.alibaba-inc.com/group/repo/server/cmd/pas 真例）——
    // 截到 host + 两段（group/project 是 GitLab 最常见仓库形态）
    if internal_gitlab {
        segs.truncate(3);
    }
    let url = format!("https://{}", segs.join("/"));
    super::parse_repo_url(&url).map(|_| url)
}

/// 纯 fs 读 Go 二进制内嵌的 buildinfo 主模块路径（不依赖 `go` 命令——
/// 用户机器常没装 go，Agent 装的 Go 工具又不在 ~/go/bin，`go version -m`
/// 通道两头都够不着；buildinfo 是链接器写进 rodata 的纯文本，直接找
/// magic 解析即可，零子进程）。
/// 流式分块扫描：magic 命中即停（通常在前几个块），全文件也不驻留内存
///（大 Go 工具可数十 MB，整读只为找一个 14 字节标记太奢侈）；块尾保留
/// 一个 magic 长度的重叠，跨块边界的命中不漏。
fn read_go_buildinfo_module(path: &str) -> Option<String> {
    use std::io::Read as _;
    const MAGIC: &[u8] = b"\xff Go buildinf:";
    let mut f = std::fs::File::open(path).ok()?;
    let mut chunk = vec![0u8; 64 * 1024];
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let n = f.read(&mut chunk).ok()?;
        if n == 0 {
            return None; // EOF 未命中
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(hit) = buf.windows(MAGIC.len()).position(|w| w == MAGIC) {
            // 命中后再补读至多 1KB（模块路径可能跨块尾；magic 后是二进制头
            // ——指针/flags 含 NUL，随后 `path\n<module>\nmod…`）
            let after = hit + MAGIC.len();
            while buf.len() < after + 1024 {
                let n = f.read(&mut chunk).ok()?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let window = &buf[after..(after + 1024).min(buf.len())];
            // 逐 token 找 "path"，其后第一个非空 token 即主模块路径
            let mut tokens = window
                .split(|&b| b == 0 || b == b'\n')
                .filter(|t| !t.is_empty());
            while let Some(tok) = tokens.next() {
                if tok == b"path" {
                    return tokens
                        .next()
                        .map(|t| String::from_utf8_lossy(t).trim().to_string())
                        .filter(|t| !t.is_empty());
                }
            }
            return None;
        }
        // 未命中：只留块尾重叠（magic 跨块时下一轮仍能对上），其余丢弃
        let keep = MAGIC.len() - 1;
        let split_at = buf.len().saturating_sub(keep);
        buf.drain(..split_at);
    }
}

/// Go 工具补齐：`go version -m` 读内嵌 module 与版本（有则免 `--version` 探测）
async fn enrich_go_tools(raw: &mut [RawTool], shell_path: &str) {
    let targets: Vec<usize> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| t.source == CliSource::Go && !t.path.is_empty())
        .map(|(i, _)| i)
        .collect();
    for i in targets {
        let path = raw[i].path.clone();
        let Some(out) = run_capture("go", &["version", "-m", &path], shell_path, 4).await else {
            continue;
        };
        if let Some((module, version)) = parse_go_version_m(&out) {
            // go install 的"包名"就是 module path（pkg.go.dev 的索引键）
            raw[i].package = Some(module.clone());
            if raw[i].version.is_none() {
                raw[i].version = Some(version);
            }
            if raw[i].repository.is_none() {
                raw[i].repository = go_module_repo(&module);
            }
        }
    }
}

/// npx 缓存清单：`~/.npm/_npx/<hash>/package.json` 的 dependencies 声明该次
/// 调用的目标包，实际版本在 node_modules 里。同包多个 hash 目录（历史多次
/// npx 拉过不同版本）取最新目录。这些不在 PATH 上——npx 裸调用永远用缓存
/// 那份（npm/cli#700），所以"当前版本"的事实就在缓存 package.json 里。
/// `npm_map`（npm 全局清单，本轮先于 npx 收集）用于去重：包名已被 npm 全局
/// 认领的缓存条目不收（真全局与 npx 缓存同包并存时只留真全局一条——
/// 2026-09-28 真机：mysql-mcp-server 双身份重复；scoped 名精确全等才算同包）。
fn npx_cache_tools(home: &str, npm_map: &HashMap<String, NpmGlobalEntry>) -> Vec<RawTool> {
    let global_packages: std::collections::HashSet<&str> =
        npm_map.values().map(|e| e.package.as_str()).collect();
    let root = PathBuf::from(format!("{home}/.npm/_npx"));
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    // hash 目录按修改时间倒序：同包取最新缓存
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_dir() {
                return None;
            }
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    dirs.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime));

    let mut seen_pkg = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (_, dir) in dirs {
        let Ok(spec) = std::fs::read_to_string(dir.join("package.json")) else {
            continue;
        };
        let Ok(spec_v) = serde_json::from_str::<serde_json::Value>(&spec) else {
            continue;
        };
        let Some(deps) = spec_v["dependencies"].as_object() else {
            continue;
        };
        let installed_at_ms = std::fs::metadata(&dir)
            .ok()
            .and_then(|m| m.created().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let node_modules = dir.join("node_modules");
        for pkg in deps.keys() {
            // npm 全局已认领同包：缓存条目是同一份安装的另一重身份，不收
            //（包名精确全等，scoped 名整体比对；npx 独有包不受影响）
            if global_packages.contains(pkg.as_str()) {
                continue;
            }
            if !seen_pkg.insert(pkg.clone()) {
                continue;
            }
            // scoped 包两段目录：node_modules/@scope/pkg
            let pkg_dir = if let Some(rest) = pkg.strip_prefix('@') {
                rest.split_once('/').map_or_else(
                    || node_modules.join(pkg),
                    |(scope, name)| node_modules.join(scope).join(name),
                )
            } else {
                node_modules.join(pkg)
            };
            npx_collect_package(
                pkg,
                &pkg_dir,
                &node_modules.join(".bin"),
                installed_at_ms,
                &mut out,
            );
        }
    }
    out
}

/// npx 缓存里的单个包 → RawTool（主命令选与包名同名的 bin，其余挂 bins）
fn npx_collect_package(
    pkg: &str,
    pkg_dir: &Path,
    bin_dir: &Path,
    installed_at_ms: Option<u64>,
    out: &mut Vec<RawTool>,
) {
    let Ok(json) = std::fs::read_to_string(pkg_dir.join("package.json")) else {
        return;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
        return;
    };
    let (Some(name), Some(version)) = (
        v["name"].as_str().map(str::to_string),
        v["version"].as_str().map(str::to_string),
    ) else {
        return;
    };
    let base = pkg.rsplit('/').next().unwrap_or(pkg).to_string();
    let mut bins: Vec<String> = Vec::new();
    match &v["bin"] {
        serde_json::Value::String(_) => bins.push(base.clone()),
        serde_json::Value::Object(map) => {
            bins.extend(map.keys().cloned());
        }
        _ => {}
    }
    if bins.is_empty() {
        bins.push(base.clone());
    }
    bins.sort();
    let primary = bins
        .iter()
        .find(|b| **b == base)
        .cloned()
        .unwrap_or_else(|| bins.remove(0));
    let path = {
        let shim = bin_dir.join(&primary);
        if shim.exists() {
            shim.to_string_lossy().to_string()
        } else {
            pkg_dir.to_string_lossy().to_string()
        }
    };
    let others: Vec<String> = bins.into_iter().filter(|b| *b != primary).collect();
    out.push(RawTool {
        name: primary,
        path,
        source: CliSource::Npx,
        package: Some(name),
        bins: if others.is_empty() {
            None
        } else {
            Some(others)
        },
        version: Some(version),
        installed_at_ms,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    });
}

fn classify_dir(dir: &str, npm_bin_dir: Option<&Path>, cargo_bin: &Path, home: &str) -> CliSource {
    if Some(Path::new(dir)) == npm_bin_dir {
        return CliSource::Npm;
    }
    if Path::new(dir) == cargo_bin {
        return CliSource::Cargo;
    }
    if dir == format!("{home}/go/bin") {
        return CliSource::Go;
    }
    // 注意：`~/.local/bin` 刻意**不**映射 Pipx——它是公共下水道（Go 装的、
    // 手动下载的、pipx 装的都在里面），pipx 身份由软链目标判定
    //（discover 里的 pipx_venv_dir 分支），看不出的落 Standalone。
    // `/usr/local/bin` 同理不映射 Homebrew——真 brew 条目是 Cellar 软链
    //（已被更前面的链接解析捕获），剩下的恰恰是 curl 直装的独立工具
    // npm 全局 bin 的路径特征（npm root -g 失败时的兜底）
    if dir.contains("/.nvm/versions/node/") || dir.contains("/lib/node_modules/.bin/") {
        return CliSource::Npm;
    }
    if dir.contains("/Cellar/")
        || dir.starts_with("/opt/homebrew/")
        || dir.starts_with("/usr/local/Cellar")
    {
        return CliSource::Homebrew;
    }
    CliSource::Standalone
}

/// npm 全局根：`npm root -g`（唯一子进程）。失败 → None（npm bin 目录的
/// 清单过滤退回全收兜底）。
async fn npm_global_root(shell_path: &str) -> Option<PathBuf> {
    run_capture("npm", &["root", "-g"], shell_path, 8)
        .await
        .map(|root| PathBuf::from(root.trim()))
}

/// npm 全局 bin 目录（root 剥两层：`<prefix>/lib/node_modules` → `<prefix>/bin`）
fn npm_bin_dir_of(root: &Path) -> Option<PathBuf> {
    root.ancestors().nth(2).map(|prefix| prefix.join("bin"))
}

/// npm 全局清单条目（`read_npm_global_map` 的值；bin 名 → 包身份）
#[derive(Debug, Clone)]
pub(crate) struct NpmGlobalEntry {
    pub package: String,
    pub version: String,
}

/// npm 全局清单（纯 fs 读 `<npm root -g>` 下的 package.json，比解析
/// `npm ls` 输出稳，且拿到 bin 名 ↔ 包名映射）。返回 bin 名 → 包条目。
fn read_npm_global_map(root: &Path) -> HashMap<String, NpmGlobalEntry> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return map;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }
        if file_name.starts_with('@') {
            // scoped 包：@scope/pkg 两层目录
            if let Ok(scoped) = std::fs::read_dir(&dir) {
                for sub in scoped.flatten() {
                    collect_npm_package(&sub.path(), &mut map);
                }
            }
        } else {
            collect_npm_package(&dir, &mut map);
        }
    }
    map
}

fn collect_npm_package(dir: &Path, map: &mut HashMap<String, NpmGlobalEntry>) {
    let Ok(json) = std::fs::read_to_string(dir.join("package.json")) else {
        return;
    };
    let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&json) else {
        return;
    };
    let name = pkg["name"].as_str().map(str::to_string);
    let version = pkg["version"].as_str().map(str::to_string);
    let (Some(name), Some(version)) = (name, version) else {
        return;
    };
    // Node 发行版自带 npm/corepack（corepack 还借名提供 yarn/pnpm shim）：
    // 环境组成部分不是用户装的，不进清单。用户 `npm i -g yarn` 装的
    // name 是 "yarn"，不受影响。
    if name == "npm" || name == "corepack" {
        return;
    }
    let mut push_bin = |bin: &str| {
        let bin = bin.trim();
        if !bin.is_empty() {
            map.insert(
                bin.to_string(),
                NpmGlobalEntry {
                    package: name.clone(),
                    version: version.clone(),
                },
            );
        }
    };
    match &pkg["bin"] {
        serde_json::Value::String(_bin) => {
            // bin 为路径字符串时，bin 名是包名去 scope
            let plain = name.rsplit('/').next().unwrap_or(&name).to_string();
            push_bin(&plain);
        }
        serde_json::Value::Object(bins) => {
            for bin in bins.keys() {
                push_bin(bin);
            }
        }
        _ => {}
    }
}

/// `cargo install --list`：`tauri-cli v2.11.0:` + 缩进行是 bin 名。
/// 返回 bin 名 → (crate 名, 版本)。
async fn cargo_installed_map(shell_path: &str) -> HashMap<String, (String, String)> {
    let Some(output) = run_capture("cargo", &["install", "--list"], shell_path, 10).await else {
        return HashMap::new();
    };
    parse_cargo_install(&output)
}

fn parse_cargo_install(text: &str) -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    let mut current: Option<(String, String)> = None;
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            let bin = line.trim();
            if let Some((name, version)) = &current
                && !bin.is_empty()
            {
                map.insert(bin.to_string(), (name.clone(), version.clone()));
            }
        } else {
            current = None;
            // "tauri-cli v2.11.0:"
            let Some(rest) = line.trim().strip_suffix(':') else {
                continue;
            };
            if let Some((name, ver)) = rest.split_once(" v") {
                current = Some((name.to_string(), ver.to_string()));
            }
        }
    }
    map
}

/// 交互历史里的安装命令（zsh 优先，bash 兜底；纯本地解析）。
/// 大历史（可达数十 MB）直接把 lossy Cow 借给解析器，不再 to_string
/// 复制一份——解析只产安装命中，原始文本不驻留。
fn history_hits(home: &str) -> Vec<HistoryHit> {
    for candidate in [".zsh_history", ".bash_history"] {
        let path = format!("{home}/{candidate}");
        if let Ok(bytes) = std::fs::read(&path) {
            return attribution::parse_history(&String::from_utf8_lossy(&bytes));
        }
    }
    Vec::new()
}

/// npm 调试日志取证：`~/.npm/_logs/` 近 90 天的日志里找全局安装 argv
fn npm_log_hits(home: &str) -> Vec<NpmLogHit> {
    let dir = format!("{home}/.npm/_logs");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() - 90 * 24 * 3600)
        .unwrap_or(0);
    let mut hits = Vec::new();
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .collect();
    files.sort_by_key(|e| {
        std::cmp::Reverse(e.metadata().map(|m| m.modified().ok()).unwrap_or(None))
    });
    for entry in files.into_iter().take(200) {
        let filename = entry.file_name().to_string_lossy().to_string();
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = modified.duration_since(std::time::UNIX_EPOCH) else {
            continue;
        };
        if age.as_secs() < cutoff {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            for mut hit in attribution::parse_npm_log(&text) {
                hit.at_ms = attribution::npm_log_filename_ms(&filename);
                hits.push(hit);
            }
        }
    }
    hits
}

/// 单工具取证：历史命中优先；npm 日志仅在历史缺席时作证
fn forensics(
    tool: &RawTool,
    history: &[HistoryHit],
    npm_logs: &[NpmLogHit],
) -> Option<Attribution> {
    let matches_target = |target: &str| {
        tool.package.as_deref() == Some(target)
            || tool.name == target
            || tool
                .package
                .as_deref()
                .is_some_and(|p| p.rsplit('/').next() == Some(target))
    };
    for hit in history {
        if matches_target(&hit.target)
            && attribution::history_matches_birthtime(hit.at_ms, tool.installed_at_ms)
        {
            return Some(attribution::merge(
                Attribution::unknown(),
                Evidence::History {
                    command: hit.command.clone(),
                    at_ms: hit.at_ms,
                },
            ));
        }
    }
    for hit in npm_logs {
        if matches_target(&hit.target) {
            return Some(attribution::merge(
                Attribution::unknown(),
                Evidence::NpmLog { at_ms: hit.at_ms },
            ));
        }
    }
    None
}

/// 按包聚合：同 (source, package) 的多 bin 合并为一条（ffmpeg/ffprobe/… → 一张卡）。
/// 主命令选取：与包名同名者优先（ffmpeg 包 → ffmpeg），否则 PATH 顺序首个
/// （ripgrep 包 → rg）；身份键基于主命令，与聚合前该 bin 自己的键一致，
/// 已有人工标注不失联。事实合并：安装时间取最早（首次落盘）、最近使用取
/// 最新（包的任何命令被用都算在用）、归因取首个有证据者。单 bin 与无包名
/// （独立二进制）原样通过。
fn aggregate_packages(raw: Vec<RawTool>) -> Vec<RawTool> {
    use std::collections::{HashMap, HashSet};

    let mut groups: HashMap<(CliSource, String), Vec<usize>> = HashMap::new();
    for (i, t) in raw.iter().enumerate() {
        if let Some(pkg) = &t.package {
            groups.entry((t.source, pkg.clone())).or_default().push(i);
        }
    }

    struct Merge {
        bins: Vec<String>,
        installed_at_ms: Option<u64>,
        attribution: Option<Attribution>,
    }
    let mut merges: HashMap<usize, Merge> = HashMap::new();
    let mut absorbed: HashSet<usize> = HashSet::new();
    for members in groups.values() {
        if members.len() < 2 {
            continue;
        }
        let pkg = raw[members[0]].package.clone().unwrap_or_default();
        let base = pkg.rsplit('/').next().unwrap_or(&pkg);
        let lead = *members
            .iter()
            .find(|&&j| raw[j].name == base)
            .unwrap_or(&members[0]);
        let mut m = Merge {
            bins: Vec::new(),
            installed_at_ms: None,
            attribution: None,
        };
        for &j in members {
            if j == lead {
                continue;
            }
            absorbed.insert(j);
            m.bins.push(raw[j].name.clone());
            m.installed_at_ms = min_opt(m.installed_at_ms, raw[j].installed_at_ms);
            if m.attribution.is_none() {
                m.attribution = raw[j].attribution.clone();
            }
        }
        merges.insert(lead, m);
    }

    let mut out = Vec::with_capacity(raw.len() - absorbed.len());
    for (i, mut t) in raw.into_iter().enumerate() {
        if absorbed.contains(&i) {
            continue;
        }
        if let Some(mut m) = merges.remove(&i) {
            m.bins.sort();
            t.installed_at_ms = min_opt(t.installed_at_ms, m.installed_at_ms);
            if t.attribution.is_none() {
                t.attribution = m.attribution;
            }
            t.bins = Some(m.bins);
        }
        out.push(t);
    }
    out
}

fn min_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

/// 版本探测：--version 输出解析（点分数字优先，无点不硬猜）
#[test]
fn parse_version_line_prefers_dotted_token() {
    assert_eq!(
        parse_version_line("dsh version 1.2.3 (build 88)\n").as_deref(),
        Some("1.2.3")
    );
    assert_eq!(
        parse_version_line("tapd-cli v2.0.1\n").as_deref(),
        Some("2.0.1")
    );
    assert_eq!(
        parse_version_line("Homebrew 4.5.6\n").as_deref(),
        Some("4.5.6")
    );
    assert_eq!(parse_version_line("level 2\n"), None);
    assert_eq!(parse_version_line(""), None);
}

/// 自检命令输出的最新版提取：tapd-cli 多行真例（首行是 Current）必须取
/// Latest 行，而不是把当前版本当最新版（真机踩过）
#[test]
fn parse_latest_version_prefers_keyword_then_max() {
    let tapd =
        "Current: 1.9.6\nLatest : 1.14.0\n\n⚠️  有新版本可用，运行 `tapd-cli self update` 升级\n";
    assert_eq!(parse_latest_version(tapd).as_deref(), Some("1.14.0"));
    // 关键词行（英文大小写不敏感）
    assert_eq!(
        parse_latest_version("tool 1.0.0\nLATEST: 3.2.1\n").as_deref(),
        Some("3.2.1")
    );
    // 无关键词：全输出最大者即最新版
    assert_eq!(
        parse_latest_version("Current: 1.9.6\nNew: 1.14.0\n").as_deref(),
        Some("1.14.0")
    );
    // 箭头升级行（dws upgrade --check 真例缩样）：箭头后的版本号即答案，
    // 即便发布说明正文提到更高的 beta 号（箭头信号优先于取最大值）
    let dws = "  检查更新...\n\n  新版本可用:  v1.0.60 → v1.0.62\n  发布日期:    2026-09-16\n  更新内容:\n    • This stable release promotes the sealed v1.0.62-beta.8 baseline.\n\n  运行 dws upgrade 进行升级\n";
    assert_eq!(parse_latest_version(dws).as_deref(), Some("1.0.62"));
    // 已是最新时的输出：关键词行给出 latest==current（状态判"已是最新"）
    assert_eq!(
        parse_latest_version("已是最新版本 v1.0.62\n").as_deref(),
        Some("1.0.62")
    );
    // 单行输出照常
    assert_eq!(parse_latest_version("2.5.0\n").as_deref(), Some("2.5.0"));
    // 解析不出 → None
    assert_eq!(parse_latest_version("all good\n"), None);
}

/// codesign 输出解析（fixtures 真实形态）
#[test]
fn parse_codesign_output_matrix() {
    // 系统签名（证书链）：Authority= 行存在 → true
    let signed = "Executable=/bin/ls\nIdentifier=com.apple.ls\nFormat=Mach-O thin (arm64)\n\
                  CodeDirectory v=20400 size=582 flags=0x0(none)\n\
                  Authority=Software Signing\n\
                  Authority=Apple Code Signing Certification Authority\n\
                  Authority=Apple Root CA\n";
    assert_eq!(parse_codesign_output(signed), Some(true));
    // Developer ID 签名（第三方工具的常态）
    let dev_id = "Executable=/usr/local/bin/tool\nIdentifier=dev.tool\n\
                  Authority=Developer ID Application: Acme Inc. (ABCD1234)\n\
                  Authority=Developer ID Certification Authority\n";
    assert_eq!(parse_codesign_output(dev_id), Some(true));
    // 未签名（Mach-O）：确定性否定 → false
    assert_eq!(
        parse_codesign_output("tool: code object is not signed at all\n"),
        Some(false)
    );
    // ad-hoc 签名（curl|sh 装的工具常见）：无可验证身份 → false
    assert_eq!(
        parse_codesign_output("Executable=/x/dws\nIdentifier=dws\nSignature=adhoc\n"),
        Some(false)
    );
    // 其余异常形态 → None（不可判定，不渲染）
    assert_eq!(
        parse_codesign_output("codesign: some unexpected error\n"),
        None
    );
    assert_eq!(parse_codesign_output(""), None);
}

/// 签名探测的真机行为（macOS 上 /bin/ls 恒为系统签名；脚本不是 Mach-O）
#[tokio::test]
async fn probe_code_signature_on_real_files() {
    // 系统二进制：带证书链 → Some(true)
    assert_eq!(
        probe_code_signature("/bin/ls", PROBE_TIMEOUT).await,
        Some(true)
    );
    // 非 Mach-O（脚本）→ None（不可判定）
    let dir = std::env::temp_dir().join(format!("nt-cli-sign-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("tool.sh");
    std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
    assert_eq!(
        probe_code_signature(script.to_string_lossy().as_ref(), PROBE_TIMEOUT).await,
        None,
        "脚本不是 Mach-O，签名不可判定"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mach-O 魔数判定：64 位/32 位/fat、大小端两种序都认；非二进制不认
#[test]
fn macho_magic_detection() {
    let dir = std::env::temp_dir().join(format!("nt-cli-macho-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mk = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().to_string()
    };
    // 0xFEEDFACF / 0xFEEDFACE（be）、0xCFFAEDFE（le 的 64 位）、fat（CAFE BABE）
    assert!(is_macho_file(&mk(
        "m64",
        &[0xCF, 0xFA, 0xED, 0xFE, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "m64be",
        &[0xFE, 0xED, 0xFA, 0xCF, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "m32",
        &[0xCE, 0xFA, 0xED, 0xFE, 0, 0, 0, 1]
    )));
    assert!(is_macho_file(&mk(
        "fat",
        &[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 2]
    )));
    assert!(!is_macho_file(&mk("script", b"#!/bin/sh\n")));
    assert!(!is_macho_file(&mk("empty", b"")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn probe_version_falls_back_times_out_and_guards_headless() {
    let dir = std::env::temp_dir().join(format!("nt-cli-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mk = |name: &str, body: &str| {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p.to_string_lossy().to_string()
    };
    // --version 正常路径
    let ok = mk(
        "ok-tool",
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"dsh version 1.2.3\"; exit 0; fi\nexit 1\n",
    );
    assert_eq!(
        probe_version(&ok, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("1.2.3")
    );
    // --version 失败回退 -V
    let dash_v = mk(
        "v-tool",
        "#!/bin/sh\nif [ \"$1\" = \"-V\" ]; then echo \"tool v2.0.1\"; exit 0; fi\nexit 1\n",
    );
    assert_eq!(
        probe_version(&dash_v, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("2.0.1")
    );
    // 两个 flag 都失败 → None（不硬猜）
    let silent = mk("silent-tool", "#!/bin/sh\nexit 0\n");
    assert_eq!(
        probe_version(&silent, "/usr/bin:/bin", PROBE_TIMEOUT).await,
        None
    );
    // 挂起脚本 → 短超时杀掉返回 None
    let hangs = mk("hang-tool", "#!/bin/sh\nsleep 30\n");
    assert_eq!(probe_version(&hangs, "/usr/bin:/bin", 1).await, None);
    // headless 防护注入（Java 系 GUI 启动器的对症保险）：旁路文件取证
    let envlog = dir.join("envlog.txt");
    let envp = mk(
        "env-tool",
        &format!(
            "#!/bin/sh\nprintf \"%s\" \"$JAVA_TOOL_OPTIONS\" > {}\necho \"1.0.0\"\n",
            envlog.display()
        ),
    );
    assert_eq!(
        probe_version(&envp, "/usr/bin:/bin", PROBE_TIMEOUT)
            .await
            .as_deref(),
        Some("1.0.0")
    );
    let injected = std::fs::read_to_string(&envlog).unwrap_or_default();
    assert!(
        injected.contains("headless"),
        "JAVA_TOOL_OPTIONS 未注入：{injected:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 按包聚合：多 bin 合并为一条、主命令选包名同名者、事实按最早/最新合并
#[test]
fn aggregate_packages_merges_multibin() {
    let bin = |name: &str, installed: Option<u64>| RawTool {
        name: name.into(),
        path: format!("/opt/homebrew/bin/{name}"),
        source: CliSource::Homebrew,
        package: Some("ffmpeg".into()),
        bins: None,
        version: Some("8.1.1".into()),
        installed_at_ms: installed,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    };
    // PATH 顺序：ffprobe 先出现，但主命令应是同名包名的 ffmpeg
    let raw = vec![
        bin("ffprobe", Some(5_000)),
        bin("ffmpeg", Some(9_000)),
        bin("ffplay", Some(5_000)),
    ];
    let mut out = aggregate_packages(raw);
    assert_eq!(out.len(), 1, "三条 bin 聚合为一条");
    let t = out.first_mut().unwrap();
    assert_eq!(t.name, "ffmpeg", "与包名同名的 bin 当主命令");
    assert_eq!(
        t.bins.as_deref(),
        Some(&["ffplay".to_string(), "ffprobe".to_string()][..]),
        "其余命令入 bins（字母序），不含主命令"
    );
    assert_eq!(t.installed_at_ms, Some(5_000), "安装时间取最早");
}

#[test]
fn aggregate_packages_keeps_single_and_unpackaged() {
    let mk = |name: &str, pkg: Option<&str>| RawTool {
        name: name.into(),
        path: format!("/bin/{name}"),
        source: CliSource::Standalone,
        package: pkg.map(str::to_string),
        bins: None,
        version: None,
        installed_at_ms: None,
        attribution: None,
        repository: None,
        install_cmd: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
    };
    // 包名与 bin 名不同（ripgrep→rg）：无同名 bin，PATH 首个当主命令
    let rg = mk("rg", Some("ripgrep"));
    let raw = vec![rg, mk("ripgrep-all", Some("ripgrep")), mk("dws", None)];
    let out = aggregate_packages(raw);
    assert_eq!(out.len(), 2);
    let pkg = out
        .iter()
        .find(|t| t.package.as_deref() == Some("ripgrep"))
        .unwrap();
    assert_eq!(pkg.name, "rg", "无同名 bin 时 PATH 首个当主命令");
    assert_eq!(pkg.bins.as_deref(), Some(&["ripgrep-all".to_string()][..]));
    let dws = out.iter().find(|t| t.package.is_none()).unwrap();
    assert_eq!(dws.name, "dws");
    assert_eq!(dws.bins, None, "独立二进制不聚合");
}

/// 对无版本元数据的工具批量探测 `--version`（有界并发；单条 2s 超时）
async fn probe_missing_versions(raw: &mut [RawTool], shell_path: &str) {
    let targets: Vec<(usize, String)> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| t.version.is_none() && !t.path.is_empty())
        .map(|(i, t)| (i, t.path.clone()))
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for (i, path) in targets {
        let sp = shell_path.to_string();
        set.spawn(async move { (i, probe_version(&path, &sp, PROBE_TIMEOUT).await) });
        // 有界并发：探测的是任意二进制，不能无上限同时起
        while set.len() >= PROBE_CONCURRENCY {
            if let Some(Ok((i, v))) = set.join_next().await
                && let Some(v) = v
            {
                raw[i].version = Some(v);
            }
        }
    }
    while let Some(Ok((i, v))) = set.join_next().await
        && let Some(v) = v
    {
        raw[i].version = Some(v);
    }
}

/// 单条超时；测试用更短值。引擎侧升级后即时回填也复用
pub(crate) const PROBE_TIMEOUT: u64 = 2;
const PROBE_CONCURRENCY: usize = 8;

/// 独立安装工具（无包管理器元数据）的代码签名补齐：只探 Standalone/Unknown
/// 且无包名的条目；`signed_known`（身份键 → 字节大小）里**大小一致**的跳过
/// 重探——codesign 是子进程不值得每轮全量重跑；但独立工具自升级换二进制后
/// 大小变了，旧签名结论对不上新二进制，必须重探（大小在同轮 discover 的
/// fs metadata 里天然可得，零额外开销）。旧条目无大小（升级前的缓存）时
/// 无法证不变，重探一次后快照里就有大小了，后续轮次恢复快路径。
/// 有界并发同 [`probe_missing_versions`]。
async fn probe_standalone_signatures(
    raw: &mut [RawTool],
    signed_known: &std::collections::HashMap<String, u64>,
) {
    let targets: Vec<(usize, String)> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            matches!(t.source, CliSource::Standalone | CliSource::Unknown)
                && t.package.is_none()
                && !t.path.is_empty()
                && t.code_signed.is_none()
                && !t.file_size.is_some_and(|size| {
                    signed_known.get(&identity_key(t.source, None, &t.name, &t.path)) == Some(&size)
                })
        })
        .map(|(i, t)| (i, t.path.clone()))
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut set = tokio::task::JoinSet::new();
    for (i, path) in targets {
        set.spawn(async move { (i, probe_code_signature(&path, PROBE_TIMEOUT).await) });
        while set.len() >= PROBE_CONCURRENCY {
            if let Some(Ok((i, v))) = set.join_next().await
                && let Some(v) = v
            {
                raw[i].code_signed = Some(v);
            }
        }
    }
    while let Some(Ok((i, v))) = set.join_next().await
        && let Some(v) = v
    {
        raw[i].code_signed = Some(v);
    }
}

/// 查询可执行文件的代码签名：`codesign -dv --verbose=2`（只读查询，与
/// `--version` 探测不同类、无 GUI 副作用；防护模式照套——run_child 的
/// 2s 超时 + kill_on_drop + 进程组击杀 + stdin null）。
/// 非 Mach-O（脚本等）/命令缺席/超时 → None（不可判定，UI 不渲染）；
/// 输出含 `Authority=` → Some(true)（带证书链的签名）；未签名/ad-hoc →
/// Some(false)——ad-hoc 没有可验证身份，按未签名呈现。
pub(crate) async fn probe_code_signature(path: &str, timeout_secs: u64) -> Option<bool> {
    if !is_macho_file(path) {
        return None;
    }
    let mut cmd = tokio::process::Command::new("codesign");
    cmd.args(["-dv", "--verbose=2", path]);
    match run_child(cmd, timeout_secs).await {
        ChildRun::Done(out) => {
            // codesign 的 -dv 信息走 stderr；合并两路一起解析
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            parse_codesign_output(&text)
        }
        // 超时/起不来（codesign 缺席的系统）：不可判定
        ChildRun::Timeout | ChildRun::SpawnFailed(_) => None,
    }
}

/// `codesign -dv --verbose=2` 输出解析（fixtures 单测见下）：
/// - 含 `Authority=` → Some(true)；
/// - "code object is not signed at all" / `Signature=adhoc` → Some(false)；
/// - 其余异常形态 → None（不可判定）。
pub(crate) fn parse_codesign_output(text: &str) -> Option<bool> {
    if text.contains("Authority=") {
        return Some(true);
    }
    if text.contains("code object is not signed at all") || text.contains("Signature=adhoc") {
        return Some(false);
    }
    None
}

/// Mach-O 魔数判定（含 fat/通用二进制；大小端两种字节序都收）。
/// 签名查询只对真实 Mach-O 有意义，脚本/数据文件直接判不可判定。
fn is_macho_file(path: &str) -> bool {
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(
        u32::from_be_bytes(magic),
        0xFEED_FACE | 0xFEED_FACF | 0xCAFE_BABE | 0xCEFA_EDFE | 0xCFFA_EDFE | 0xBEBA_FECA
    )
}

/// 子进程跑完后的输出（stdout/stderr 原始字节 + 退出状态）
pub(crate) struct ChildOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub success: bool,
    pub code: Option<i32>,
}

/// [`run_child`] 的三种结局：正常结束 / 超时（已整组击杀）/ 起不来
pub(crate) enum ChildRun {
    Done(ChildOutput),
    Timeout,
    /// 启动或回收失败，携带人话原因
    SpawnFailed(String),
}

/// 跑一个子进程到结束并抓输出（CLI 域子进程的统一收口）。jconsole 事故
/// 的完整教训：`kill_on_drop` 只对**直接子进程**发 SIGKILL，包装脚本
/// （`#!/bin/sh` 垫片）与包管理器拉起的孙进程要靠进程组击杀兜底——
/// 这里统一 `process_group(0)` 独立成组（与服务域 launch 同构），超时时
/// `killpg(SIGKILL)` 清整组，不留孤儿。
pub(crate) async fn run_child(mut cmd: tokio::process::Command, timeout_secs: u64) -> ChildRun {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        // 独立进程组（pgid == 子进程 pid）：超时才能一发 killpg 清整组，
        // 不会误伤引擎自己所在的组
        .process_group(0);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ChildRun::SpawnFailed(format!("{e}")),
    };
    let pgid = child.id().unwrap_or_default();
    match tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(out)) => ChildRun::Done(ChildOutput {
            success: out.status.success(),
            code: out.status.code(),
            stdout: out.stdout,
            stderr: out.stderr,
        }),
        Ok(Err(e)) => ChildRun::SpawnFailed(format!("{e}")),
        Err(_) => {
            // 超时：wait_with_output 的 future 已被 drop（kill_on_drop 只能
            // 杀到直接子进程），孙进程必须 killpg 兜底清场
            // SAFETY: 仅调用 libc 的 killpg，参数为 spawn 返回的合法 pid
            let _ = unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
            ChildRun::Timeout
        }
    }
}

/// 与 [`run_child`] 同一套进程组纪律，但 stdout/stderr 逐块转发给 `on_chunk`
///（动作输出的实时尾巴；两路合并，块间顺序不保证与终端逐字节一致——尾巴
/// 视图够用），最终仍返回完整分路输出（错误尾行/版本解析用精确文本）。
/// 仅供动作路径（更新/卸载/自定义命令）；探测等高频路径继续用 [`run_child`]，
/// 不付读管线的复杂度。
/// 与 [`run_child`] 同一套进程组纪律，但 stdout/stderr 逐块转发给 `on_chunk`
///（动作输出的实时尾巴；两路合并投喂，块间顺序不保证与终端逐字节一致——
/// 尾巴视图够用），最终仍返回**分路**完整输出（错误尾行/版本解析用精确文本，
/// stderr 不能并进 stdout——spawn_cli_action 的错误路径读的就是 stderr）。
/// 仅供动作路径（更新/卸载/自定义命令）；探测等高频路径继续用 [`run_child`]，
/// 不付读管线的复杂度。
pub(crate) async fn run_child_streaming(
    mut cmd: tokio::process::Command,
    timeout_secs: u64,
    mut on_chunk: impl FnMut(Vec<u8>) + Send,
) -> ChildRun {
    use tokio::io::AsyncReadExt;
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ChildRun::SpawnFailed(format!("{e}")),
    };
    let pgid = child.id().unwrap_or_default();
    // 两路读端各自转发进 channel；(is_stderr, bytes) 保留分路，投喂合并视图。
    // 两任务退出（管道 EOF）后 channel 关闭，rx 感知收尽
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(bool, Vec<u8>)>();
    // stdout/stderr 类型不同（ChildStdout/ChildStderr），分别起读端任务
    let readers = [
        child.stdout.take().map(|mut pipe| {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((false, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        }),
        child.stderr.take().map(|mut pipe| {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send((true, buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        }),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    drop(tx); // 本地发送端退役，rx 才能在两读端结束后感知关闭

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    fn absorb(tag: bool, bytes: &[u8], out: &mut Vec<u8>, err: &mut Vec<u8>) {
        if tag {
            err.extend_from_slice(bytes);
        } else {
            out.extend_from_slice(bytes);
        }
    }
    let run = async {
        // loop-break-value 直接产出退出态：两条出路（管道读尽→等退出 /
        // 子进程先退）都必赋值一次，没有中间 Option 的死赋值
        let mut wait = std::pin::pin!(child.wait());
        let status = loop {
            tokio::select! {
                chunk = rx.recv() => match chunk {
                    Some((tag, bytes)) => {
                        on_chunk(bytes.clone());
                        absorb(tag, &bytes, &mut stdout, &mut stderr);
                    }
                    None => break wait.as_mut().await,
                },
                st = &mut wait => break st,
            }
        };
        // 子进程先退时管道里可能还有未收块——收到 channel 关闭为止
        // （两读端 EOF 退出 + tx 已 drop → recv 返回 None，天然收尽，无
        // try_recv 扫空漏块的时机竞态）。on_chunk 照常投喂：run future
        // 未完成，调用方仍在 await，不存在"已开始收尾"——留档与返回值
        // 共享同一份完整性（CI 翻车实录：小输出快退出的命令整块进 drain，
        // try_recv 版既不投喂留档也可能漏收返回值，2026-09-29 main CI）
        while let Some((tag, bytes)) = rx.recv().await {
            on_chunk(bytes.clone());
            absorb(tag, &bytes, &mut stdout, &mut stderr);
        }
        match status {
            Ok(st) => Some((st.success(), st.code())),
            Err(_) => None,
        }
    };

    match tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), run).await {
        Ok(Some((success, code))) => {
            for r in readers {
                let _ = r.await;
            }
            ChildRun::Done(ChildOutput {
                success,
                code,
                stdout,
                stderr,
            })
        }
        Ok(None) => ChildRun::SpawnFailed("等待子进程退出失败".into()),
        Err(_) => {
            // 超时：killpg 清整组，读端任务随管道 EOF 收尾（再补一刀 abort 兜底）
            // SAFETY: 仅调用 libc 的 killpg，参数为 spawn 返回的合法 pid
            let _ = unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
            for r in readers {
                r.abort();
            }
            ChildRun::Timeout
        }
    }
}

/// 探测单个二进制的版本：`--version` 失败再试 `-V`（clap 惯例）。
/// 三重防护：headless 注入（GUI 启动器直接异常而非弹窗）、超时 + 进程组
/// 击杀（[`run_child`]，不留孤儿）、stdin 关闭。
pub(crate) async fn probe_version(
    path: &str,
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    for flag in ["--version", "-V"] {
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg(flag)
            .env("PATH", shell_path)
            // jconsole 防护：Java 系 GUI 启动器在 headless 下抛异常退出，
            // 而不是拉起窗口
            .env("JAVA_TOOL_OPTIONS", "-Djava.awt.headless=true");
        match run_child(cmd, timeout_secs).await {
            ChildRun::Done(out) if out.success => {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(v) = parse_version_line(&text) {
                    return Some(v);
                }
            }
            // 超时/起不来：直接放弃（超时的进程已整组击杀，换 flag 重试无意义）
            ChildRun::Timeout | ChildRun::SpawnFailed(_) => return None,
            ChildRun::Done(_) => {}
        }
    }
    None
}

/// 抓单个二进制的帮助全文（手册面板直供原文，不解析不缓存）：`--help` →
/// `-h` → `help` 三通道，stdout+stderr 合并
///（GNU 系常把 help 打到 stderr），退出码不设门槛（git 风格 -h 退 129
/// 但输出有效）。防护同 probe_version（[`run_child`]：进程组击杀防孤儿）；
/// 超时放宽到 3s（help 生成偶发慢于版本打印）。给详情页"子命令"卡按需
/// 调用，不进扫描。
pub(crate) async fn capture_help(
    path: &str,
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    // 第三通道 `help` 子命令：不少工具只认它（老式/自研 CLI 不解析 flag）
    for flag in ["--help", "-h", "help"] {
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg(flag)
            .env("PATH", shell_path)
            .env("JAVA_TOOL_OPTIONS", "-Djava.awt.headless=true");
        let ChildRun::Done(out) = run_child(cmd, timeout_secs).await else {
            // 超时/起不来换下一个 flag（原语义；超时进程已整组击杀）
            continue;
        };
        let mut text = String::from_utf8_lossy(&out.stdout).to_string();
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        if text.lines().any(|l| l.contains("  ") || l.contains(": ")) {
            return Some(text);
        }
    }
    None
}

/// 行内的全部点分版本 token（`v1.0.60 → v1.0.62` → ["1.0.60", "1.0.62"]）
fn version_tokens(line: &str) -> Vec<String> {
    line.split_whitespace()
        .filter_map(|tok| {
            let t = tok.trim_start_matches('v');
            (t.split('.').count() > 1
                && t.chars().next().is_some_and(|c| c.is_ascii_digit())
                && t.len() <= 24)
                .then(|| t.to_string())
        })
        .collect()
}

/// 从**自检命令**输出取最新版本号。这类输出常是多行且第一行是当前版本
/// （tapd-cli：`Current: 1.9.6` / `Latest : 1.14.0`）——只看首行会把当前
/// 版本当成最新版（真机踩过）。三层策略：
/// 1. 含 latest/最新 关键词的行优先（该行的点分版本号即答案）；
/// 2. **箭头升级行**（`新版本可用: v1.0.60 → v1.0.62`，dws 真例）——箭头后
///    的版本号就是答案（取全行最后一个版本 token，关键词策略盖不过它时
///    它优先于取最大值：发布说明正文可能提到更高的 beta 号）；
/// 3. 无以上信号 → 取全输出所有点分版本号的**最大值**。解析不出 → None
///    （不硬猜）。
pub(crate) fn parse_latest_version(text: &str) -> Option<String> {
    let mut all: Vec<String> = Vec::new();
    let mut arrow: Option<String> = None;
    for line in text.lines() {
        let lower = line.to_lowercase();
        let keyword = lower.contains("latest") || line.contains("最新");
        let versions = version_tokens(line);
        if let (true, Some(first)) = (keyword, versions.first()) {
            return Some(first.clone());
        }
        if (line.contains('→') || line.contains("->")) && versions.len() >= 2 && arrow.is_none() {
            arrow = versions.last().cloned();
        }
        if let Some(v) = versions.first() {
            all.push(v.clone());
        }
    }
    arrow.or_else(|| {
        all.into_iter().reduce(|a, b| {
            if super::status::compare_version(&b, &a) == std::cmp::Ordering::Greater {
                b
            } else {
                a
            }
        })
    })
}

/// 从 `--version` 输出取版本 token：优先含点分数字的段
/// （"dsh version 1.2.3" → "1.2.3"；"tapd-cli v2.0.1" → "2.0.1"），
/// 找不到视为非版本输出（不硬猜）。server 的 githost 适配也用它从 git tag
/// 里提版本（"tapd-cli-v1.4.0" → "1.4.0"）。
pub fn parse_version_line(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    if first.is_empty() {
        return None;
    }
    for tok in first.split_whitespace() {
        let t = tok.trim_start_matches('v');
        let dotted =
            t.split('.').count() > 1 && t.chars().next().is_some_and(|c| c.is_ascii_digit());
        if dotted && t.len() <= 24 {
            return Some(t.to_string());
        }
    }
    None
}

/// 跑一个子进程抓 stdout（注入用户真实 PATH；失败/超时返回 None，绝不
/// 报错打断扫描）。进程组击杀与超时收口见 [`run_child`]。
async fn run_capture(
    program: &str,
    args: &[&str],
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).env("PATH", shell_path);
    match run_child(cmd, timeout_secs).await {
        ChildRun::Done(out) if out.success => {
            Some(String::from_utf8_lossy(&out.stdout).to_string())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_exec(dir: &Path, name: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = std::fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&p, perms).unwrap();
        }
        p.to_string_lossy().to_string()
    }

    #[test]
    fn discover_classifies_and_skips_system_dirs() {
        let dir = std::env::temp_dir().join(format!("nt-cli-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let brew = dir.join("brew"); // 伪 brew 前缀（路径含 Cellar 靠符号链接）
        let cellar = brew.join("Cellar/gh/2.97.0/bin");
        let bin = brew.join("bin");
        let cargo = dir.join("cargo-bin");
        let custom = dir.join("mybin");
        for d in [&cellar, &bin, &cargo, &custom] {
            std::fs::create_dir_all(d).unwrap();
        }
        // 显式安装回执：discover 只认 installed_on_request=true（或缺失）
        std::fs::write(
            brew.join("Cellar/gh/2.97.0/INSTALL_RECEIPT.json"),
            r#"{"installed_on_request":true,"installed_as_dependency":false}"#,
        )
        .unwrap();
        write_exec(&cellar, "gh");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../Cellar/gh/2.97.0/bin/gh", bin.join("gh")).unwrap();
        write_exec(&cargo, "cargo-tauri");
        write_exec(&custom, "mytool");

        let path_env = format!(
            "/usr/bin:{}:{}:{}",
            bin.display(),
            cargo.display(),
            custom.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            &cargo,
            &empty,
            "/nonexistent-home",
        );
        // /usr/bin 被排除（系统目录）；其余三个都在
        assert_eq!(raw.len(), 3);
        let gh = raw.iter().find(|t| t.name == "gh").unwrap();
        assert_eq!(gh.source, CliSource::Homebrew);
        assert_eq!(gh.package.as_deref(), Some("gh"));
        assert_eq!(gh.version.as_deref(), Some("2.97.0"));
        assert!(gh.installed_at_ms.is_some(), "birthtime 可得");
        let ct = raw.iter().find(|t| t.name == "cargo-tauri").unwrap();
        assert_eq!(ct.source, CliSource::Cargo);
        let mt = raw.iter().find(|t| t.name == "mytool").unwrap();
        assert_eq!(mt.source, CliSource::Standalone);
        assert_eq!(
            mt.version, None,
            "独立二进制无元数据 → 版本未知（不做子进程探测）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// brew 依赖树是清单噪音大头：依赖公式（installed_on_request=false）
    /// 必须滤掉；回执缺失时保守收录
    #[test]
    fn brew_dependency_formulae_filtered() {
        let dir = std::env::temp_dir().join(format!("nt-cli-brewdep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let brew = dir.join("brew");
        let cellar = brew.join("Cellar");
        let bin = brew.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (formula, on_request) in [("gh", "true"), ("pcre2", "false")] {
            let fdir = cellar.join(formula).join("1.0.0/bin");
            std::fs::create_dir_all(&fdir).unwrap();
            std::fs::write(
                cellar.join(formula).join("1.0.0/INSTALL_RECEIPT.json"),
                format!(r#"{{"installed_on_request":{on_request}}}"#),
            )
            .unwrap();
            write_exec(&fdir, formula);
            #[cfg(unix)]
            std::os::unix::fs::symlink(
                format!("../Cellar/{formula}/1.0.0/bin/{formula}"),
                bin.join(formula),
            )
            .unwrap();
        }
        // 无回执的公式（异常形状）→ 保守收录
        let legacy = cellar.join("old-tool/0.9.0/bin");
        std::fs::create_dir_all(&legacy).unwrap();
        write_exec(&legacy, "old-tool");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Cellar/old-tool/0.9.0/bin/old-tool",
            bin.join("old-tool"),
        )
        .unwrap();

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let names: Vec<&str> = raw.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["gh", "old-tool"],
            "依赖公式被滤，显式/无回执的保留"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// brew cask：Caskroom 软链全收（无依赖树）、带 cask 标记、
    /// 逗号重打包序号归一（musescore 真例形态）
    #[test]
    fn caskroom_links_attributed_with_cask_flag() {
        let dir = std::env::temp_dir().join(format!("nt-cli-cask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let flutter = dir.join("Caskroom/flutter/3.47.2/flutter/bin");
        let mscore = dir.join("Caskroom/musescore/4.7.2.260525085,4.7.2");
        let bin = dir.join("bin");
        for d in [&flutter, &mscore, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&flutter, "flutter");
        write_exec(&mscore, "mscore");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Caskroom/flutter/3.47.2/flutter/bin/flutter",
            bin.join("flutter"),
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../Caskroom/musescore/4.7.2.260525085,4.7.2/mscore",
            bin.join("mscore"),
        )
        .unwrap();

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(raw.len(), 2, "cask 无依赖树，全收");
        let fl = raw.iter().find(|t| t.name == "flutter").unwrap();
        assert_eq!(fl.source, CliSource::Homebrew);
        assert!(fl.cask);
        assert_eq!(fl.package.as_deref(), Some("flutter"));
        assert_eq!(fl.version.as_deref(), Some("3.47.2"));
        let ms = raw.iter().find(|t| t.name == "mscore").unwrap();
        assert!(ms.cask);
        assert_eq!(
            ms.version.as_deref(),
            Some("4.7.2.260525085"),
            "逗号重打包序号取主段"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SDK/运行时目录整目录不收（SDKMAN 一个 java 目录就是上百个二进制）；
    /// ~/.cache 整目录与 app 托管工具链（Herd）同理（真机噪音反馈裁定）
    #[test]
    fn runtime_dirs_skipped() {
        let dir = std::env::temp_dir().join(format!("nt-cli-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sdkman = dir.join(".sdkman/candidates/java/current/bin");
        let rustup = dir.join(".rustup/toolchains/stable/bin");
        let flutter = dir.join("flutter/bin");
        let cache = dir.join(".cache/node/corepack/v1/pnpm/11.18.0/dist/node-gyp-bin");
        let herd = dir.join("Library/Application Support/Herd/bin");
        let mine = dir.join("mybin");
        for d in [&sdkman, &rustup, &flutter, &cache, &herd, &mine] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&sdkman, "jconsole");
        write_exec(&rustup, "rustc");
        write_exec(&flutter, "dart");
        write_exec(&cache, "node-gyp");
        write_exec(&cache, "node-gyp.cmd");
        write_exec(&herd, "herd");
        write_exec(&mine, "mytool");

        let path_env = format!(
            "{}:{}:{}:{}:{}:{}",
            sdkman.display(),
            rustup.display(),
            flutter.display(),
            cache.display(),
            herd.display(),
            mine.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(raw.len(), 1, "只有用户自建目录的工具被收录");
        assert_eq!(raw[0].name, "mytool");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 其它 App 数据区前缀判定（纯词法）：Application Support / Containers /
    /// Group Containers 命中；~/Library/pnpm（PNPM_HOME）与 ~/.local/bin 必须
    /// 保留；home 前缀按组件比较，`/Users/x-y` 冒充不了 `/Users/x`
    #[test]
    fn is_other_app_data_dir_prefixes() {
        let home = Path::new("/Users/demo");
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Application Support/Herd/bin/"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Application Support/Coursier/bin"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Containers/com.example.app/Data/bin"),
            home
        ));
        assert!(is_other_app_data_dir(
            Path::new("/Users/demo/Library/Group Containers/group.com.example/bin"),
            home
        ));
        // 必须保留的正常 CLI 目录：pnpm 全局 bin 就住在 ~/Library/pnpm
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo/Library/pnpm"),
            home
        ));
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo/.local/bin"),
            home
        ));
        assert!(!is_other_app_data_dir(Path::new("/usr/bin"), home));
        // 前缀冒充与别人家目录：不命中
        assert!(!is_other_app_data_dir(
            Path::new("/Users/demo-evil/Library/Application Support/x"),
            home
        ));
        assert!(!is_other_app_data_dir(
            Path::new("/Users/other/Library/Application Support/x"),
            home
        ));
    }

    /// 其它 App 数据区目录整目录跳过（read_dir 之前）：宿主 App 集成的 CLI
    /// 不进清单——macOS 15+/26 的 TCC「App 数据」门控下枚举这些目录会触发
    /// 「"NoTerm"想访问其他App的数据」弹窗（Herd 案例，2026-10-09 dogfood）。
    /// ~/Library/pnpm 与 ~/.local/bin 是正常 CLI 目录，必须照常收录
    #[test]
    fn other_app_data_dirs_skipped() {
        let home = std::env::temp_dir().join(format!("nt-cli-appdata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let herd = home.join("Library/Application Support/Herd/bin");
        let container = home.join("Library/Containers/com.example.app/Data/bin");
        let group = home.join("Library/Group Containers/group.com.example/bin");
        let pnpm = home.join("Library/pnpm");
        let local = home.join(".local/bin");
        for d in [&herd, &container, &group, &pnpm, &local] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&herd, "herd");
        write_exec(&container, "container-tool");
        write_exec(&group, "group-tool");
        write_exec(&pnpm, "pnpm-cli");
        write_exec(&local, "mytool");

        let path_env = format!(
            "{}:{}:{}:{}:{}",
            herd.display(),
            container.display(),
            group.display(),
            pnpm.display(),
            local.display()
        );
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            &home.to_string_lossy(),
        );
        let mut names: Vec<&str> = raw.iter().map(|t| t.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            ["mytool", "pnpm-cli"],
            "App 数据区整目录跳过，正常 CLI 目录保留"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 项目本地依赖目录（node_modules/.venv/venv）整目录不收——
    /// 它们是具体项目的依赖，不是用户装的全局工具
    #[test]
    fn project_dep_dirs_skipped() {
        let dir = std::env::temp_dir().join(format!("nt-cli-projdep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let nm = dir.join("some-project/node_modules/.bin");
        let venv = dir.join("some-project/.venv/bin");
        let mine = dir.join("mybin");
        for d in [&nm, &venv, &mine] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_exec(&nm, "playwright");
        write_exec(&venv, "ruff");
        write_exec(&mine, "mytool");

        let path_env = format!("{}:{}:{}", nm.display(), venv.display(), mine.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        assert_eq!(raw.len(), 1, "只有用户自建目录的工具被收录");
        assert_eq!(raw[0].name, "mytool");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// cargo bin 只收 `cargo install --list` 命中（rustup shim 滤掉）；
    /// npm 全局 bin 只收清单命中（node 自带滤掉）
    #[test]
    fn cargo_and_npm_bins_filtered_by_manifest() {
        let dir = std::env::temp_dir().join(format!("nt-cli-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cargo = dir.join("cargo-bin");
        let npm = dir.join("npm-bin");
        for d in [&cargo, &npm] {
            std::fs::create_dir_all(d).unwrap();
        }
        // rustup shim（不在 install 清单）与用户 cargo install 的工具同目录
        write_exec(&cargo, "rustc");
        write_exec(&cargo, "cargo-tauri");
        // node 自带（不在 npm 清单）与用户 npm -g 装的同目录
        write_exec(&npm, "node");
        write_exec(&npm, "claude");

        let cargo_map = HashMap::from([(
            "cargo-tauri".to_string(),
            ("tauri-cli".to_string(), "2.11.0".to_string()),
        )]);
        let npm_map = HashMap::from([(
            "claude".to_string(),
            NpmGlobalEntry {
                package: "@scope/claude-code".to_string(),
                version: "2.1.0".to_string(),
            },
        )]);
        let path_env = format!("{}:{}", cargo.display(), npm.display());
        let raw = discover(&path_env, Some(&npm), &npm_map, &cargo, &cargo_map, "/h");
        assert_eq!(raw.len(), 2, "shim 与 node 自带被滤，清单命中的保留");
        let ct = raw.iter().find(|t| t.name == "cargo-tauri").unwrap();
        assert_eq!(ct.source, CliSource::Cargo);
        assert_eq!(ct.package.as_deref(), Some("tauri-cli"));
        assert_eq!(ct.version.as_deref(), Some("2.11.0"));
        let cl = raw.iter().find(|t| t.name == "claude").unwrap();
        assert_eq!(cl.source, CliSource::Npm);
        assert_eq!(cl.package.as_deref(), Some("@scope/claude-code"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identity_key_uses_package_not_path() {
        let k1 = identity_key(
            CliSource::Npm,
            Some("@anthropic-ai/claude-code"),
            "claude",
            "/nvm/v24/bin/claude",
        );
        let k2 = identity_key(
            CliSource::Npm,
            Some("@anthropic-ai/claude-code"),
            "claude",
            "/nvm/v26/bin/claude",
        );
        assert_eq!(k1, k2, "nvm 换版本不失联");
        let k3 = identity_key(CliSource::Standalone, None, "dws", "/x/.local/bin/dws");
        let k4 = identity_key(CliSource::Standalone, None, "dws", "/y/bin/dws");
        assert_ne!(k3, k4, "同名独立二进制按目录区分");
    }

    #[test]
    fn pnpm_link_parses_plain_and_scoped() {
        // 常规包：.pnpm/<name>@<ver>
        assert_eq!(
            parse_pnpm_link(
                "/Users/u/Library/pnpm/global/5/.pnpm/prettier@3.6.2/node_modules/prettier/bin/prettier.cjs"
            ),
            Some(("prettier".into(), "3.6.2".into()))
        );
        // scoped 包编码：_@scope+pkg@ver
        assert_eq!(
            parse_pnpm_link(
                "/Users/u/Library/pnpm/global/5/.pnpm/_@scope+claude-code@2.1.0/node_modules/@scope/claude-code/cli.js"
            ),
            Some(("@scope/claude-code".into(), "2.1.0".into()))
        );
        // 非 .pnpm 目标（比如指向别处的软链）不认
        assert_eq!(parse_pnpm_link("/usr/local/bin/foo"), None);
    }

    #[test]
    fn bun_link_parses_and_reads_version() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir.join("install/global/node_modules/prettier");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"prettier","version":"3.6.2","bin":{"prettier":"bin/x.cjs"}}"#,
        )
        .unwrap();
        let target = pkg.join("bin/prettier.cjs").to_string_lossy().to_string();
        assert_eq!(parse_bun_link(&target), Some("prettier".into()));
        // 版本读包目录 package.json（依赖嗅探已删除，这里只保版本语义）
        assert_eq!(
            bun_package_meta(&target),
            Some("3.6.2".into()),
            "bun 包目录的 package.json 版本"
        );
        // version 字段缺失只是版本未知，不 panic 不硬猜
        let nover = dir.join("install/global/node_modules/nover");
        std::fs::create_dir_all(&nover).unwrap();
        std::fs::write(nover.join("package.json"), r#"{"name":"nover"}"#).unwrap();
        let nover_target = nover.join("bin/x.js").to_string_lossy().to_string();
        assert_eq!(
            bun_package_meta(&nover_target),
            None,
            "version 缺失 = 版本未知"
        );
        // scoped 包两段
        let scoped = dir
            .join("install/global/node_modules/@scope/cli/bin/x.js")
            .to_string_lossy()
            .to_string();
        assert_eq!(parse_bun_link(&scoped), Some("@scope/cli".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// pipx：软链指向 venv，包名/版本读 pipx_metadata.json；
    /// `~/.local/bin` 里非 pipx 的条目必须落 Standalone（不再一刀切 Pipx）
    #[test]
    fn pipx_symlinks_attributed_others_standalone() {
        let dir = std::env::temp_dir().join(format!("nt-cli-pipx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let venv = dir.join(".local/pipx/venvs/poethepoet/bin");
        let bin = dir.join(".local/bin");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            dir.join(".local/pipx/venvs/poethepoet/pipx_metadata.json"),
            r#"{"main_package":{"package":"poethepoet","package_version":"0.30.0"}}"#,
        )
        .unwrap();
        write_exec(&venv, "poe");
        #[cfg(unix)]
        std::os::unix::fs::symlink("../pipx/venvs/poethepoet/bin/poe", bin.join("poe")).unwrap();
        // 同目录里的非 pipx 二进制（手动下载的）
        write_exec(&bin, "mytool");

        let path_env = format!("{}", bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let poe = raw.iter().find(|t| t.name == "poe").unwrap();
        assert_eq!(poe.source, CliSource::Pipx);
        assert_eq!(poe.package.as_deref(), Some("poethepoet"));
        assert_eq!(poe.version.as_deref(), Some("0.30.0"));
        let mt = raw.iter().find(|t| t.name == "mytool").unwrap();
        assert_eq!(mt.source, CliSource::Standalone, "非 pipx 条目不再误标");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// pnpm/bun 全局 bin：软链目标归因（与所在目录解耦）
    #[test]
    fn pnpm_and_bun_symlinks_attributed() {
        let dir = std::env::temp_dir().join(format!("nt-cli-pb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pnpm_store =
            dir.join("Library/pnpm/global/5/.pnpm/prettier@3.6.2/node_modules/prettier");
        let pnpm_bin = dir.join("Library/pnpm");
        let bun_pkg = dir.join(".bun/install/global/node_modules/biome");
        let bun_bin = dir.join(".bun/bin");
        for d in [
            pnpm_store.join("bin"),
            pnpm_bin.clone(),
            bun_pkg.clone(),
            bun_bin.clone(),
        ] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(
            pnpm_store.join("package.json"),
            r#"{"name":"prettier","version":"3.6.2"}"#,
        )
        .unwrap();
        write_exec(&pnpm_store.join("bin"), "prettier");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "global/5/.pnpm/prettier@3.6.2/node_modules/prettier/bin/prettier",
            pnpm_bin.join("prettier"),
        )
        .unwrap();
        // pnpm 本体是真二进制不是软链 → Standalone
        write_exec(&pnpm_bin, "pnpm");
        std::fs::write(
            bun_pkg.join("package.json"),
            r#"{"name":"biome","version":"2.2.0"}"#,
        )
        .unwrap();
        write_exec(&bun_pkg, "biome");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../install/global/node_modules/biome/biome",
            bun_bin.join("biome"),
        )
        .unwrap();

        let path_env = format!("{}:{}", pnpm_bin.display(), bun_bin.display());
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let empty: HashMap<String, (String, String)> = HashMap::new();
        let raw = discover(
            &path_env,
            None,
            &empty_npm,
            Path::new("/nonexistent"),
            &empty,
            "/h",
        );
        let pret = raw.iter().find(|t| t.name == "prettier").unwrap();
        assert_eq!(pret.source, CliSource::Pnpm);
        assert_eq!(pret.package.as_deref(), Some("prettier"));
        assert_eq!(pret.version.as_deref(), Some("3.6.2"));
        let biome = raw.iter().find(|t| t.name == "biome").unwrap();
        assert_eq!(biome.source, CliSource::Bun);
        assert_eq!(biome.version.as_deref(), Some("2.2.0"));
        let pnpm_self = raw.iter().find(|t| t.name == "pnpm").unwrap();
        assert_eq!(pnpm_self.source, CliSource::Standalone, "pnpm 本体不误标");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn go_version_m_parses_and_maps_repo() {
        let text = "/Users/u/go/bin/gopls: go1.24.0\n\
                    path\tgolang.org/x/tools/gopls\n\
                    mod\tgolang.org/x/tools\tv0.17.0\th1:abc=\n\
                    dep\tgithub.com/x/y\tv1.0.0\th1:def=";
        assert_eq!(
            parse_go_version_m(text),
            Some(("golang.org/x/tools".into(), "0.17.0".into()))
        );
        // module path → 仓库 URL（github 直映、golang.org 解析不出不硬猜）
        assert_eq!(
            go_module_repo("github.com/jqlang/jq/v2").as_deref(),
            Some("https://github.com/jqlang/jq")
        );
        assert_eq!(go_module_repo("golang.org/x/tools"), None);
        assert_eq!(parse_go_version_m("no build info"), None);
    }

    /// 内网 GitLab：`gitlab.` 前缀 host 放行，嵌套路径截两段为仓库根
    ///（pas 真例：module 带仓库内子目录 server/cmd/pas）
    #[test]
    fn go_module_repo_truncates_internal_gitlab_to_two_segments() {
        assert_eq!(
            go_module_repo("gitlab.alibaba-inc.com/polardb_paas/polar-agent-squad/server/cmd/pas")
                .as_deref(),
            Some("https://gitlab.alibaba-inc.com/polardb_paas/polar-agent-squad")
        );
        // 公网 gitlab.com 走两段天然仓库形态，不受截断影响
        assert_eq!(
            go_module_repo("gitlab.com/gitlab-org/gitlab-runner").as_deref(),
            Some("https://gitlab.com/gitlab-org/gitlab-runner")
        );
        // 非托管 host 仍然拒绝
        assert_eq!(go_module_repo("example.com/foo/bar"), None);
    }

    /// 纯 fs buildinfo 解析：magic + 二进制头（含 NUL）+ path/mod 文本布局
    #[test]
    fn buildinfo_module_read_from_fake_binary() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut buf: Vec<u8> = vec![0u8; 64];
        buf.extend_from_slice(b"\xff Go buildinf:");
        buf.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]); // 二进制头（指针/flags）
        buf.extend_from_slice(b"go1.26.1\npath\ngitlab.example.com/group/repo/cmd/x\nmod\tgitlab.example.com/group/repo\t(devel)\n");
        let bin = dir.join("fakego");
        std::fs::write(&bin, &buf).unwrap();
        assert_eq!(
            read_go_buildinfo_module(bin.to_string_lossy().as_ref()).as_deref(),
            Some("gitlab.example.com/group/repo/cmd/x")
        );
        // 无 magic 的普通文件 → None
        let plain = dir.join("plain");
        std::fs::write(&plain, b"just a script, no go here").unwrap();
        assert_eq!(
            read_go_buildinfo_module(plain.to_string_lossy().as_ref()),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 流式分块扫描：magic 藏在多个 64KB 读块之后、模块文本又跨块尾——
    /// 块尾重叠与"命中后补读"都必须接住（整读改流式的回归锁）
    #[test]
    fn buildinfo_streaming_finds_magic_across_chunk_boundaries() {
        let dir = std::env::temp_dir().join(format!("nt-cli-bis-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 200KB 前缀（跨 ≥3 个读块）+ magic + 二进制头 + 模块文本
        let mut buf = vec![0u8; 200_000];
        buf.extend_from_slice(b"\xff Go buildinf:");
        buf.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]);
        buf.extend_from_slice(b"go1.26.1\npath\ngitlab.example.com/group/repo\n");
        let far = dir.join("fargo");
        std::fs::write(&far, &buf).unwrap();
        assert_eq!(
            read_go_buildinfo_module(far.to_string_lossy().as_ref()).as_deref(),
            Some("gitlab.example.com/group/repo")
        );

        // magic 恰好骑在块尾边界（重叠窗口）：前块末 13 字节是 magic 前缀
        let mut edge = vec![0u8; 64 * 1024 - 13];
        edge.extend_from_slice(b"\xff Go buildinf:");
        edge.extend_from_slice(&[0, 0, 0, 16, 0, 0, 0, 0]);
        edge.extend_from_slice(b"path\ngithub.com/o/r\n");
        let edgefile = dir.join("edgego");
        std::fs::write(&edgefile, &edge).unwrap();
        assert_eq!(
            read_go_buildinfo_module(edgefile.to_string_lossy().as_ref()).as_deref(),
            Some("github.com/o/r")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn npx_cache_collects_requested_packages_only() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let npx_root = dir.join(".npm/_npx");
        // 先建旧缓存（mtime 早），再建新缓存——目录 mtime 即排序依据
        let old = npx_root.join("hash-old/node_modules/pas");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            npx_root.join("hash-old/package.json"),
            r#"{"dependencies":{"pas":"^0.3.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            old.join("package.json"),
            r#"{"name":"pas","version":"0.3.0","bin":{"pas":"x.js"}}"#,
        )
        .unwrap();

        let fresh = npx_root.join("hash-new/node_modules/pas");
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(npx_root.join("hash-new/node_modules/.bin")).unwrap();
        std::fs::create_dir_all(npx_root.join("hash-new/node_modules/chalk")).unwrap();
        std::fs::write(
            npx_root.join("hash-new/package.json"),
            r#"{"dependencies":{"pas":"^0.4.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            fresh.join("package.json"),
            r#"{"name":"pas","version":"0.4.0","bin":{"pas":"bin/pas.js"}}"#,
        )
        .unwrap();
        // 传递依赖（chalk 不在 dependencies 声明里）必须滤掉
        std::fs::write(
            npx_root.join("hash-new/node_modules/chalk/package.json"),
            r#"{"name":"chalk","version":"5.0.0"}}"#,
        )
        .unwrap();

        let home = dir.to_string_lossy().to_string();
        let empty_npm: HashMap<String, NpmGlobalEntry> = HashMap::new();
        let tools = npx_cache_tools(&home, &empty_npm);
        assert_eq!(tools.len(), 1, "传递依赖与旧缓存都不收");
        let t = &tools[0];
        assert_eq!(t.name, "pas");
        assert_eq!(t.source, CliSource::Npx);
        assert_eq!(t.package.as_deref(), Some("pas"));
        assert_eq!(t.version.as_deref(), Some("0.4.0"), "同包取最新 hash 目录");
        assert!(t.path.contains("_npx"), "路径指向缓存里的 shim");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// npx 缓存与 npm 全局的同包去重（2026-09-28 真机：mysql-mcp-server 同时
    /// 有 npm 真全局与 npx 缓存两条身份）：包名被全局清单认领的缓存条目不收
    /// （scoped 名精确全等），npx 独有包不受影响
    #[test]
    fn npx_cache_skips_packages_claimed_by_npm_global() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npxdup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let npx_root = dir.join(".npm/_npx");
        let mk_cache = |pkg: &str, version: &str| {
            // hash 目录名不含斜杠（真身是内容 hash；scoped 名用 + 连接即可）
            let hash = format!("hash-{}", pkg.replace('/', "+"));
            let hash_dir = npx_root.join(&hash).join("node_modules");
            let pkg_dir = if let Some(rest) = pkg.strip_prefix('@') {
                let (scope, name) = rest.split_once('/').unwrap();
                hash_dir.join(scope).join(name)
            } else {
                hash_dir.join(pkg)
            };
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::write(
                npx_root.join(&hash).join("package.json"),
                format!(r#"{{"dependencies":{{"{pkg}":"^{version}"}}}}"#),
            )
            .unwrap();
            std::fs::write(
                pkg_dir.join("package.json"),
                format!(
                    r#"{{"name":"{pkg}","version":"{version}","bin":{{"{}":"x.js"}}}}"#,
                    { pkg.rsplit('/').next().unwrap() }
                ),
            )
            .unwrap();
        };
        // mysql-mcp-server：npm 全局真身 + npx 缓存并存（真机受害形态）
        mk_cache("mysql-mcp-server", "0.2.1");
        // scoped 同名：全局 @scope/dup 与缓存 @scope/dup（精确全等才过滤）
        mk_cache("@scope/dup", "1.0.0");
        // npx 独有：全局没有，必须照常收
        mk_cache("npx-only-tool", "3.1.4");
        // scoped 名相邻不误伤：全局 @scope/dup 挡不住缓存 @scope/dup-extra
        mk_cache("@scope/dup-extra", "0.9.0");

        let entry = |package: &str| NpmGlobalEntry {
            package: package.to_string(),
            version: "9.9.9".to_string(),
        };
        let npm_map = HashMap::from([
            ("mysql-mcp-server".to_string(), entry("mysql-mcp-server")),
            ("dup".to_string(), entry("@scope/dup")),
        ]);
        let home = dir.to_string_lossy().to_string();
        let mut tools = npx_cache_tools(&home, &npm_map);
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["dup-extra", "npx-only-tool"],
            "全局认领的包（普通名 + scoped 全等）被滤，npx 独有照收"
        );
        assert!(
            tools.iter().all(|t| t.source == CliSource::Npx),
            "过滤只作用于 npx 缓存条目"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// curl|sh 配对：仓库尾段含 bin 名 + 时间窗吻合才归因
    #[test]
    fn script_matches_tool_by_repo_tail_and_time() {
        let mk = |name: &str, installed: Option<u64>| RawTool {
            name: name.into(),
            path: format!("/usr/local/bin/{name}"),
            source: CliSource::Standalone,
            package: None,
            bins: None,
            version: None,
            installed_at_ms: installed,
            attribution: None,
            repository: None,
            install_cmd: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
        };
        let hit = |url: &str, at: Option<u64>| HistoryHit {
            target: String::new(),
            command: format!("curl -fsSL {url} | sh"),
            at_ms: at,
            script_repo: Some(url.to_string()),
        };
        // 名字匹配 + 时间吻合
        let birth = 1_758_000_000_000u64;
        assert!(script_matches_tool(
            &hit(
                "https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh",
                Some(birth - 60_000),
            ),
            &mk("tapd", Some(birth)),
        ));
        // 时间不吻合（安装远晚于命令）
        assert!(!script_matches_tool(
            &hit(
                "https://cnb.cool/x/tapd-cli/-/raw/main/install.sh",
                Some(birth - 9 * 3_600_000),
            ),
            &mk("tapd", Some(birth)),
        ));
        // 仓库尾段不含 bin 名
        assert!(!script_matches_tool(
            &hit("https://github.com/o/something-else", None),
            &mk("tapd", Some(birth)),
        ));
        // 名字过短（<2）拒绝
        assert!(!script_matches_tool(
            &hit("https://github.com/o/ax", None),
            &mk("a", Some(birth)),
        ));
    }

    #[test]
    fn npm_package_json_bins_collected() {
        let dir = std::env::temp_dir().join(format!("nt-cli-npm-{}", std::process::id()));
        let pkg_dir = dir.join("@scope/claude-code");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            r#"{"name":"@scope/claude-code","version":"2.1.263","bin":{"claude":"bin/claude.js","claude-alt":"bin/alt.js"}}"#,
        )
        .unwrap();
        let mut map = HashMap::new();
        collect_npm_package(&pkg_dir, &mut map);
        let entry = map.get("claude").unwrap();
        assert_eq!(entry.package, "@scope/claude-code");
        assert_eq!(entry.version, "2.1.263");
        assert!(map.contains_key("claude-alt"));
        // Node 发行版自带（npm/corepack 及其借名 bin）不进清单
        for builtin in ["npm", "corepack"] {
            let d = dir.join(builtin);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("package.json"),
                format!(
                    r#"{{"name":"{builtin}","version":"10.0.0","bin":{{"{builtin}":"x.js"}}}}"#
                ),
            )
            .unwrap();
            collect_npm_package(&d, &mut map);
        }
        assert!(!map.contains_key("npm"));
        assert!(!map.contains_key("corepack"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cargo_list_parses() {
        let text = "ripgrep v14.1.1:\n    rg\ntauri-cli v2.11.0:\n    cargo-tauri\n";
        let map = parse_cargo_install(text);
        assert_eq!(
            map.get("rg").unwrap(),
            &("ripgrep".to_string(), "14.1.1".to_string())
        );
        assert_eq!(
            map.get("cargo-tauri").unwrap(),
            &("tauri-cli".to_string(), "2.11.0".to_string())
        );
    }

    #[test]
    fn forensics_prefers_history_and_falls_back_to_npm_log() {
        let mut tool = RawTool {
            name: "agentsmesh".into(),
            path: "/bin/agentsmesh".into(),
            source: CliSource::Npm,
            package: Some("agentsmesh".into()),
            bins: None,
            version: None,
            installed_at_ms: None,
            attribution: None,
            repository: None,
            install_cmd: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
        };
        let history = vec![HistoryHit {
            target: "agentsmesh".into(),
            command: "npm install -g agentsmesh".into(),
            at_ms: None,
            script_repo: None,
        }];
        let a = forensics(&tool, &history, &[]).unwrap();
        assert_eq!(a.kind, crate::cli::AttributionKind::Inferred);
        assert!(a.evidence.as_deref().unwrap().contains("npm install"));

        // 历史缺席 → npm 日志作证
        let logs = vec![NpmLogHit {
            target: "agentsmesh".into(),
            at_ms: Some(1),
        }];
        tool.attribution = None;
        let b = forensics(&tool, &[], &logs).unwrap();
        assert!(b.evidence.as_deref().unwrap().contains("npm 安装记录"));
        assert!(forensics(&tool, &[], &[]).is_none());
    }
}
