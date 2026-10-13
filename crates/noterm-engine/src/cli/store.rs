//! CLI 域持久化：cache（可全量重建）与 user（人工层，永不重建）两个独立文件。
//!
//! 分离的理由：扫描结果全部可再生，人工标注是唯一需要保护的状态——
//! 两个文件分开，"删 cache 重扫"永远是安全操作。写入走 tmp + rename，
//! 与引擎 projects.json 同一防半档策略。

use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{CliTool, CliUserEntry};

/// 当前存档 schema 版本。加载侧校验：不认识的版本走 [`quarantine`] 隔离
/// 后降级为空——不做跨版本静默混读（字段恰好兼容时语义漂移无告警）。
pub(crate) const FILE_VERSION: u32 = 1;

/// cli-cache.json
#[derive(Debug, Serialize, Deserialize)]
pub struct CliCacheFile {
    pub version: u32,
    pub tools: Vec<CliTool>,
}

/// cli-user.json
#[derive(Debug, Serialize, Deserialize)]
pub struct CliUserFile {
    pub version: u32,
    pub entries: std::collections::HashMap<String, CliUserEntry>,
}

/// cli-action-logs.json（2026-10-05：动作输出留档落盘，终态时机写入；
/// 可再生数据——坏档隔离即可，不设"永不重建"约束）
#[derive(Debug, Serialize, Deserialize)]
pub struct CliActionLogsFile {
    pub version: u32,
    pub logs: std::collections::HashMap<String, super::CliActionLog>,
}

/// 坏档/未知版本隔离：改名 `<原名>.corrupt` 保留现场（尽力而为，失败
/// 忽略——隔离失败不该阻断"降级为空继续服务"）。对齐 projects.json 的
/// .bak 精神：先保住数据再降级，静默覆盖等于永久丢失（user 层是
/// "永不重建"的人工标注）。
pub(crate) fn quarantine(path: &Path) {
    let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
}

/// tmp + rename 原子写（serialize 失败/IO 失败都只返回 Err，不 panic——
/// CLI 域持久化失败不该拖垮任何主流程）
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::other(format!("序列化失败: {e}")))?;
    let tmp = path.with_extension("json.tmp");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Attribution, CliSource};

    #[test]
    fn roundtrip_cache_and_user() {
        let dir = std::env::temp_dir().join(format!("nt-cli-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let cache = CliCacheFile {
            version: FILE_VERSION,
            tools: vec![CliTool {
                key: "brew:gh:gh".into(),
                name: "gh".into(),
                path: "/opt/homebrew/bin/gh".into(),
                source: CliSource::Homebrew,
                package: Some("gh".into()),
                bins: None,
                version: Some("2.97.0".into()),
                latest: Some("2.101.0".into()),
                checked_at_ms: Some(1),
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: Some(1),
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
                attribution: Attribution::unknown(),
            }],
        };
        let user = CliUserFile {
            version: 1,
            entries: [(
                "brew:gh:gh".to_string(),
                CliUserEntry {
                    note: Some("GitHub CLI".into()),
                    attribution: None,
                    ignored: false,
                    pinned: true,
                    check_cmd: None,
                    update_cmd: None,
                    repo_url: None,
                    kind: None,
                },
            )]
            .into_iter()
            .collect(),
        };
        write_json_atomic(&dir.join("cli-cache.json"), &cache).unwrap();
        write_json_atomic(&dir.join("cli-user.json"), &user).unwrap();

        let cache2: CliCacheFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join("cli-cache.json")).unwrap())
                .unwrap();
        let user2: CliUserFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join("cli-user.json")).unwrap())
                .unwrap();
        assert_eq!(cache2.tools.len(), 1);
        assert_eq!(cache2.tools[0].key, "brew:gh:gh");
        assert_eq!(
            user2.entries["brew:gh:gh"].note.as_deref(),
            Some("GitHub CLI")
        );
        assert!(user2.entries["brew:gh:gh"].pinned);
        // tmp 文件不残留
        assert!(!dir.join("cli-cache.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_file_skips_empty_defaults() {
        let entry = CliUserEntry::default();
        let json = serde_json::to_string(&entry).unwrap();
        assert_eq!(json, "{}", "全默认条目序列化为空对象，存档不膨胀");
    }

    /// 旧档兼容（2026-09-29 used_by 形状升级）：P1 循环 B 修复前的
    /// cli-cache.json 里 used_by 是纯名字符串数组——untagged 反序列化收进
    /// Name 形态（id 未知，跳转按名兜底），不拒档不丢数据；同批也能混读
    /// 新旧两种元素形态（additive）
    #[test]
    fn cache_loads_legacy_string_used_by() {
        let json = r#"{
            "version": 1,
            "tools": [{
                "key": "npm:esbuild:esbuild",
                "name": "esbuild",
                "path": "/bin/esbuild",
                "source": "npm",
                "used_by": ["旧档项目", {"id": "p2", "name": "新档项目"}]
            }]
        }"#;
        let cache: CliCacheFile = serde_json::from_str(json).unwrap();
        assert_eq!(cache.tools.len(), 1);
        assert_eq!(
            cache.tools[0].used_by,
            Some(vec![
                crate::cli::UsedByProject::Name("旧档项目".into()),
                crate::cli::UsedByProject::Project {
                    id: "p2".into(),
                    name: "新档项目".into()
                },
            ]),
            "旧名字符串进 Name 形态、新对象进 Project 形态，同批混读"
        );
        assert_eq!(
            cache.tools[0].used_by.as_deref().unwrap()[0].name(),
            "旧档项目"
        );
    }
}
