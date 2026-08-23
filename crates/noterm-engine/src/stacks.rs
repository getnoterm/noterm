//! 技术栈探测：从项目目录识别语言级栈与清单文件明确锁定的版本。
//!
//! 与清单命令识别（manifest.rs）同一套原则：只读、只做有把握的推断，
//! 探测不到的字段留空，绝不猜。版本仅取"清单明确锁定"的来源
//! （.nvmrc / engines.node / rust-toolchain / requires-python / .python-version），
//! 不做运行时查询——磁盘事实与人机器上装了什么无关。

use std::path::Path;

/// 一个技术栈条目：语言/运行时名 + 可选的锁定版本（如 .nvmrc 内容）
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StackInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl StackInfo {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            version: None,
        }
    }

    pub fn with_version(name: &str, version: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            version: Some(version.into()),
        }
    }
}

/// 探测目录的技术栈。顺序固定：Node.js → Python → Rust → Docker。
pub fn detect_stacks(dir: &Path) -> Vec<StackInfo> {
    if !dir.is_dir() {
        return Vec::new();
    }

    let mut stacks = Vec::new();

    if dir.join("package.json").is_file() {
        let version = read_trimmed_line(&dir.join(".nvmrc"))
            .map(clean_version)
            .or_else(|| package_json_node_version(dir));
        stacks.push(match version {
            Some(v) => StackInfo::with_version("Node.js", v),
            None => StackInfo::new("Node.js"),
        });
    }

    if dir.join("pyproject.toml").is_file()
        || dir.join("requirements.txt").is_file()
        || dir.join("manage.py").is_file()
        || dir.join("main.py").is_file()
        || dir.join("app.py").is_file()
        || dir.join(".python-version").is_file()
    {
        let version = read_trimmed_line(&dir.join(".python-version"))
            .map(clean_version)
            .or_else(|| pyproject_python_version(dir));
        stacks.push(match version {
            Some(v) => StackInfo::with_version("Python", v),
            None => StackInfo::new("Python"),
        });
    }

    if dir.join("Cargo.toml").is_file() {
        let version = rust_toolchain_channel(dir);
        stacks.push(match version {
            Some(v) => StackInfo::with_version("Rust", v),
            None => StackInfo::new("Rust"),
        });
    }

    if dir.join("Dockerfile").is_file() || find_compose(dir).is_some() {
        stacks.push(StackInfo::new("Docker"));
    }

    stacks
}

fn read_trimmed_line(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
}

/// 版本值净化：去行内注释与首尾空白，去单个前导 v（v20 → 20）。
/// 其余内容（lts/iron、^20.9.0 这类区间）原样保留——它们是清单的真实意图。
fn clean_version(raw: String) -> String {
    let no_comment = raw.split('#').next().unwrap_or("").trim();
    let stripped = no_comment
        .strip_prefix('v')
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(no_comment);
    stripped.to_string()
}

/// 约束表达式的 UI 友好化：取首个候选项（"||" 分隔），">=" 转 "≥"
fn polish_constraint(raw: &str) -> String {
    let first = raw.split("||").next().unwrap_or(raw).trim();
    first.replace(">=", "≥")
}

/// package.json engines.node：锁定或建议的 Node 版本
fn package_json_node_version(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let node = value.get("engines")?.get("node")?.as_str()?;
    let polished = polish_constraint(node);
    (!polished.is_empty()).then_some(polished)
}

/// pyproject.toml [project] requires-python
fn pyproject_python_version(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("pyproject.toml")).ok()?;
    let section = raw
        .lines()
        .skip_while(|l| l.trim() != "[project]")
        .skip(1)
        .take_while(|l| !l.trim().starts_with('['));
    for line in section {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "requires-python" {
            let value = value.trim().trim_matches('"').trim_matches('\'').trim();
            let polished = polish_constraint(value);
            return (!polished.is_empty()).then_some(polished);
        }
    }
    None
}

/// rust-toolchain.toml 的 [toolchain] channel，或纯文本 rust-toolchain 首行
fn rust_toolchain_channel(dir: &Path) -> Option<String> {
    let toml_path = dir.join("rust-toolchain.toml");
    if toml_path.is_file() {
        let raw = std::fs::read_to_string(&toml_path).ok()?;
        let section = raw
            .lines()
            .skip_while(|l| l.trim() != "[toolchain]")
            .skip(1)
            .take_while(|l| !l.trim().starts_with('['));
        for line in section {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if key.trim() == "channel" {
                let value = value.trim().trim_matches('"').trim_matches('\'').trim();
                return (!value.is_empty()).then(|| value.to_string());
            }
        }
        return None;
    }
    read_trimmed_line(&dir.join("rust-toolchain"))
}

/// compose 清单文件名（与 manifest.rs 保持同一份约定）
fn find_compose(dir: &Path) -> Option<&'static str> {
    const NAMES: &[&str] = &[
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    NAMES.iter().find(|n| dir.join(n).is_file()).copied()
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
            std::env::temp_dir().join(format!("noterm-stacks-{}-{tag}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join(name), content).unwrap();
    }

    /// 按名取栈（克隆返回，允许直接内联临时列表）
    fn find(stacks: &[StackInfo], name: &str) -> StackInfo {
        stacks.iter().find(|s| s.name == name).unwrap().clone()
    }

    #[test]
    fn empty_dir_has_no_stacks() {
        assert!(detect_stacks(&tempdir("empty")).is_empty());
        assert!(detect_stacks(Path::new("/nonexistent-noterm-xyz")).is_empty());
    }

    #[test]
    fn node_from_package_json_with_nvmrc() {
        let dir = tempdir("nvmrc");
        write(&dir, "package.json", r#"{"name":"x"}"#);
        write(&dir, ".nvmrc", "v20.11.0\n");
        let node = find(&detect_stacks(&dir), "Node.js");
        assert_eq!(node.version.as_deref(), Some("20.11.0"));
    }

    #[test]
    fn node_version_prefers_nvmrc_over_engines() {
        let dir = tempdir("prefer-nvmrc");
        write(&dir, "package.json", r#"{"engines":{"node":">=18"}}"#);
        write(&dir, ".nvmrc", "22.1.0 # comment\n");
        let node = find(&detect_stacks(&dir), "Node.js");
        assert_eq!(node.version.as_deref(), Some("22.1.0"));
    }

    #[test]
    fn node_version_from_engines_constraint() {
        let dir = tempdir("engines");
        write(
            &dir,
            "package.json",
            r#"{"engines":{"node":"^20.9.0 || ^18.0.0"}}"#,
        );
        let node = find(&detect_stacks(&dir), "Node.js");
        assert_eq!(node.version.as_deref(), Some("^20.9.0"));
    }

    #[test]
    fn node_without_locked_version_has_none() {
        let dir = tempdir("node-plain");
        write(&dir, "package.json", r#"{"scripts":{"dev":"vite"}}"#);
        let node = find(&detect_stacks(&dir), "Node.js");
        assert_eq!(node.version, None);
    }

    #[test]
    fn python_from_requirements_with_python_version_file() {
        let dir = tempdir("pyver");
        write(&dir, "requirements.txt", "flask\n");
        write(&dir, ".python-version", "3.12.1\n");
        let py = find(&detect_stacks(&dir), "Python");
        assert_eq!(py.version.as_deref(), Some("3.12.1"));
    }

    #[test]
    fn python_version_from_requires_python() {
        let dir = tempdir("pyproject");
        write(
            &dir,
            "pyproject.toml",
            "[build-system]\nrequires = [\"hatchling\"]\n\n[project]\nname = \"x\"\nrequires-python = \">=3.12\"\n",
        );
        let py = find(&detect_stacks(&dir), "Python");
        assert_eq!(py.version.as_deref(), Some("≥3.12"));
    }

    #[test]
    fn rust_channel_from_toolchain_toml() {
        let dir = tempdir("rust-toml");
        write(&dir, "Cargo.toml", "[package]\nname = \"x\"");
        write(
            &dir,
            "rust-toolchain.toml",
            "[toolchain]\nchannel = \"1.75.0\"\ncomponents = [\"rustfmt\"]\n",
        );
        let rust = find(&detect_stacks(&dir), "Rust");
        assert_eq!(rust.version.as_deref(), Some("1.75.0"));
    }

    #[test]
    fn rust_channel_from_plain_toolchain_file() {
        let dir = tempdir("rust-plain");
        write(&dir, "Cargo.toml", "[package]");
        write(&dir, "rust-toolchain", "stable\n");
        let rust = find(&detect_stacks(&dir), "Rust");
        assert_eq!(rust.version.as_deref(), Some("stable"));
    }

    #[test]
    fn docker_detected_via_dockerfile_and_compose() {
        let dir = tempdir("dockerfile");
        write(&dir, "Dockerfile", "FROM scratch\n");
        assert!(find(&detect_stacks(&dir), "Docker").version.is_none());

        let dir = tempdir("compose");
        write(&dir, "compose.yaml", "services: {}\n");
        assert!(detect_stacks(&dir).iter().any(|s| s.name == "Docker"));
    }

    #[test]
    fn mixed_project_lists_all_stacks_in_order() {
        let dir = tempdir("mixed");
        write(&dir, "package.json", r#"{"engines":{"node":">=20"}}"#);
        write(&dir, "Cargo.toml", "[package]");
        write(&dir, "Dockerfile", "FROM node:20\n");
        let stacks = detect_stacks(&dir);
        let names: Vec<_> = stacks.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Node.js", "Rust", "Docker"]);
        assert_eq!(find(&stacks, "Node.js").version.as_deref(), Some("≥20"));
    }

    #[test]
    fn stack_info_serializes_with_optional_version() {
        let with = StackInfo::with_version("Rust", "stable");
        assert_eq!(
            serde_json::to_string(&with).unwrap(),
            r#"{"name":"Rust","version":"stable"}"#
        );
        let without = StackInfo::new("Docker");
        assert_eq!(
            serde_json::to_string(&without).unwrap(),
            r#"{"name":"Docker"}"#
        );
        let back: StackInfo = serde_json::from_str(r#"{"name":"Docker"}"#).unwrap();
        assert_eq!(back, without);
    }
}
