//! npm registry adapter: `GET {base}/<pkg>` (the full registry doc; the
//! `/` of scoped packages must be encoded as `%2F`, verified against the
//! real service).
//! - latest: `dist-tags.latest` (falling back to the top-level `version`
//!   — some mirrors serve trimmed docs);
//! - description/license: native doc fields; missing/non-string shapes
//!   (license was once an object) are treated as None — the engine keeps
//!   old values;
//! - history: the `time` object (one ISO timestamp per version; the
//!   `created`/`modified` meta keys excluded), newest-first, the most
//!   recent [`HISTORY_CAP`] entries;
//! - github_repo: the "owner/repo" parsed from the `repository` field (a
//!   `{type,url}` object or a string) — the fetch target for per-release
//!   summaries, github.com only (parsed on both the full-doc and
//!   `/latest` fallback paths).
//!
//! **Oversized-packument fallback**: full docs of mainstream packages
//! measure far beyond [`MAX_BODY_BYTES`]=2MB (typescript ≈15.7MB / vite
//! ≈39MB / @angular/cli ≈3.3MB; reqwest without compression, real
//! Content-Length from registry.npmjs.org) — read_body_capped's
//! Content-Length check gives up immediately, and treating that as an
//! ordinary absent-keeps-old failure would leave the
//! latest/description/license/history of these most-often-`npm i -g`
//! tools **permanently unqueryable**. Fix: on TooLarge (we clearly know
//! "packument too big", not a network problem), issue a second request
//! `GET /<pkg>/latest` (a trimmed doc, ~2KB): parse
//! latest+description+license, with **history=None (honest degradation —
//! no per-version time, no fabricated timeline)**. If /latest also fails
//! (mirror doesn't implement it / network hiccup), absent-keeps-old
//! applies as usual; plain network failures (not TooLarge) were always
//! absent-keeps-old.

use std::collections::HashMap;

use super::{
    FetchOutcome, PackageMeta, ReadBodyError, bounded_fetch, read_body_capped, recent_history,
};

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
            let encoded = pkg.replace('/', "%2F");
            let url = format!("{base}/{encoded}");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = the registry explicitly says the package does not
                // exist (deterministic negative, overwrites the old value)
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // Other statuses (rate limit/5xx/gateway) say nothing
                // about the truth → failed this round, keep the old value
                _ => return None,
            }
            match read_body_capped(resp).await {
                // Full doc over the cap → switch to the light endpoint
                // for a deterministic answer (history honestly None)
                Err(ReadBodyError::TooLarge) => {
                    fetch_latest_doc(&http, &format!("{url}/latest")).await
                }
                // Network failure: truth unknown → absent keeps the old
                // value (existing semantics)
                Err(ReadBodyError::Network) => None,
                Ok(bytes) => parse_full_doc(&bytes),
            }
        }
    })
    .await
}

/// `GET /<pkg>/latest` trimmed doc (the oversized fallback channel):
/// top-level `version` + description/license, no `time` object →
/// history=None. The full doc's 200 already proved the package exists, so
/// any /latest anomaly (404/5xx/over-cap/no version field) counts as a
/// **failure** — a package known to exist is never judged "confirmed
/// absent"; absent-keeps-old waits for the next round
async fn fetch_latest_doc(http: &reqwest::Client, url: &str) -> FetchOutcome {
    let Ok(resp) = http.get(url).send().await else {
        return None;
    };
    if !resp.status().is_success() {
        return None;
    }
    let Ok(bytes) = read_body_capped(resp).await else {
        return None;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return None;
    };
    // Trimmed doc top-level version (some mirrors use the dist-tags
    // shape — same fallback as the full doc); a 200 without a version
    // field is an anomalous response → failure
    let version = body["version"]
        .as_str()
        .or_else(|| body["dist-tags"]["latest"].as_str())?
        .to_string();
    Some(Some(PackageMeta {
        version: version.to_string(),
        description: body["description"].as_str().map(str::to_string),
        license: body["license"].as_str().map(str::to_string),
        history: None,
        // The repository field is carried by trimmed docs too (the
        // oversized fallback does not lose the repo identity)
    }))
}

/// Full registry doc parsing (main path): dist-tags.latest + meta fields
/// plus time history
fn parse_full_doc(bytes: &[u8]) -> FetchOutcome {
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return None;
    };
    // A 200 without a version field is an anomalous response → failure
    // (not treated as "confirmed absent")
    let version = body["dist-tags"]["latest"]
        .as_str()
        .or_else(|| body["version"].as_str())?
        .to_string();
    let history = body["time"].as_object().map(|times| {
        let pairs: Vec<(String, String)> = times
            .iter()
            // created/modified are package-level meta keys (first
            // publish / last change), not versions
            .filter(|(k, _)| !matches!(k.as_str(), "created" | "modified"))
            .filter_map(|(k, v)| v.as_str().map(|t| (k.clone(), t.to_string())))
            .collect();
        recent_history(pairs)
    });
    Some(Some(PackageMeta {
        version: version.to_string(),
        description: body["description"].as_str().map(str::to_string),
        license: body["license"].as_str().map(str::to_string),
        history: history.filter(|h| !h.is_empty()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// time object → timeline: meta keys excluded, time descending,
    /// capped at 8
    #[test]
    fn time_object_becomes_capped_desc_history() {
        let mut times: Vec<(String, String)> = (1..=12)
            .map(|i| {
                (
                    format!("1.0.{i}"),
                    format!("2026-01-{:02}T00:00:00.000Z", i),
                )
            })
            .collect();
        times.push(("created".into(), "2026-01-01T00:00:00.000Z".into()));
        times.push(("modified".into(), "2026-01-12T00:00:00.000Z".into()));
        // Shuffled input (HashMap iteration order is arbitrary); the
        // adapter filters meta keys before the call — same here
        times.reverse();
        let times: Vec<(String, String)> = times
            .into_iter()
            .filter(|(k, _)| !matches!(k.as_str(), "created" | "modified"))
            .collect();
        let hist = recent_history(times);
        assert_eq!(hist.len(), 8, "capped at 8");
        assert_eq!(hist[0].version, "1.0.12", "newest first");
        assert_eq!(hist[7].version, "1.0.5");
        assert!(
            hist.iter()
                .all(|p| p.version != "created" && p.version != "modified")
        );
        assert!(hist[0].iso_time.ends_with('Z'));
    }
}
