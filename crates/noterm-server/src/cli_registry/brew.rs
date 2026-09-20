//! Homebrew 适配器：`GET {base}/<formula>.json` →
//! `{"versions": {"stable": "…"}}`（formulae.brew.sh 官方 API，实测确认）。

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
