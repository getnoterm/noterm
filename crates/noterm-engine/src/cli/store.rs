//! CLI-domain persistence: two separate files — cache (fully rebuildable)
//! and user (the manual layer, never rebuilt).
//!
//! Why the split: scan results are entirely regenerable, while manual
//! annotations are the only state that needs protection — with the two files
//! apart, "delete cache and rescan" is always a safe operation. Writes go
//! through tmp + rename, the same torn-file protection as the engine's
//! projects.json.

use std::io::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{CliTool, CliUserEntry};

/// Current archive schema version. Checked on load: unrecognized versions go
/// through [`quarantine`] and degrade to empty — no silent cross-version
/// mixed reads (when fields happen to stay compatible, semantic drift would
/// go unreported).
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

/// cli-action-logs.json: persisted action output, written at terminal-state
/// moments; regenerable data — quarantining a corrupt file is enough, no
/// "never rebuild" constraint
#[derive(Debug, Serialize, Deserialize)]
pub struct CliActionLogsFile {
    pub version: u32,
    pub logs: std::collections::HashMap<String, super::CliActionLog>,
}

/// Quarantine for corrupt files / unknown versions: renamed to
/// `<original>.corrupt` to preserve the scene (best effort, failures ignored
/// — a failed quarantine must not block "degrade to empty and keep
/// serving"). Aligned with the .bak spirit of projects.json: save the data
/// before degrading; silently overwriting it means permanent loss (the user
/// layer holds "never rebuilt" manual annotations).
pub(crate) fn quarantine(path: &Path) {
    let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
}

/// Atomic tmp + rename write (serialize failure / IO failure both just
/// return Err, never panic — a CLI-domain persistence failure must not take
/// down any main flow)
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::other(format!("serialization failed: {e}")))?;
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
        // No tmp file left behind
        assert!(!dir.join("cli-cache.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_file_skips_empty_defaults() {
        let entry = CliUserEntry::default();
        let json = serde_json::to_string(&entry).unwrap();
        assert_eq!(
            json, "{}",
            "all-default entry serializes to an empty object, archive stays lean"
        );
    }

    /// Legacy-archive compatibility for the used_by shape upgrade: old
    /// cli-cache.json files store used_by as a plain array of name strings —
    /// untagged deserialization takes them into the Name variant (id unknown,
    /// navigation falls back by name), neither rejecting the file nor losing
    /// data; old and new element shapes can also be mixed in one array
    /// (additive)
    #[test]
    fn cache_loads_legacy_string_used_by() {
        let json = r#"{
            "version": 1,
            "tools": [{
                "key": "npm:esbuild:esbuild",
                "name": "esbuild",
                "path": "/bin/esbuild",
                "source": "npm",
                "used_by": ["legacy-project", {"id": "p2", "name": "modern-project"}]
            }]
        }"#;
        let cache: CliCacheFile = serde_json::from_str(json).unwrap();
        assert_eq!(cache.tools.len(), 1);
        assert_eq!(
            cache.tools[0].used_by,
            Some(vec![
                crate::cli::UsedByProject::Name("legacy-project".into()),
                crate::cli::UsedByProject::Project {
                    id: "p2".into(),
                    name: "modern-project".into()
                },
            ]),
            "legacy name strings land in the Name variant, new objects in Project, mixed in one batch"
        );
        assert_eq!(
            cache.tools[0].used_by.as_deref().unwrap()[0].name(),
            "legacy-project"
        );
    }
}
