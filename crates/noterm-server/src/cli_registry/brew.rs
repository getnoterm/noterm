//! Homebrew adapter: `GET {base}/<formula>.json` →
//! `{"versions": {"stable": "…"}, "desc": "…", "license": "…"}`
//! (the official formulae.brew.sh API, verified against the real
//! service).
//! Casks use the sister endpoint `/api/cask/<token>.json` with the
//! version field (falling back to the legacy versions.stable), and
//! comma-packed build numbers normalized the same way as the scanner.
//! The cask API has no desc/license fields — treated as None; the engine
//! keeps old values.

use std::collections::HashMap;

use super::{PackageMeta, bounded_fetch, read_body_capped};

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
            let url = format!("{base}/{pkg}.json");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = the formula is confirmed absent (deterministic
                // negative, overwrites the old value)
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // Other statuses (rate limit/5xx/gateway) say nothing
                // about the truth → failed this round, keep the old value
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            // A 200 without the stable field is an anomalous response →
            // failure (not treated as "confirmed absent").
            // The brew formula API has no per-release timestamps
            // (versions carries only current slots like stable/devel) —
            // history is always None and the frontend renders no timeline
            // (honest degradation)
            Some(Some(PackageMeta {
                version: body["versions"]["stable"].as_str()?.to_string(),
                description: body["desc"].as_str().map(str::to_string),
                license: body["license"].as_str().map(str::to_string),
                history: None,
                // The brew API has no reliable repository field
                // (per-release summaries are out of scope)
            }))
        }
    })
    .await
}

pub(crate) async fn fetch_cask(
    http: &reqwest::Client,
    base: &str,
    tokens: &[String],
) -> HashMap<String, Option<PackageMeta>> {
    let http = http.clone();
    let base = base.to_string();
    bounded_fetch(tokens, move |pkg| {
        let http = http.clone();
        let base = base.clone();
        async move {
            let url = format!("{base}/{pkg}.json");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = the cask is confirmed absent (deterministic
                // negative, overwrites the old value)
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // Other statuses (rate limit/5xx/gateway) say nothing
                // about the truth → failed this round, keep the old value
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            // A 200 without a version field is an anomalous response →
            // failure (not treated as "confirmed absent")
            let raw = body["version"]
                .as_str()
                .or_else(|| body["versions"]["stable"].as_str())?;
            Some(Some(PackageMeta {
                version: raw.split(',').next().unwrap_or(raw).to_string(),
                description: None,
                license: None,
                history: None,
            }))
        }
    })
    .await
}
