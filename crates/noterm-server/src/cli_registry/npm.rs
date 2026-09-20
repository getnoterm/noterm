//! npm registry 适配器：`GET {base}/<pkg>/latest` → `{"version": "…"}`。
//! scoped 包的 `/` 需编码为 `%2F`（实测确认）。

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
            let encoded = pkg.replace('/', "%2F");
            let url = format!("{base}/{encoded}/latest");
            let resp = http.get(&url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body: serde_json::Value = resp.json().await.ok()?;
            body["version"].as_str().map(str::to_string)
        }
    })
    .await
}
