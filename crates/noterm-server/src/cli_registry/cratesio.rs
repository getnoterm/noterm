//! crates.io 适配器：`GET {base}/<crate>` →
//! `{"crate": {"max_stable_version": "…", "description": "…", "license": "…"}}`。
//! crates.io 政策要求请求带 User-Agent（Registry 构造 client 时已统一设置）。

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
            let url = format!("{base}/{pkg}");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = 确认 crate 不存在（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            let bytes = read_body_capped(resp).await?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let class = &body["crate"];
            // 200 却没有版本字段属异常应答 → 失败（不当作"确认不存在"）
            let version = class["max_stable_version"]
                .as_str()
                .or_else(|| class["newest_version"].as_str())?
                .to_string();
            Some(Some(PackageMeta {
                version,
                description: class["description"].as_str().map(str::to_string),
                license: class["license"].as_str().map(str::to_string),
            }))
        }
    })
    .await
}
