//! npm registry 适配器：`GET {base}/<pkg>`（完整 registry doc；scoped 包的
//! `/` 需编码为 `%2F`，实测确认）。
//! - latest：`dist-tags.latest`（兜底顶层 `version`——个别镜像的裁剪 doc）；
//! - description/license：doc 固有字段，缺失/非字符串形态（license 曾有对象
//!   形态）按 None 处理——引擎侧保旧值；
//! - history：`time` 对象（每版本一个 ISO 时间；排除 `created`/`modified`
//!   元键）按时间倒序取最近 [`HISTORY_CAP`] 条。
//!
//! 完整 doc 比 `/latest` 缩略文档大（含全部版本元数据与 readme），巨型包
//! （千版级）可能撞 2MB 响应上限——按本次失败处理（保旧值待重查），不是
//! 数据损坏；全局 CLI 安装场景里这种包是少数。

use std::collections::HashMap;

use super::{PackageMeta, bounded_fetch, read_body_capped, recent_history};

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
            let bytes = read_body_capped(resp).await?;
            let body: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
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
                version,
                description: body["description"].as_str().map(str::to_string),
                license: body["license"].as_str().map(str::to_string),
                history: history.filter(|h| !h.is_empty()),
            }))
        }
    })
    .await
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
