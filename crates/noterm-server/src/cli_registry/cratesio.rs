//! crates.io adapter: `GET {base}/<crate>` →
//! `{"crate": {"max_stable_version": "…", "description": "…", "license": "…"},
//!    "versions": [{"num": "…", "created_at": "…"}, …]}`.
//! crates.io policy requires a User-Agent on requests (set uniformly
//! when the Registry builds its client). The versions array's (num,
//! created_at) pairs are the per-release history — newest-first, the
//! most recent [`HISTORY_CAP`] entries (array order is not assumed;
//! sorted by created_at).

use std::collections::HashMap;

use super::{PackageMeta, bounded_fetch, read_body_capped, recent_history};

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
                // 404 = the crate is confirmed absent (deterministic
                // negative, overwrites the old value)
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // Other statuses (rate limit/5xx/gateway) say nothing
                // about the truth → failed this round, keep the old value
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let class = &body["crate"];
            // A 200 without a version field is an anomalous response →
            // failure (not treated as "confirmed absent")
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
                // repository is a plain string URL (crates.io API shape);
                // normalization logic is shared with npm (github.com only)
            }))
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// versions array → timeline: created_at descending (input is
    /// shuffled), capped at 8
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
        assert_eq!(hist[0].version, "0.10.0", "newest first");
        assert_eq!(hist[7].version, "0.3.0");
    }
}
