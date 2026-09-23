//! Homebrew 适配器：`GET {base}/<formula>.json` →
//! `{"versions": {"stable": "…"}}`（formulae.brew.sh 官方 API，实测确认）。
//! cask 走姊妹端点 `/api/cask/<token>.json`，version 字段（旧字段
//! versions.stable 兜底），逗号重打包序号与扫描侧同口径归一。

use std::collections::HashMap;

use super::bounded_fetch;

pub(crate) async fn fetch(
    http: &reqwest::Client,
    base: &str,
    packages: &[String],
) -> HashMap<String, Option<String>> {
    let http = http.clone();
    let base = base.to_string();
    bounded_fetch(packages, move |pkg| {
        let http = http.clone();
        let base = base.clone();
        async move {
            let url = format!("{base}/{pkg}.json");
            let resp = http.get(&url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body: serde_json::Value = resp.json().await.ok()?;
            body["versions"]["stable"].as_str().map(str::to_string)
        }
    })
    .await
}

pub(crate) async fn fetch_cask(
    http: &reqwest::Client,
    base: &str,
    tokens: &[String],
) -> HashMap<String, Option<String>> {
    let http = http.clone();
    let base = base.to_string();
    bounded_fetch(tokens, move |pkg| {
        let http = http.clone();
        let base = base.clone();
        async move {
            let url = format!("{base}/{pkg}.json");
            let resp = http.get(&url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body: serde_json::Value = resp.json().await.ok()?;
            let raw = body["version"]
                .as_str()
                .or_else(|| body["versions"]["stable"].as_str())?;
            Some(raw.split(',').next().unwrap_or(raw).to_string())
        }
    })
    .await
}
