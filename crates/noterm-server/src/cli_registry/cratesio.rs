//! crates.io 适配器：`GET {base}/<crate>` →
//! `{"crate": {"max_stable_version": "…", "newest_version": "…"}}`。
//! crates.io 政策要求请求带 User-Agent（Registry 构造 client 时已统一设置）。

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
            let url = format!("{base}/{pkg}");
            let resp = http.get(&url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body: serde_json::Value = resp.json().await.ok()?;
            let class = &body["crate"];
            class["max_stable_version"]
                .as_str()
                .or_else(|| class["newest_version"].as_str())
                .map(str::to_string)
        }
    })
    .await
}
