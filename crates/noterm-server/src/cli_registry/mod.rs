//! 注册表适配器：CLI 最新版本查询（网络只在这一层）。
//!
//! 架构位置：server 拉回最新版后经 `Engine::set_cli_latest` 写回引擎——
//! 引擎被"告知"结果而从不自己发请求（状态权威源唯一，网络能力在边缘）。
//! 适配器同一治理模式：新源 = 新文件 + [`Registry::fetch_latest`] 分派一支，
//! 调度不动。base URL 可注入——测试指向本地桩，企业镜像环境可用环境变量
//! 覆盖（`NOTERM_NPM_REGISTRY` 等）。
//!
//! 分派键是**版本来源**（`VersionSource`）而不是安装来源（2026-09 定案
//! "安装来源与版本来源解耦"）：npm/pnpm/bun/npx 四种装法共用 npm registry；
//! curl 直装的工具配上仓库地址走 githost；brew/cargo 各归各家 API。

mod brew;
mod cratesio;
mod githost;
mod npm;

use std::collections::HashMap;

use noterm_engine::VersionSource;

/// 单个请求超时：注册表偶发慢不能拖垮整批检查
const REQUEST_TIMEOUT_SECS: u64 = 5;
/// 单源内并发上限：对公共注册表礼貌，也避免长尾
const CONCURRENCY: usize = 4;

pub struct Registry {
    http: reqwest::Client,
    npm_base: String,
    crates_base: String,
    brew_base: String,
    brew_cask_base: String,
    github_api: String,
    github_token: Option<String>,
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
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
            npm_base: env_or("NOTERM_NPM_REGISTRY", "https://registry.npmjs.org"),
            crates_base: env_or("NOTERM_CRATES_API", "https://crates.io/api/v1/crates"),
            brew_base: env_or("NOTERM_BREW_API", "https://formulae.brew.sh/api/formula"),
            brew_cask_base: env_or("NOTERM_BREW_CASK_API", "https://formulae.brew.sh/api/cask"),
            github_api: env_or("NOTERM_GITHUB_API", "https://api.github.com"),
            github_token: std::env::var("NOTERM_GITHUB_TOKEN").ok(),
        }
    }

    /// 测试构造：base 指向本地桩（cask base 默认跟 brew base 同源）
    pub fn with_bases(
        npm_base: impl Into<String>,
        crates_base: impl Into<String>,
        brew_base: impl Into<String>,
    ) -> Self {
        let brew_base = brew_base.into();
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
            npm_base: npm_base.into(),
            crates_base: crates_base.into(),
            brew_cask_base: format!("{}/cask", brew_base.trim_end_matches("/formula")),
            brew_base,
            github_api: "https://api.github.com".into(),
            github_token: None,
        }
    }

    /// 按版本来源查一批目标（包名或仓库身份）的最新版。返回 `ident → Some(最新版)
    /// | None`；查不到/网络失败的值为 None（调用方据此显示"未检查/未知"，
    /// 不阻塞整批）。GitRepo 组的 ident 恒为单个仓库，返回值映射给组内全部键。
    pub async fn fetch_latest(
        &self,
        target: &VersionSource,
        idents: &[String],
    ) -> HashMap<String, Option<String>> {
        match target {
            VersionSource::NpmRegistry => npm::fetch(&self.http, &self.npm_base, idents).await,
            VersionSource::CratesIo => cratesio::fetch(&self.http, &self.crates_base, idents).await,
            VersionSource::BrewApi => brew::fetch(&self.http, &self.brew_base, idents).await,
            VersionSource::BrewCaskApi => {
                brew::fetch_cask(&self.http, &self.brew_cask_base, idents).await
            }
            VersionSource::GitRepo { host, repo } => {
                let found = githost::fetch_latest(
                    &self.http,
                    host,
                    repo,
                    &self.github_api,
                    self.github_token.as_deref(),
                )
                .await;
                idents.iter().map(|i| (i.clone(), found.clone())).collect()
            }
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
