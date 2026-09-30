//! Homebrew 适配器：`GET {base}/<formula>.json` →
//! `{"versions": {"stable": "…"}, "desc": "…", "license": "…"}`
//! （formulae.brew.sh 官方 API，实测确认）。
//! cask 走姊妹端点 `/api/cask/<token>.json`，version 字段（旧字段
//! versions.stable 兜底），逗号重打包序号与扫描侧同口径归一。cask API
//! 没有 desc/license 字段——按 None 处理，引擎侧保旧值。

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
                // 404 = 确认 formula 不存在（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            // 200 却没有 stable 字段属异常应答 → 失败（不当作"确认不存在"）
            // brew formula API 无逐版发布时间（versions 只有 stable/devel
            // 等当前位）——history 恒 None，前端不渲染时间线（诚实降级）
            Some(Some(PackageMeta {
                version: body["versions"]["stable"].as_str()?.to_string(),
                description: body["desc"].as_str().map(str::to_string),
                license: body["license"].as_str().map(str::to_string),
                history: None,
                // brew API 无可靠 repository 字段（P2 范围裁定不做摘要）
                github_repo: None,
                release_notes: None,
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
                // 404 = 确认 cask 不存在（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            let bytes = read_body_capped(resp).await.ok()?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            // 200 却没有版本字段属异常应答 → 失败（不当作"确认不存在"）
            let raw = body["version"]
                .as_str()
                .or_else(|| body["versions"]["stable"].as_str())?;
            Some(Some(PackageMeta {
                version: raw.split(',').next().unwrap_or(raw).to_string(),
                description: None,
                license: None,
                history: None,
                github_repo: None,
                release_notes: None,
            }))
        }
    })
    .await
}
