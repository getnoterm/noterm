//! 注册表适配器：CLI 最新版本查询（网络只在这一层）。
//!
//! 架构位置：server 拉回最新版后经 `Engine::set_cli_latest` 写回引擎——
//! 引擎被"告知"结果而从不自己发请求（状态权威源唯一，网络能力在边缘）。
//! 三家适配器（npm / crates.io / Homebrew）同一治理模式：新源 = 新文件 +
//! `Registry::fetch_latest` 分派一支，调度不动。base URL 可注入——测试指向
//! 本地桩，企业镜像环境可用环境变量覆盖（`NOTERM_NPM_REGISTRY` 等）。

mod brew;
mod cratesio;
mod npm;

use std::collections::HashMap;

use noterm_engine::CliSource;

/// 单个请求超时：注册表偶发慢不能拖垮整批检查
const REQUEST_TIMEOUT_SECS: u64 = 5;
/// 单源内并发上限：对公共注册表礼貌，也避免长尾
const CONCURRENCY: usize = 4;

pub struct Registry {
    http: reqwest::Client,
    npm_base: String,
    crates_base: String,
    brew_base: String,
}

impl Default for Registry {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Registry {
    /// 生产构造：官方源 + 可选环境变量覆盖（企业镜像场景）
    pub fn from_env() -> Self {
        let env_or =
            |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.to_string());
        Self::with_bases(
            env_or("NOTERM_NPM_REGISTRY", "https://registry.npmjs.org"),
            env_or("NOTERM_CRATES_API", "https://crates.io/api/v1/crates"),
            env_or("NOTERM_BREW_API", "https://formulae.brew.sh/api/formula"),
        )
    }

    /// 测试构造：base 指向本地桩
    pub fn with_bases(
        npm_base: impl Into<String>,
        crates_base: impl Into<String>,
        brew_base: impl Into<String>,
    ) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
            npm_base: npm_base.into(),
            crates_base: crates_base.into(),
            brew_base: brew_base.into(),
        }
    }

    /// 查一批包的最新版。返回 `包名 → Some(最新版) | None`；
    /// 查不到/网络失败的包值为 None（调用方据此显示"未检查/未知"，不阻塞整批）。
    pub async fn fetch_latest(
        &self,
        source: CliSource,
        packages: &[String],
    ) -> HashMap<String, Option<String>> {
        match source {
            CliSource::Npm => npm::fetch(&self.http, &self.npm_base, packages).await,
            CliSource::Cargo => cratesio::fetch(&self.http, &self.crates_base, packages).await,
            CliSource::Homebrew => brew::fetch(&self.http, &self.brew_base, packages).await,
            // 其余来源（pipx/go/独立）没有统一注册表，整批返回 None
            _ => packages.iter().map(|p| (p.clone(), None)).collect(),
        }
    }
}

/// 有界并发执行一批异步请求（每源共用；失败项填 None 不拖垮整批）
pub(crate) async fn bounded_fetch<F, Fut>(
    packages: &[String],
    make: F,
) -> HashMap<String, Option<String>>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Option<String>> + Send + 'static,
{
    let mut set = tokio::task::JoinSet::new();
    let mut out = HashMap::new();
    for pkg in packages {
        let owned = pkg.clone();
        let fut = make(pkg.clone());
        set.spawn(async move { (owned, fut.await) });
        while set.len() >= CONCURRENCY {
            if let Some(Ok((pkg, ver))) = set.join_next().await {
                out.insert(pkg, ver);
            }
        }
    }
    while let Some(Ok((pkg, ver))) = set.join_next().await {
        out.insert(pkg, ver);
    }
    out
}
