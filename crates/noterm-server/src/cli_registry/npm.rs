//! npm registry 适配器：`GET {base}/<pkg>`（完整 registry doc；scoped 包的
//! `/` 需编码为 `%2F`，实测确认）。
//! - latest：`dist-tags.latest`（兜底顶层 `version`——个别镜像的裁剪 doc）；
//! - description/license：doc 固有字段，缺失/非字符串形态（license 曾有对象
//!   形态）按 None 处理——引擎侧保旧值；
//! - history：`time` 对象（每版本一个 ISO 时间；排除 `created`/`modified`
//!   元键）按时间倒序取最近 [`HISTORY_CAP`] 条；
//! - github_repo：`repository` 字段（`{type,url}` 对象或字符串）解析出的
//!   "owner/repo"（P2 每版摘要的拉取目标，只认 github.com——完整 doc 与
//!   `/latest` 回退通道都解析）。
//!
//! **超大 packument 回退**（2026-09-29 修复）：主流包的完整 doc 实测远超
//! [`MAX_BODY_BYTES`]=2MB（typescript ≈15.7MB / vite ≈39MB / @angular/cli
//! ≈3.3MB，reqwest 未开压缩，registry.npmjs.org 实测 Content-Length）——
//! read_body_capped 的 Content-Length 检查直接放弃，若按普通失败缺席保旧，
//! 这些最常 `npm i -g` 的工具的 latest/description/license/history **永远
//! 查不到**。修复：超限（明确知道"包太大"而非网络问题）时二次请求
//! `GET /<pkg>/latest`（缩略文档，2KB 级）：解析 latest+description+license，
//! **history=None（诚实降级——拿不到逐版 time 就不渲染时间线，不冒充）**。
//! /latest 也失败（镜像不实现/网络抖动）仍走缺席保旧；网络失败（非超限）
//! 一直是缺席保旧。

use std::collections::HashMap;

use super::{
    FetchOutcome, PackageMeta, ReadBodyError, bounded_fetch, github_repo_from_field,
    read_body_capped, recent_history,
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
                // 404 = 注册表明确说没有这个包（确定性否定，覆盖旧值）
                reqwest::StatusCode::NOT_FOUND => return Some(None),
                s if s.is_success() => {}
                // 其余状态（限流/5xx/网关）说不清真相 → 本次失败，保留旧值
                _ => return None,
            }
            match read_body_capped(resp).await {
                // 完整 doc 超限 → 换轻量端点拿确定性答案（history 诚实为 None）
                Err(ReadBodyError::TooLarge) => {
                    fetch_latest_doc(&http, &format!("{url}/latest")).await
                }
                // 网络失败：真相未知 → 缺席保旧（同既有语义）
                Err(ReadBodyError::Network) => None,
                Ok(bytes) => parse_full_doc(&bytes),
            }
        }
    })
    .await
}

/// `GET /<pkg>/latest` 缩略文档（超限回退通道）：顶层 `version` +
/// description/license，无 `time` 对象 → history=None。完整 doc 已 200 证明
/// 包存在，/latest 异常（404/5xx/超限/无版本字段）都按**失败**处理——不把
/// 已知存在的包判成"确认不存在"，缺席保旧待下轮重查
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
    // 缩略文档顶层 version（个别镜像 dist-tags 形态兜底，同完整 doc 口径）；
    // 200 却没有版本字段属异常应答 → 失败
    let version = body["version"]
        .as_str()
        .or_else(|| body["dist-tags"]["latest"].as_str())?
        .to_string();
    Some(Some(PackageMeta {
        version: version.to_string(),
        description: body["description"].as_str().map(str::to_string),
        license: body["license"].as_str().map(str::to_string),
        history: None,
        // repository 字段缩略文档同样携带（超大包回退通道不丢仓库身份）
        github_repo: repository_field(&body),
        release_notes: None,
    }))
}

/// packument 的 `repository` 字段 → "owner/repo"（只认 github.com；对象取
/// url、字符串直用——字段两种合法形态；git+/ssh:// 前缀与 .git 尾由
/// `github_repo_from_field` 统一归一）
fn repository_field(body: &serde_json::Value) -> Option<String> {
    let raw = match &body["repository"] {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Object(o) => o.get("url")?.as_str()?,
        _ => return None,
    };
    github_repo_from_field(raw)
}

/// 完整 registry doc 解析（主路径）：dist-tags.latest + 元字段 + time 历史
fn parse_full_doc(bytes: &[u8]) -> FetchOutcome {
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return None;
    };
    // 200 却没有版本字段属异常应答 → 失败（不当作"确认不存在"）
    let version = body["dist-tags"]["latest"]
        .as_str()
        .or_else(|| body["version"].as_str())?
        .to_string();
    let history = body["time"].as_object().map(|times| {
        let pairs: Vec<(String, String)> = times
            .iter()
            // created/modified 是包级元键（首次发布/最后变更），不是版本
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
        github_repo: repository_field(&body),
        release_notes: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// time 对象 → 时间线：排除元键、时间倒序、8 条封顶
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
        // 乱序输入（HashMap 迭代序不定）；适配器在调用前已滤掉元键，这里同款
        times.reverse();
        let times: Vec<(String, String)> = times
            .into_iter()
            .filter(|(k, _)| !matches!(k.as_str(), "created" | "modified"))
            .collect();
        let hist = recent_history(times);
        assert_eq!(hist.len(), 8, "8 条封顶");
        assert_eq!(hist[0].version, "1.0.12", "最新在前");
        assert_eq!(hist[7].version, "1.0.5");
        assert!(
            hist.iter()
                .all(|p| p.version != "created" && p.version != "modified")
        );
        assert!(hist[0].iso_time.ends_with('Z'));
    }
}
