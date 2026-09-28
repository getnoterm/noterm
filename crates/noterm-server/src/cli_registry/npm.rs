//! npm registry 适配器：`GET {base}/<pkg>/latest` →
//! `{"version": "…", "description": "…", "license": "…"}`。
//! scoped 包的 `/` 需编码为 `%2F`（实测确认）。description/license 是
//! `/latest` 缩略文档的固有字段（Agents 模块 P0 起解析）；缺失/非字符串
//! 形态（license 曾有对象形态）按 None 处理——引擎侧保旧值。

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
            let encoded = pkg.replace('/', "%2F");
            let url = format!("{base}/{encoded}/latest");
            let resp = http.get(&url).send().await.ok()?;
            match resp.status() {
                // 404 = 注册表明确说没有这个包（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            let bytes = read_body_capped(resp).await?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            // 200 却没有 version 字段属异常应答 → 失败（不当作"确认不存在"）
            Some(Some(PackageMeta {
                version: body["version"].as_str()?.to_string(),
                description: body["description"].as_str().map(str::to_string),
                license: body["license"].as_str().map(str::to_string),
            }))
        }
    })
    .await
}
