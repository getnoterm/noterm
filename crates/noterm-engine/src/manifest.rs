//! 项目清单识别：从项目目录的清单/入口文件推断启动命令，
//! 服务于"打开已有项目"流程的自动预填（产品文档 模块 B：自动识别模板）。
//!
//! 原则：只做有把握的推断——识别不到就返回 None 留给用户手填，
//! 绝不猜一个大概率错误的命令；结果带来源文件名，UI 标注"已根据 xx 识别，可修改"。

use std::path::Path;

/// 识别结果：预填命令 + 来源清单/入口文件名（供 UI 标注）+ 命中目录（相对查询
/// 目录，"." 表示查询目录本身，容器目录下探时为命中的子目录名）+ 目录技术栈
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DetectedCommand {
    pub command: String,
    pub source: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<crate::stacks::StackInfo>,
    pub dir: String,
    /// 清单里的描述（package.json description / Cargo.toml description；
    /// 缺省回退包名），用作备注预填
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl DetectedCommand {
    fn new(command: &str, source: &str) -> Self {
        Self {
            command: command.to_string(),
            source: source.to_string(),
            stacks: Vec::new(),
            dir: ".".to_string(),
            note: String::new(),
        }
    }

    /// 容器目录下探命中：改写命中目录为子目录名
    fn in_subdir(mut self, name: &str) -> Self {
        self.dir = name.to_string();
        self
    }

    /// 附上目录技术栈（与命令识别同一入口，UI 一站式取用）
    pub fn with_stacks(mut self, dir: &Path) -> Self {
        self.stacks = crate::stacks::detect_stacks(dir);
        self
    }
}

/// 从目录推断启动命令（只看目录本身，不下探子目录）。
/// 优先级：package.json > Cargo.toml > compose > Node/Python 单入口。
/// 容器目录（子项目集合）交给 [`detect_subprojects`] 列举，由用户选择导入。
pub fn detect_command(dir: &Path) -> Option<DetectedCommand> {
    if !dir.is_dir() {
        return None;
    }
    detect_chain(dir).map(|d| d.with_stacks(dir))
}

fn detect_chain(dir: &Path) -> Option<DetectedCommand> {
    detect_package_json(dir)
        .or_else(|| detect_cargo(dir))
        .or_else(|| detect_compose(dir))
        .or_else(|| detect_node_entry(dir))
        .or_else(|| detect_python(dir))
}

/// 容器目录的子项目列举：只扫一层直接子目录，逐个跑识别规则，
/// 返回全部可运行的候选（含相对目录名与各自的目录技术栈），按名称排序。
/// 多少个都如实返回——选择权在用户，不在识别器。
pub fn detect_subprojects(dir: &Path) -> Vec<DetectedCommand> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut hits: Vec<DetectedCommand> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|child| child.is_dir())
        .filter_map(|child| {
            let name = child.file_name()?.to_string_lossy().to_string();
            detect_chain(&child).map(|d| d.in_subdir(&name).with_stacks(&child))
        })
        .collect();
    hits.sort_by(|a, b| a.dir.cmp(&b.dir));
    hits
}

/// package.json：dev 是最常见的本地开发入口，没有 dev 退到 start；
/// 包管理器按锁文件判定（pnpm/yarn/bun），无锁文件退回 npm。
/// 库项目（无 dev/start 脚本）不猜，交回给后续规则或用户手填。
fn detect_package_json(dir: &Path) -> Option<DetectedCommand> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scripts = value.get("scripts")?;

    let pm = if dir.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if dir.join("yarn.lock").is_file() {
        "yarn"
    } else if dir.join("bun.lockb").is_file() || dir.join("bun.lock").is_file() {
        "bun"
    } else {
        "npm"
    };

    // 备注预填：清单 description 优先，缺省回退包名（用户规则：没有描述就取项目名）
    let note = value
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .or_else(|| {
            value
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let build = |cmd: String| {
        let mut d = DetectedCommand::new(&cmd, "package.json");
        d.note = note.clone();
        d
    };
    if scripts.get("dev").is_some() {
        return Some(build(format!("{pm} run dev")));
    }
    if scripts.get("start").is_some() {
        return Some(build(format!("{pm} start")));
    }
    None
}

fn detect_cargo(dir: &Path) -> Option<DetectedCommand> {
    let raw = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    // 轻量扫描 [package] 的 name/description（不引 TOML 依赖，只认行式 "key = \"值\""，
    // 遇到下一个 section 即停）
    let mut name = String::new();
    let mut note = String::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            // [package] 自身不拦，拦到下一个 section（如 [dependencies]）即停
            if t != "[package]" {
                break;
            }
        }
        if let Some(rest) = t
            .strip_prefix("name")
            .map(str::trim)
            .and_then(|r| r.strip_prefix('='))
        {
            let v = rest.trim().trim_matches('"');
            if !v.is_empty() && name.is_empty() {
                name = v.to_string();
            }
        }
        if let Some(rest) = t
            .strip_prefix("description")
            .map(str::trim)
            .and_then(|r| r.strip_prefix('='))
        {
            let v = rest.trim().trim_matches('"');
            if !v.is_empty() && note.is_empty() {
                note = v.to_string();
            }
        }
    }
    let mut d = DetectedCommand::new("cargo run", "Cargo.toml");
    if note.is_empty() {
        note = name;
    }
    d.note = note;
    Some(d)
}

fn detect_compose(dir: &Path) -> Option<DetectedCommand> {
    const NAMES: &[&str] = &[
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    let source = NAMES.iter().find(|n| dir.join(n).is_file()).copied()?;
    Some(DetectedCommand::new("docker compose up", source))
}

/// Node 单入口兜底：无 package.json 的裸 node 服务（server.js 约定）。
/// 与 Python 的 main.py/app.py 兜底对称——只认事实存在的入口文件，不猜参数。
fn detect_node_entry(dir: &Path) -> Option<DetectedCommand> {
    dir.join("server.js")
        .is_file()
        .then(|| DetectedCommand::new("node server.js", "server.js"))
}

/// Python 入口约定：Django（manage.py）优先，其余常见单入口脚本兜底。
/// requirements.txt / pyproject.toml 只证明是 Python 项目，推不出启动命令，不单独构成依据。
fn detect_python(dir: &Path) -> Option<DetectedCommand> {
    let (entry, command) = if dir.join("manage.py").is_file() {
        ("manage.py", "python3 manage.py runserver")
    } else if dir.join("main.py").is_file() {
        ("main.py", "python3 main.py")
    } else if dir.join("app.py").is_file() {
        ("app.py", "python3 app.py")
    } else {
        return None;
    };
    Some(DetectedCommand::new(command, entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static DIR_SEQ: AtomicU32 = AtomicU32::new(0);

    /// 每个用例独立的临时目录（不清理，交给系统 tmp 清扫）
    fn tempdir(tag: &str) -> PathBuf {
        let n = DIR_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("noterm-manifest-{}-{tag}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join(name), content).unwrap();
    }

    #[test]
    fn dev_script_with_lockfile_picks_package_manager() {
        let dir = tempdir("pnpm-dev");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "pnpm-lock.yaml", "");
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "pnpm run dev");
        assert_eq!(d.source, "package.json");
    }

    #[test]
    fn start_script_fallback_defaults_to_npm() {
        let dir = tempdir("npm-start");
        write(
            &dir,
            "package.json",
            r#"{"scripts":{"start":"node app.js"}}"#,
        );
        assert_eq!(detect_command(&dir).unwrap().command, "npm start");
    }

    #[test]
    fn yarn_bun_lockfiles_recognized() {
        let dir = tempdir("bun");
        write(&dir, "package.json", r#"{"scripts":{"dev":"next dev"}}"#);
        write(&dir, "bun.lock", "");
        assert_eq!(detect_command(&dir).unwrap().command, "bun run dev");

        let dir = tempdir("yarn");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "yarn.lock", "");
        assert_eq!(detect_command(&dir).unwrap().command, "yarn run dev");
    }

    #[test]
    fn library_without_dev_or_start_is_not_guessed() {
        let dir = tempdir("npm-lib");
        write(&dir, "package.json", r#"{"scripts":{"build":"tsc"}}"#);
        assert!(detect_command(&dir).is_none());
    }

    #[test]
    fn cargo_and_compose_and_python_entries() {
        let dir = tempdir("cargo");
        write(&dir, "Cargo.toml", "[package]\nname = \"x\"");
        assert_eq!(detect_command(&dir).unwrap().command, "cargo run");

        let dir = tempdir("compose");
        write(&dir, "docker-compose.yml", "services: {}");
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "docker compose up");
        assert_eq!(d.source, "docker-compose.yml");

        let dir = tempdir("django");
        write(&dir, "manage.py", "");
        write(&dir, "requirements.txt", "");
        assert_eq!(
            detect_command(&dir).unwrap().command,
            "python3 manage.py runserver"
        );

        let dir = tempdir("fastapi");
        write(&dir, "main.py", "");
        assert_eq!(detect_command(&dir).unwrap().source, "main.py");
    }

    #[test]
    fn package_json_wins_over_other_manifests() {
        let dir = tempdir("mixed");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&dir, "Cargo.toml", "[package]\nname = \"x\"");
        write(&dir, "main.py", "");
        assert_eq!(detect_command(&dir).unwrap().command, "npm run dev");
    }

    #[test]
    fn note_prefers_description_falls_back_to_pkg_name() {
        let dir = tempdir("note-desc");
        write(
            &dir,
            "package.json",
            r#"{"name":"my-app","description":"A demo app","scripts":{"dev":"vite"}}"#,
        );
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.note, "A demo app");

        // 无 description：回退包名
        let dir = tempdir("note-name");
        write(
            &dir,
            "package.json",
            r#"{"name":"my-app","scripts":{"dev":"vite"}}"#,
        );
        assert_eq!(detect_command(&dir).unwrap().note, "my-app");
    }

    #[test]
    fn cargo_note_from_package_section_only() {
        let dir = tempdir("cargo-note");
        write(
            &dir,
            "Cargo.toml",
            "[package]\nname = \"tailr\"\ndescription = \"tail something\"\n\n[dependencies]\nserde = \"1\"",
        );
        let d = detect_command(&dir).unwrap();
        assert_eq!(d.command, "cargo run");
        assert_eq!(d.note, "tail something");
    }

    #[test]
    fn subprojects_carry_note() {
        let dir = tempdir("container-note");
        let child = dir.join("pkg-a");
        std::fs::create_dir_all(&child).unwrap();
        write(
            &child,
            "package.json",
            r#"{"name":"pkg-a","description":"demo package","scripts":{"dev":"vite"}}"#,
        );
        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].note, "demo package");
    }

    #[test]
    fn missing_dir_or_empty_dir_is_none() {
        assert!(detect_command(Path::new("/nonexistent-noterm-xyz")).is_none());
        assert!(detect_command(&tempdir("empty")).is_none());
    }

    #[test]
    fn subprojects_listed_one_level_with_dir_and_sorted() {
        let dir = tempdir("container");
        let a = dir.join("beta-app");
        let b = dir.join("alpha-rs");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        write(&a, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        write(&a, "pnpm-lock.yaml", "");
        write(&b, "Cargo.toml", "[package]\nname = \"x\"");

        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 2);
        // 按名称排序，且各带相对目录名与自身目录技术栈
        assert_eq!(subs[0].dir, "alpha-rs");
        assert_eq!(subs[0].command, "cargo run");
        assert_eq!(subs[1].dir, "beta-app");
        assert_eq!(subs[1].command, "pnpm run dev");
        assert!(subs[1].stacks.iter().any(|s| s.name == "Node.js"));
    }

    #[test]
    fn subprojects_skip_unrecognizable_children_and_root_detect_stays_root_only() {
        let dir = tempdir("mixed-container");
        let ok = dir.join("talk-demo");
        let junk = dir.join("static-pages");
        std::fs::create_dir_all(&ok).unwrap();
        std::fs::create_dir_all(&junk).unwrap();
        write(&ok, "server.js", "http.createServer()");
        // 根目录自身有清单时不下探：识别的是根，而非子目录
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);

        assert_eq!(detect_command(&dir).unwrap().command, "npm run dev");
        let subs = detect_subprojects(&dir);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].dir, "talk-demo");
        assert_eq!(subs[0].command, "node server.js");
    }
}
