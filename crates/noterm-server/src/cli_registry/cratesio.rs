//! crates.io 适配器：`GET {base}/<crate>` →
//! `{"crate": {"max_stable_version": "…", "description": "…", "license": "…"},
//!    "versions": [{"num": "…", "created_at": "…"}, …]}`。
//! crates.io 政策要求请求带 User-Agent（Registry 构造 client 时已统一设置）。
//! versions 数组的 (num, created_at) 即逐版发布历史——时间倒序取最近
//! [`HISTORY_CAP`] 条（数组顺序不假设，按 created_at 排）。

use std::collections::HashMap;

use super::{PackageMeta, bounded_fetch, github_repo_from_field, read_body_capped, recent_history};

pub(crate) async fn fetch(
    http: &reqwest::Client,
    base: &str,
    packages: &[String],
) -> HashMap<String, Option<PackageMeta>> {
    let http = http.clone();
    let base = base.to_string();
    bounded_fetch(packages, move |pkg| {
        let http = http.clone();
        let base = base.clone();
        async move {
            let url = format!("{base}/{pkg}");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = 确认 crate 不存在（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let class = &body["crate"];
            // 200 却没有版本字段属异常应答 → 失败（不当作"确认不存在"）
            let version = class["max_stable_version"]
                .as_str()
                .or_else(|| class["newest_version"].as_str())?
                .to_string();
            let history = body["versions"].as_array().map(|versions| {
                let pairs: Vec<(String, String)> = versions
                    .iter()
                    .filter_map(|v| {
                        Some((
                            v["num"].as_str()?.to_string(),
                            v["created_at"].as_str()?.to_string(),
                        ))
                    })
                    .collect();
                recent_history(pairs)
            });
            Some(Some(PackageMeta {
                version,
                description: class["description"].as_str().map(str::to_string),
                license: class["license"].as_str().map(str::to_string),
                history: history.filter(|h| !h.is_empty()),
                // repository 是纯字符串 URL（crates.io API 形态），归一逻辑
                // 与 npm 共用（只认 github.com）
                github_repo: class["repository"]
                    .as_str()
                    .and_then(github_repo_from_field),
                release_notes: None,
            }))
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// versions 数组 → 时间线：created_at 倒序（输入乱序）、8 条封顶
    #[test]
    fn versions_array_becomes_capped_desc_history() {
        let mut pairs: Vec<(String, String)> = (1..=10)
            .map(|i| {
                (
                    format!("0.{i}.0"),
                    format!("2026-02-{:02}T08:00:00.123456Z", i),
                )
            })
            .collect();
        pairs.reverse();
        let hist = recent_history(pairs);
        assert_eq!(hist.len(), 8);
        assert_eq!(hist[0].version, "0.10.0", "最新在前");
        assert_eq!(hist[7].version, "0.3.0");
    }
}
