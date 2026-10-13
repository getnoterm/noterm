//! Tools×Projects 依赖索引（P1 循环 B）：**同一索引、两个消费方向**——
//! 工具侧 `used_by`（哪些已登记项目把它装进了本地依赖）与项目侧
//! `ProjectLocalTools`（该项目的依赖里有哪些命中全局清单）。
//!
//! **纯 fs 只读**（read_dir / read_link / read_to_string），零网络零子进程，
//! 与扫描管线的其余阶段同一纪律。证据源两路：
//! - `node_modules/.bin/` 的软链目标：`../<pkg>/…` 或 `../@scope/pkg/…`
//!   （pnpm 工作区落在 `.pnpm/<pkg>@<ver>/node_modules/<pkg>/…`，取**最后
//!   一个** `node_modules` 段之后的包名段——嵌套依赖同样成立）。非软链 /
//!   readlink 失败 / 解析不出包名的条目跳过（诚实：宁缺勿猜）；
//! - `Cargo.toml` 的 `[dependencies]` / `[dev-dependencies]` 声明（文本解析，
//!   包名 = 键；版本约束不解析。rename 依赖 `{ package = "x" }` 以 x 为准）。
//!
//! **Python .venv 暂缓**（MVP 不做）：venv 的 script 名 ≠ 包名，精确归属要读
//! dist-info（`*.dist-info/METADATA` 或 `entry_points`），成本与噪音比不划算，
//! 后续需要时在 `collect` 家族里补一个适配器即可。
//!
//! 匹配规则：索引里的包名与全局工具清单的 `package` **精确匹配**（scoped 名
//! 整体比对）。触发时机：`run_cli_scan` 尾部（agent_meta 之后、apply_scan
//! 之前挂到 fresh 上，随合并一次性入表）；**项目增删改后的重算走下一轮扫描**
//! ——MVP 不做实时（file watcher 超出本轮范围，注释为证）。性能：每项目一次
//! 目录列举 + readlink 批量 + 一个 Cargo.toml 读，毫秒级；`.bin` 条目数设
//! 上限（[`MAX_BIN_ENTRIES`]）防畸形巨型目录拖慢扫描。

use std::collections::HashMap;
use std::path::Path;

use super::{CliTool, ProjectLocalTools, UsedByProject};

/// 单项目 `node_modules/.bin` 条目数上限：真实项目的 .bin 几百条封顶，
/// 超限（畸形目录 / 被投毒的巨目录）截断——索引是尽力而为的辅助数据，
/// 不值得为它扛扫描长尾
const MAX_BIN_ENTRIES: usize = 1000;

/// 项目侧索引来源：(项目 id, 项目名, 项目根目录)
pub type ProjectRef = (String, String, String);

/// 依赖索引：包名 → 使用它的项目 (id, name)（确定性排序后返回）
pub type DepIndex = HashMap<String, Vec<(String, String)>>;

/// 构建索引：扫每个已登记项目目录的 `node_modules/.bin` 软链与 `Cargo.toml`
/// 声明。目录/文件不存在 = 该项目无证据，安静跳过
pub fn build(projects: &[ProjectRef]) -> DepIndex {
    let mut index: DepIndex = HashMap::new();
    for (id, name, path) in projects {
        let root = Path::new(path.as_str());
        if root.as_os_str().is_empty() {
            continue;
        }
        collect_bin_links(
            &root.join("node_modules").join(".bin"),
            id,
            name,
            &mut index,
        );
        collect_cargo_deps(&root.join("Cargo.toml"), id, name, &mut index);
    }
    // 确定性：HashMap 迭代序随机，快照输出不能看运气
    for projects in index.values_mut() {
        projects.sort();
        projects.dedup();
    }
    index
}

/// 工具侧挂载：索引包名与工具 `package` 精确匹配 → `used_by` 携带项目的
/// (id, name)——**id 是跳转键**（项目名会重名/会改，id 稳定；前端跨域跳转
/// 按 id 解析，name 只管展示），展示名序去重。**每轮整轮覆盖**（None 也是
/// 合法新值——与 agent_meta 同语义非保旧：依赖卸载了还挂着旧项目是撒谎）
pub fn mount_used_by(tools: &mut HashMap<String, CliTool>, index: &DepIndex) {
    for t in tools.values_mut() {
        t.used_by = t
            .package
            .as_deref()
            .and_then(|p| index.get(p))
            .filter(|ps| !ps.is_empty())
            .map(|ps| {
                let mut refs: Vec<UsedByProject> = ps
                    .iter()
                    .map(|(id, name)| UsedByProject::Project {
                        id: id.clone(),
                        name: name.clone(),
                    })
                    .collect();
                // 名称序（码点序——确定性优先于本地化排序），同名以 id 决胜负
                refs.sort_by(|a, b| a.name().cmp(b.name()).then_with(|| id_of(a).cmp(id_of(b))));
                refs.dedup();
                refs
            });
    }
}

/// 条目的排序用 id（untagged 两态都取得到；Name 形态只有名，按名当 id）
fn id_of(r: &UsedByProject) -> &str {
    match r {
        UsedByProject::Project { id, .. } => id,
        UsedByProject::Name(name) => name,
    }
}

/// 项目侧视图：每项目的依赖里命中全局清单的工具（(身份键, 显示名)，名称序）。
/// 只产出有命中的项目——空清单是"没查到"不是"查过没有"，前端有值才渲染
pub fn project_tools(
    tools: &HashMap<String, CliTool>,
    projects: &[ProjectRef],
    index: &DepIndex,
) -> Vec<ProjectLocalTools> {
    // 包名 → 命中的工具（同包多身份并存时全收——npm 全局与 npx 缓存各一条
    // 是扫描层的常态，归属判断交给展示层）
    let mut by_package: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for t in tools.values() {
        if let Some(pkg) = t.package.as_deref() {
            by_package
                .entry(pkg)
                .or_default()
                .push((t.key.as_str(), t.name.as_str()));
        }
    }
    let mut out = Vec::new();
    for (id, name, _) in projects {
        let mut hits: Vec<(String, String)> = Vec::new();
        for (pkg, users) in index {
            if !users.iter().any(|(pid, _)| pid == id) {
                continue;
            }
            if let Some(matched) = by_package.get(pkg.as_str()) {
                for (key, tool_name) in matched {
                    hits.push((key.to_string(), tool_name.to_string()));
                }
            }
        }
        if hits.is_empty() {
            continue;
        }
        hits.sort();
        hits.dedup();
        out.push(ProjectLocalTools {
            project_id: id.clone(),
            project_name: name.clone(),
            tools: hits,
        });
    }
    out
}

/// 一站式接线（同步组合，测试与轻量调用方用；run_cli_scan 为把 fs 大读打包
/// 进 spawn_blocking，分步调 build / mount_used_by / project_tools）
pub fn attach(
    tools: &mut HashMap<String, CliTool>,
    projects: &[ProjectRef],
) -> Vec<ProjectLocalTools> {
    let index = build(projects);
    mount_used_by(tools, &index);
    project_tools(tools, projects, &index)
}

/// `node_modules/.bin` 条目 → 软链目标里的包名。相对软链以 `.bin` 为基准
/// 解析（`../<pkg>/…`）；路径词法归一（`..` 折叠）后取**最后一个**
/// `node_modules` 段——直接安装指回同层包，pnpm 虚拟存储嵌套依赖时最后的
/// `node_modules` 才紧邻真身包目录。
fn collect_bin_links(bin_dir: &Path, id: &str, name: &str, index: &mut DepIndex) {
    let Ok(entries) = std::fs::read_dir(bin_dir) else {
        return; // 没有 node_modules/.bin = 该项目无 JS 依赖证据
    };
    for entry in entries.flatten().take(MAX_BIN_ENTRIES) {
        // 只认软链：npm/pnpm/yarn 装的 bin 恒为软链；实体文件（手动放的
        // 脚本）归属不明，跳过不猜
        let Ok(link) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let resolved = if link.is_absolute() {
            link
        } else {
            bin_dir.join(link)
        };
        let Some(pkg) = package_of_link(&resolved) else {
            continue;
        };
        index
            .entry(pkg)
            .or_default()
            .push((id.to_string(), name.to_string()));
    }
}

/// 软链目标路径 → 包名（node_modules 惯例：`@scope` 占两段）。
/// 归一时只折叠 `.`/`..`（不追文件系统符号——包名只看路径形状）
fn package_of_link(resolved: &Path) -> Option<String> {
    let segs = normalize_segments(resolved);
    let idx = segs.iter().rposition(|s| s == "node_modules")?;
    package_after(&segs[idx + 1..])
}

/// `node_modules` 之后的段 → 包名（首段 `@scope` 时吃两段；点开头的隐藏
/// 段不是包目录）
fn package_after(rest: &[String]) -> Option<String> {
    let first = rest.first()?;
    if first.is_empty() || first.starts_with('.') {
        return None;
    }
    if let Some(scope) = first.strip_prefix('@') {
        if scope.is_empty() {
            return None;
        }
        let pkg = rest.get(1)?;
        if pkg.is_empty() || pkg.starts_with('.') {
            return None;
        }
        Some(format!("{first}/{pkg}"))
    } else {
        Some(first.clone())
    }
}

/// 路径词法归一（`CurDir` 丢弃、`ParentDir` 回退一段；不解析符号链接）
fn normalize_segments(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::Normal(s) => out.push(s.to_string_lossy().to_string()),
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// `Cargo.toml` 的 `[dependencies]` / `[dev-dependencies]` 键入索引（文本
/// 解析；版本约束不解析。rename 依赖 `{ package = "x" }` 以 x 为准——那才是
/// 注册表名，键名只是本地别名）。子节形态（`[dependencies.foo]`）与其它
/// 小节不收：MVP 覆盖主流形态，宁少勿错。
///
/// **inline table 跨行**（2026-09-29 修复）：`x = { version = "1",\n
/// features = ["derive"] }` 是合法 TOML，续行 `features = …` 不是新键——
/// 解析器维护花括号深度（TOML 数组无花括号，只需追 inline table 的
/// `{`/`}`），深度 >0 的行是续行，整行跳过只更新深度，不产生
/// "features"/"default-features" 假键
fn collect_cargo_deps(cargo_toml: &Path, id: &str, name: &str, index: &mut DepIndex) {
    let Ok(text) = std::fs::read_to_string(cargo_toml) else {
        return; // 没有 Cargo.toml = 该项目无 Rust 依赖证据
    };
    let mut in_deps = false;
    let mut brace_depth: u32 = 0;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_deps = matches!(inner.trim(), "dependencies" | "dev-dependencies");
            // 小节头不可能在 inline table 内（合法 TOML）：顺手复位深度，
            // 畸形输入（未闭合的 `{` 跨小节）不至于吞掉余下全文
            brace_depth = 0;
            continue;
        }
        if !in_deps {
            continue;
        }
        if brace_depth > 0 {
            // 上一行 `{` 未闭合 → 本行是 inline table 续行：不是新键，只追深度
            brace_depth = next_brace_depth(brace_depth, line);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        if key.is_empty() {
            continue;
        }
        // rename 依赖：值里的 package = "真实包名" 优先
        let pkg = inline_package_name(value).unwrap_or_else(|| key.to_string());
        index
            .entry(pkg)
            .or_default()
            .push((id.to_string(), name.to_string()));
        // 本行值里的花括号状态：`{ … ,` 未闭合 → 深度 1，下一行起是续行
        brace_depth = next_brace_depth(0, line);
    }
}

/// 花括号深度推进（TOML 数组无花括号，只数 inline table 的 `{`/`}`）；
/// 下限钳 0——游离的 `}` 不产生负深度（后续 `key =` 行照常解析）
fn next_brace_depth(depth: u32, line: &str) -> u32 {
    let delta: i64 = line.chars().fold(0i64, |d, c| match c {
        '{' => d + 1,
        '}' => d - 1,
        _ => d,
    });
    (depth as i64 + delta).max(0) as u32
}

/// 内联表值里的 `package = "x"` → x（rename 依赖的真实注册表名）
fn inline_package_name(value: &str) -> Option<String> {
    let idx = value.find("package")?;
    let after = value[idx + "package".len()..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let quoted = after.strip_prefix('"')?;
    let end = quoted.find('"')?;
    let name = &quoted[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 测试用便捷：把 (相对) 软链目标挂到 `.bin` 下
#[cfg(test)]
pub(crate) fn test_symlink(bin_dir: &Path, bin_name: &str, target: &str) {
    use std::os::unix::fs::symlink;
    std::fs::create_dir_all(bin_dir).unwrap();
    symlink(target, bin_dir.join(bin_name)).unwrap();
}

/// 测试用便捷：临时项目目录
#[cfg(test)]
pub(crate) fn temp_project(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("nt-dep-index-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// .bin 软链形状矩阵：普通相对链 / scoped 两段 / pnpm 虚拟存储嵌套 /
    /// 实体文件（非软链）跳过 / 绝对链 / 解析不出包名（.bin 同级怪链）跳过
    #[test]
    fn bin_links_resolve_package_names() {
        let dir = temp_project("bin");
        let bin = dir.join("node_modules").join(".bin");
        test_symlink(&bin, "esbuild", "../esbuild/bin/esbuild");
        test_symlink(&bin, "claude", "../@anthropic-ai/claude-code/cli.js");
        // pnpm 虚拟存储（项目 node_modules 指向 .pnpm）：嵌套 node_modules，
        // 最后一个 node_modules 段后才紧邻真身包
        test_symlink(
            &bin,
            "vite",
            "../../.pnpm/vite@5.0.0/node_modules/vite/bin/vite.js",
        );
        // 绝对目标
        test_symlink(&bin, "abs", "/x/y/node_modules/tapd-cli/bin/tapd");
        // 实体文件（非软链）：归属不明，跳过
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("plain"), "#!/bin/sh\n").unwrap();
        // 目标不含包名段（指回 .bin 同级文件）
        test_symlink(&bin, "weird", "./plain");

        let mut index = DepIndex::new();
        collect_bin_links(&bin, "p1", "项目一", &mut index);
        assert_eq!(
            index.get("esbuild").map(|v| v.as_slice()),
            Some(&[("p1".to_string(), "项目一".to_string())][..])
        );
        assert!(index.contains_key("@anthropic-ai/claude-code"));
        assert!(index.contains_key("vite"), "pnpm 嵌套存储解析出包名");
        assert!(index.contains_key("tapd-cli"));
        assert!(!index.contains_key("plain"), "非软链与无名链不猜");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cargo.toml 声明解析：主表/dev 表入索引、rename 依赖取真实包名、
    /// 其它小节与注释不收
    #[test]
    fn cargo_toml_deps_parse() {
        let dir = temp_project("cargo");
        std::fs::write(
            dir.join("Cargo.toml"),
            r#"
[package]
name = "demo"
version = "0.1.0"

[dependencies]
ripgrep = "14.1"
tauri = { version = "2", features = ["macos-private-api"] }
alias = { version = "1", package = "real-name" } # rename 依赖

[dev-dependencies]
pretty_assertions = "1"

[workspace]
members = []
"#,
        )
        .unwrap();
        let mut index = DepIndex::new();
        collect_cargo_deps(&dir.join("Cargo.toml"), "p2", "Rust 项目", &mut index);
        for pkg in ["ripgrep", "tauri", "real-name", "pretty_assertions"] {
            assert!(index.contains_key(pkg), "缺少 {pkg}");
        }
        assert!(!index.contains_key("alias"), "rename 依赖取真实包名");
        assert!(!index.contains_key("demo"), "package.name 不入依赖索引");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// inline table 跨行（2026-09-29 修复回归锁）：`{ version = "1",\n
    /// features = … }` 的续行不是新键——花括号深度 >0 的行整行跳过，不产生
    /// "features"/"default-features" 假键；闭合后的下一行照常解析
    #[test]
    fn cargo_toml_multiline_inline_table_continuation() {
        let dir = temp_project("cargo-ml");
        std::fs::write(
            dir.join("Cargo.toml"),
            r#"
[dependencies]
serde = { version = "1",
    features = ["derive"] }
tauri = { version = "2",
    default-features = false,
    features = ["macos-private-api"] }
clap = "4"

[dev-dependencies]
pretty_assertions = { version = "1",
    default-features = false }
"#,
        )
        .unwrap();
        let mut index = DepIndex::new();
        collect_cargo_deps(&dir.join("Cargo.toml"), "p3", "跨行项目", &mut index);
        for pkg in ["serde", "tauri", "clap", "pretty_assertions"] {
            assert!(index.contains_key(pkg), "缺少 {pkg}");
        }
        for fake in ["features", "default-features"] {
            assert!(!index.contains_key(fake), "续行不产生假键 {fake}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// build 的目录缺席路径：没有 node_modules/Cargo.toml 的项目安静跳过
    #[test]
    fn build_skips_projects_without_evidence() {
        let dir = temp_project("empty");
        let index = build(&[("p".into(), "空".into(), dir.to_string_lossy().to_string())]);
        assert!(index.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// .bin 条目数上限：畸形巨目录截断在 MAX_BIN_ENTRIES
    #[test]
    fn bin_entries_are_capped() {
        let dir = temp_project("cap");
        let bin = dir.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        for i in 0..MAX_BIN_ENTRIES + 200 {
            test_symlink(&bin, &format!("tool{i}"), "../never-scanned/bin/x");
        }
        let mut index = DepIndex::new();
        collect_bin_links(&bin, "p", "P", &mut index);
        let total: usize = index.values().map(|v| v.len()).sum();
        assert_eq!(total, MAX_BIN_ENTRIES, "条目数被上限截断");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 全链路（attach）：一项目多证据源合并、多项目共享一包、双向挂载的
    /// 形状（工具侧断言见 mod.rs 的引擎级测试）
    #[test]
    fn attach_combines_evidence_sources() {
        let web = temp_project("web");
        test_symlink(
            &web.join("node_modules").join(".bin"),
            "esbuild",
            "../esbuild/bin/esbuild",
        );
        std::fs::write(web.join("Cargo.toml"), "[dependencies]\nripgrep = \"14\"\n").unwrap();
        let rust = temp_project("rust");
        std::fs::write(
            rust.join("Cargo.toml"),
            "[dependencies]\nripgrep = \"14\"\n",
        )
        .unwrap();
        let projects = vec![
            (
                "web".into(),
                "前端".into(),
                web.to_string_lossy().to_string(),
            ),
            (
                "rust".into(),
                "后端".into(),
                rust.to_string_lossy().to_string(),
            ),
        ];

        let index = build(&projects);
        // ripgrep 被两个项目声明：项目列表两条；esbuild 只在前端
        let rg = index.get("ripgrep").unwrap();
        assert_eq!(rg.len(), 2);
        assert!(rg.contains(&("web".into(), "前端".into())));
        assert!(rg.contains(&("rust".into(), "后端".into())));
        assert_eq!(index.get("esbuild").unwrap().len(), 1);

        let mut tools = HashMap::from([(
            "cargo:ripgrep:rg".to_string(),
            CliTool {
                package: Some("ripgrep".into()),
                ..test_tool("cargo:ripgrep:rg", "rg")
            },
        )]);
        let local = attach(&mut tools, &projects);
        assert_eq!(
            tools["cargo:ripgrep:rg"].used_by,
            Some(vec![
                UsedByProject::Project {
                    id: "web".into(),
                    name: "前端".into()
                },
                UsedByProject::Project {
                    id: "rust".into(),
                    name: "后端".into()
                },
            ]),
            "used_by 名称序（码点序——确定性优先于本地化排序），携带稳定 id"
        );
        // 两个项目都命中 rg；esbuild 没有全局清单条目，不出现在项目侧
        assert_eq!(local.len(), 2);
        for p in &local {
            assert_eq!(p.tools.len(), 1);
            assert_eq!(p.tools[0].1, "rg");
        }
        let _ = std::fs::remove_dir_all(&web);
        let _ = std::fs::remove_dir_all(&rust);
    }

    fn test_tool(key: &str, name: &str) -> CliTool {
        CliTool {
            key: key.into(),
            name: name.into(),
            path: format!("/bin/{name}"),
            source: super::super::CliSource::Cargo,
            package: None,
            bins: None,
            version: None,
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            cask: false,
            installed_at_ms: None,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
            login_state: None,
            mcp_servers: None,
            description: None,
            license: None,
            version_history: None,
            used_by: None,
            cli_missing: false,
            attribution: super::super::Attribution::unknown(),
        }
    }
}
