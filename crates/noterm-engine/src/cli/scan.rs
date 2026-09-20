//! CLI 清单扫描：PATH 发现、来源归因、版本补齐、时间戳与取证证据接线。
//!
//! 扫描范围只覆盖"用户工具目录"（brew/npm/cargo/pipx/go/自定义 bin），
//! 系统目录（/usr/bin、/bin 等）几百个系统二进制是噪音，排除。
//! 版本获取优先级：包管理器元数据（零子进程）> `--version` 兜底（3s 超时杀，
//! 并发限 4）——扫描绝不阻塞应用启动，由调用方在后台任务里驱动。

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use tokio::task::JoinSet;

use super::attribution::{self, Evidence, HistoryHit, NpmLogHit};
use super::{Attribution, CliSource, CliTool};

/// 发现结果（事实，未做归因合并）
#[derive(Debug, Clone)]
pub struct RawTool {
    pub name: String,
    pub path: String,
    pub source: CliSource,
    pub package: Option<String>,
    pub version: Option<String>,
    /// birthtime（epoch ms）
    pub installed_at_ms: Option<u64>,
    pub last_used_at_ms: Option<u64>,
    /// 取证归因（None = 无证据）
    pub attribution: Option<Attribution>,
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

/// 一次完整扫描：发现 → 元数据补齐 → 时间戳 → 取证归因。
/// 全程只读文件系统与本机子进程，无网络。
pub async fn full_scan(shell_path: &str) -> HashMap<String, CliTool> {
    let home = std::env::var("HOME").unwrap_or_default();
    let cargo_bin = std::env::var("CARGO_HOME")
        .map(|h| PathBuf::from(h).join("bin"))
        .unwrap_or_else(|_| PathBuf::from(&home).join(".cargo/bin"));

    let (npm_bin_dir, npm_map) = npm_global_map(shell_path).await;
    let cargo_map = cargo_installed_map(shell_path).await;

    let mut raw = discover(shell_path, npm_bin_dir.as_deref(), &cargo_bin, &home);
    // 元数据补齐：npm/cargo 的包名与版本对到 bin 上
    for t in &mut raw {
        match t.source {
            CliSource::Npm => {
                if let Some((pkg, ver)) = npm_map.get(&t.name) {
                    t.package = Some(pkg.clone());
                    if t.version.is_none() {
                        t.version = Some(ver.clone());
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

    // Spotlight 最近使用时间（一次子进程批量拿，分块防 ARG_MAX）
    let paths: Vec<String> = raw.iter().map(|t| t.path.clone()).collect();
    let last_used = mdls_last_used(&paths).await;

    // 版本兜底：元数据覆盖不到的来源才逐个 `--version`（3s 超时、并发 4）
    let need_probe: Vec<usize> = raw
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            t.version.is_none()
                && matches!(
                    t.source,
                    CliSource::Standalone | CliSource::Pipx | CliSource::Go | CliSource::Unknown
                )
        })
        .map(|(i, _)| i)
        .collect();
    probe_versions(&mut raw, &need_probe).await;

    // 取证归因
    let history = history_hits(&home);
    let npm_logs = npm_log_hits(&home);
    for t in &mut raw {
        t.last_used_at_ms = last_used.get(&t.path).copied();
        t.attribution = forensics(t, &history, &npm_logs);
    }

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
                    version: t.version,
                    latest: None,
                    installed_at_ms: t.installed_at_ms,
                    last_used_at_ms: t.last_used_at_ms,
                    attribution,
                },
            )
        })
        .collect()
}

/// PATH 目录扫描（同步、纯 fs）。同一名字多处出现时 PATH 顺序靠前者胜出。
fn discover(
    path_env: &str,
    npm_bin_dir: Option<&Path>,
    cargo_bin: &Path,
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

            // brew：符号链接指向 Cellar，链接目标自带 formula 与版本
            let brew_meta = std::fs::read_link(&full).ok().map(|link| {
                let resolved = if link.is_absolute() {
                    link
                } else {
                    dir_path.join(link)
                };
                resolved.to_string_lossy().to_string()
            });
            if let Some(resolved) = &brew_meta
                && let Some((formula, version)) = parse_cellar_path(resolved)
            {
                out.push(RawTool {
                    name: name.clone(),
                    path: path_str,
                    source: CliSource::Homebrew,
                    package: Some(formula),
                    version: Some(version),
                    installed_at_ms,
                    last_used_at_ms: None,
                    attribution: None,
                });
                continue;
            }

            let source = classify_dir(dir_str, npm_bin_dir, cargo_bin, home);
            out.push(RawTool {
                name: name.clone(),
                path: path_str,
                source,
                package: None,
                version: None,
                installed_at_ms,
                last_used_at_ms: None,
                attribution: None,
            });
        }
    }
    out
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

fn classify_dir(dir: &str, npm_bin_dir: Option<&Path>, cargo_bin: &Path, home: &str) -> CliSource {
    if Some(Path::new(dir)) == npm_bin_dir {
        return CliSource::Npm;
    }
    if Path::new(dir) == cargo_bin {
        return CliSource::Cargo;
    }
    if dir == format!("{home}/.local/bin") || dir == format!("{home}/.local/pipx/bin") {
        return CliSource::Pipx;
    }
    if dir == format!("{home}/go/bin") {
        return CliSource::Go;
    }
    // npm 全局 bin 的路径特征（npm root -g 失败时的兜底）
    if dir.contains("/.nvm/versions/node/") || dir.contains("/lib/node_modules/.bin/") {
        return CliSource::Npm;
    }
    if dir == "/usr/local/bin"
        || dir.contains("/Cellar/")
        || dir.starts_with("/opt/homebrew/")
        || dir.starts_with("/usr/local/Cellar")
    {
        return CliSource::Homebrew;
    }
    if dir == format!("{home}/bin") || dir.contains("/.local/bin") || dir.contains("/bin") {
        return CliSource::Standalone;
    }
    CliSource::Standalone
}

/// npm 全局清单：直接走 `<npm root -g>` 下的 package.json（一次子进程拿 root，
/// 之后纯 fs 读清单——比解析 `npm ls` 输出稳，且拿到 bin 名 ↔ 包名映射）。
/// 返回 (全局 bin 目录, bin 名 → (包名, 版本))。
async fn npm_global_map(shell_path: &str) -> (Option<PathBuf>, HashMap<String, (String, String)>) {
    let root = run_capture("npm", &["root", "-g"], shell_path, 8).await;
    let Some(root) = root else {
        return (None, HashMap::new());
    };
    let root = PathBuf::from(root.trim());
    let bin_dir = root.ancestors().nth(2).map(|prefix| prefix.join("bin"));
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return (bin_dir, map);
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
    (bin_dir, map)
}

fn collect_npm_package(dir: &Path, map: &mut HashMap<String, (String, String)>) {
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
    let mut push_bin = |bin: &str| {
        let bin = bin.trim();
        if !bin.is_empty() {
            map.insert(bin.to_string(), (name.clone(), version.clone()));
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

/// Spotlight 最近使用时间：`mdls -name kMDItemLastUsedDate <paths…>`，
/// 分块防 ARG_MAX；索引关闭/属性缺失返回缺席（UI 显示"使用时间未知"，不猜）。
async fn mdls_last_used(paths: &[String]) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for chunk in paths.chunks(50) {
        if chunk.is_empty() {
            continue;
        }
        let mut cmd = tokio::process::Command::new("mdls");
        cmd.arg("-name").arg("kMDItemLastUsedDate").args(chunk);
        let Ok(out) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            cmd.stdin(std::process::Stdio::null()).output(),
        )
        .await
        else {
            continue;
        };
        let Ok(out) = out else { continue };
        let text = String::from_utf8_lossy(&out.stdout);
        map.extend(parse_mdls_output(&text));
    }
    map
}

/// mdls 输出解析：每个文件一块 `<path>\nkMDItemLastUsedDate = <value>\n\n`
fn parse_mdls_output(text: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let mut current_path: Option<String> = None;
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(value) = line.strip_prefix("kMDItemLastUsedDate = ") {
            if let (Some(path), Some(ms)) = (&current_path, parse_mdls_date(value)) {
                map.insert(path.clone(), ms);
            }
        } else if !line.is_empty() {
            current_path = Some(line.to_string());
        }
    }
    map
}

/// `2026-07-31 01:38:16 +0000` → epoch ms（jiff 吃 RFC3339，先规范化）
fn parse_mdls_date(value: &str) -> Option<u64> {
    use std::str::FromStr as _;
    let value = value.trim();
    if value == "(null)" || value.is_empty() {
        return None;
    }
    let mut parts = value.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let tz = parts.next().unwrap_or("+0000");
    let tz_norm = if tz.starts_with('+') || tz.starts_with('-') {
        if tz.len() == 5 && !tz.contains(':') {
            format!("{}:{}", &tz[..3], &tz[3..])
        } else {
            tz.to_string()
        }
    } else {
        "+00:00".to_string()
    };
    let iso = format!("{date}T{time}{tz_norm}");
    jiff::Timestamp::from_str(&iso)
        .ok()
        .map(|t| t.as_millisecond() as u64)
}

/// 交互历史里的安装命令（zsh 优先，bash 兜底；纯本地解析）
fn history_hits(home: &str) -> Vec<HistoryHit> {
    for candidate in [".zsh_history", ".bash_history"] {
        let path = format!("{home}/{candidate}");
        if let Ok(bytes) = std::fs::read(&path) {
            let text = String::from_utf8_lossy(&bytes).to_string();
            return attribution::parse_history(&text);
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

/// `--version` 兜底探测：3s 超时杀 + 并发限 4（部分 CLI 需网络/交互会挂住）
async fn probe_versions(raw: &mut [RawTool], indices: &[usize]) {
    let mut set: JoinSet<(usize, Option<String>)> = JoinSet::new();
    for &i in indices {
        let path = raw[i].path.clone();
        set.spawn(async move { (i, probe_one(&path).await) });
        // 并发限流：攒到 4 个就等一个完成
        while set.len() >= 4 {
            if let Some(Ok((i, ver))) = set.join_next().await
                && let Some(raw) = raw.get_mut(i)
            {
                raw.version = ver;
            }
        }
    }
    while let Some(Ok((i, ver))) = set.join_next().await
        && let Some(raw) = raw.get_mut(i)
    {
        raw.version = ver;
    }
}

async fn probe_one(path: &str) -> Option<String> {
    for flag in ["--version", "-V"] {
        let mut cmd = tokio::process::Command::new(path);
        cmd.arg(flag).stdin(std::process::Stdio::null());
        let Ok(out) = tokio::time::timeout(std::time::Duration::from_secs(3), cmd.output()).await
        else {
            return None; // 超时：这个 CLI 不可探测，别再试第二档
        };
        if let Ok(out) = out {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let text = if text.trim().is_empty() {
                String::from_utf8_lossy(&out.stderr).to_string()
            } else {
                text
            };
            if let Some(v) = extract_version_token(&text) {
                return Some(v);
            }
        }
    }
    None
}

/// 从版本命令输出里抠版本号：头两行里找"数字开头的点分"token（保留 -beta 类后缀）
fn extract_version_token(text: &str) -> Option<String> {
    for line in text.lines().take(2) {
        for token in line.split_whitespace() {
            let token = token
                .trim_start_matches('v')
                .trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')' | '"' | '\''));
            let first_digit = token.chars().next().is_some_and(|c| c.is_ascii_digit());
            if first_digit && token.contains('.') && token.len() >= 3 {
                return Some(token.to_string());
            }
        }
    }
    None
}

/// 跑一个子进程抓 stdout（注入用户真实 PATH；失败/超时返回 None，绝不报错打断扫描）
async fn run_capture(
    program: &str,
    args: &[&str],
    shell_path: &str,
    timeout_secs: u64,
) -> Option<String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .env("PATH", shell_path)
        .stdin(std::process::Stdio::null());
    let out = tokio::time::timeout(std::time::Duration::from_secs(timeout_secs), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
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
        let raw = discover(&path_env, None, &cargo, "/nonexistent-home");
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
        assert_eq!(mt.version, None, "独立二进制等 --version 兜底");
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
        assert_eq!(
            map.get("claude").unwrap(),
            &("@scope/claude-code".to_string(), "2.1.263".to_string())
        );
        assert!(map.contains_key("claude-alt"));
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
    fn mdls_output_parses() {
        let text = "/opt/homebrew/bin/gh\nkMDItemLastUsedDate = 2026-07-31 01:38:16 +0000\n\n/opt/homebrew/bin/aws\nkMDItemLastUsedDate = (null)\n\n";
        let map = parse_mdls_output(text);
        assert_eq!(map.len(), 1);
        let ms = map["/opt/homebrew/bin/gh"];
        assert!(ms > 1_750_000_000_000 && ms < 1_800_000_000_000);
    }

    #[test]
    fn version_token_extracts() {
        assert_eq!(
            extract_version_token("gh version 2.97.0 (2026-07-31)\nhttps://cli.github.com"),
            Some("2.97.0".into())
        );
        assert_eq!(extract_version_token("3.5.1"), Some("3.5.1".into()));
        assert_eq!(
            extract_version_token("v1.2.3-beta"),
            Some("1.2.3-beta".into())
        );
        assert_eq!(extract_version_token("no version here"), None);
    }

    #[test]
    fn forensics_prefers_history_and_falls_back_to_npm_log() {
        let mut tool = RawTool {
            name: "agentsmesh".into(),
            path: "/bin/agentsmesh".into(),
            source: CliSource::Npm,
            package: Some("agentsmesh".into()),
            version: None,
            installed_at_ms: None,
            last_used_at_ms: None,
            attribution: None,
        };
        let history = vec![HistoryHit {
            target: "agentsmesh".into(),
            command: "npm install -g agentsmesh".into(),
            at_ms: None,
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
