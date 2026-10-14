//! 注册表适配器：CLI 最新版本查询（网络只在这一层）。
//!
//! 架构位置：server 拉回最新版后经 `Engine::set_cli_latest` 写回引擎——
//! 引擎被"告知"结果而从不自己发请求（状态权威源唯一，网络能力在边缘）。
//! 适配器同一治理模式：新源 = 新文件 + [`Registry::fetch_latest`] 分派一支，
//! 调度不动。base URL 可注入——测试指向本地桩，企业镜像环境可用环境变量
//! 覆盖（`NOTERM_NPM_REGISTRY` 等）。
//!
//! **结果只含确定性答案**（见 [`FetchOutcome`]）：查到 / 确认不存在（404）
//! 才进结果映射；网络失败/应答不可解析的键**缺席**——调用方据此保留引擎里
//! 的旧 latest 与旧 checked_at，失败工具自然获得下次重查。一次 Wi-Fi 抖动
//! 不把已知的最新版抹成"未检查"。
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
/// 单个 HTTP 响应体上限（2 MB）：注册表应答都是小 JSON；异常超大的 body
/// （路由错配/恶意服务）最多耗这么多内存，超出按本次失败处理
pub(crate) const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// 版本历史条数上限：时间线区块 8 条封顶（v6 .tl 形态），适配器在此截断——
/// 减少回填与落盘体积
pub(crate) const HISTORY_CAP: usize = 8;

/// 单包注册表元数据：版本 + additive 的简介/License + 版本历史（npm/
/// crates.io 适配器一并解析；查不到的字段为 None——latest/description/
/// license 由引擎侧按各自语义落值，history 与 latest 同批覆盖）。
/// （GitHub Releases 逐版摘要曾随 P2 加在此，2026-10-13 裁定移除——查新
/// 主路径让位 npm registry 后，摘要是对 GitHub 限流敏感的唯一高频调用，
/// 收益配不上限流与 DNS 污染的双重受害面。）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: String,
    pub description: Option<String>,
    pub license: Option<String>,
    /// 逐版发布历史（(版本, ISO 时间) → 时间倒序前 HISTORY_CAP 条）。
    /// brew 与 git 源没有逐版发布时间，恒 None——不拿安装时间冒充发布时间
    pub history: Option<Vec<noterm_engine::VersionPoint>>,
}

impl PackageMeta {
    /// 只有版本的元数据（githost 等无简介/License/历史通道的源）
    pub fn version_only(version: String) -> Self {
        Self {
            version,
            description: None,
            license: None,
            history: None,
        }
    }
}

/// (版本, ISO 时间) 对 → 时间倒序、版本去重、截前 HISTORY_CAP 条的发布
/// 历史。同源时间字符串格式统一（npm `…Z` 毫秒形 / crates.io `…Z` 微秒形），
/// 字典序即时间序；空输入返回空向量
pub(crate) fn recent_history(pairs: Vec<(String, String)>) -> Vec<noterm_engine::VersionPoint> {
    let mut pairs = pairs;
    pairs.sort_by(|a, b| b.1.cmp(&a.1));
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs.truncate(HISTORY_CAP);
    pairs
        .into_iter()
        .map(|(version, iso_time)| noterm_engine::VersionPoint { version, iso_time })
        .collect()
}

/// 单项查询结果三分：`Some(Some(meta))` = 查到；`Some(None)` = 确认不存在
/// （404 等注册表的明确否定）；`None` = 本次失败（断网/超时/限流/应答不可
/// 解析）——真相未知，调用方必须保留旧值并允许下次重查。
pub(crate) type FetchOutcome = Option<Option<PackageMeta>>;

/// HTTP client 构造：builder 失败（如系统代理环境解析异常）回落默认 client，
/// 绝不 panic——构造点在 GUI 启动与异步命令路径上，panic 会带走整个壳。
/// 直连形态（初始化与测试桩钉死用）；带代理的构造走 [`build_http_with`]
fn build_http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
        // 真·直连：reqwest 不加显式代理时会自动回落进程环境的
        // http_proxy 系——开发机从带代理变量的终端跑测试时，钉死的
        // 直连桩会被环境代理劫走（发往 127.0.0.1 桩的请求改道代理）
        .no_proxy()
        .build()
        .unwrap_or_default()
}

/// 带生效代理的构造（0.9.2）：版本检测请求与终端同通道。no_proxy 例外表
/// 由引擎侧恒补 localhost 三件套——本地桩与回环不受代理影响
fn build_http_with(resolved: &noterm_engine::proxy::ResolvedProxy) -> reqwest::Client {
    let builder = noterm_engine::proxy::apply_to_builder(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS)),
        resolved,
    )
    .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")));
    builder.build().unwrap_or_default()
}

/// 有界读取的失败两分（[`read_body_capped`]）：**超限**（body 本身应答正常，
/// 只是超过 [`MAX_BODY_BYTES`]——调用方明确知道"包太大"，可换轻量端点重试，
/// 见 npm 适配器的 `/latest` 回退）与**网络失败**（发送/流读出错——真相未知，
/// 缺席保旧）。默认处置不变：两种失败对 [`FetchOutcome`] 都是缺席
pub(crate) enum ReadBodyError {
    TooLarge,
    Network,
}

/// 有界读取响应体，替代 `resp.json()` 的无界读入：Content-Length 已知超限
/// 直接放弃（TooLarge）；流式累计中途超限同样放弃（TooLarge）；网络/流读
/// 出错归 Network。是否利用 TooLarge 信号换轻量端点是调用方的决策。
pub(crate) async fn read_body_capped(
    mut resp: reqwest::Response,
) -> Result<Vec<u8>, ReadBodyError> {
    if resp
        .content_length()
        .is_some_and(|len| len as usize > MAX_BODY_BYTES)
    {
        return Err(ReadBodyError::TooLarge);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| ReadBodyError::Network)? {
        if buf.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(ReadBodyError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

pub struct Registry {
    /// 代理感知的 HTTP 客户端缓存（0.9.2）：签名 = 当前生效代理的
    /// [`noterm_engine::proxy::ResolvedProxy::signature`]，签名变了就地重建
    /// ——设置 → 网络改代理热生效，不必重启或换 Registry。测试构造
    /// （[`Registry::with_bases`]）以 [`PINNED`] 签名钉死直连客户端：本地
    /// 桩绝不能被机器上的代理环境劫走
    http_cache: std::sync::Mutex<(String, reqwest::Client)>,
    npm_base: String,
    crates_base: String,
    brew_base: String,
    brew_cask_base: String,
    github_api: String,
    github_token: Option<String>,
}

/// 测试构造的钉死签名前缀：真签名以来源枚举 Debug（`ShellEnv` 等）开头，
/// 撞不上这个前缀 → with_bases 的客户端永不因环境变化重建
const PINNED: &str = "\u{0}pinned";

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
            http_cache: std::sync::Mutex::new((String::new(), build_http())),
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
            http_cache: std::sync::Mutex::new((PINNED.to_string(), build_http())),
            npm_base: npm_base.into(),
            crates_base: crates_base.into(),
            brew_cask_base: format!("{}/cask", brew_base.trim_end_matches("/formula")),
            brew_base,
            github_api: "https://api.github.com".into(),
            github_token: None,
        }
    }

    /// 当前该用的 HTTP 客户端：按生效代理签名缓存，签名变化（设置改了
    /// 代理/环境代理翻转）就地重建。reqwest::Client 内部是 Arc，clone 廉价
    pub(crate) async fn http(&self) -> reqwest::Client {
        // 测试桩（PINNED）在解析前短路：不碰全局代理状态、不起真 shell——
        // 钉死直连正是本地桩要的客户端
        {
            let guard = self.http_cache.lock().unwrap_or_else(|e| e.into_inner());
            if guard.0 == PINNED {
                return guard.1.clone();
            }
        }
        let resolved = noterm_engine::proxy::resolve_current().await;
        let sig = resolved.signature();
        let mut guard = self.http_cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0 == sig {
            return guard.1.clone();
        }
        let client = build_http_with(&resolved);
        *guard = (sig, client.clone());
        client
    }

    /// 测试构造的链式补充：GitHub API base 也指向本地桩（默认真连
    /// api.github.com；GitRepo 版本来源的桩测试需要盖掉它）
    pub fn with_github_api(mut self, api: impl Into<String>) -> Self {
        self.github_api = api.into();
        self
    }

    /// 按版本来源查一批目标（包名或仓库身份）的最新版与元数据。返回
    /// `ident → 元数据` 的映射**只含确定性答案**：`Some(meta)` = 查到；
    /// `None` = 确认不存在（404 等明确否定）。**查询失败的键不在映射里**——
    /// 调用方据此保留旧 latest 与旧 checked_at，失败工具不受 TTL 阻塞、
    /// 下次检查自然重查。GitRepo 组的 ident 恒为单个仓库，确定性答案映射
    /// 给组内全部键（整组失败 = 全部缺席）。
    pub async fn fetch_latest(
        &self,
        target: &VersionSource,
        idents: &[String],
    ) -> HashMap<String, Option<PackageMeta>> {
        // 每批解析一次当前代理（签名缓存内部消化，shell dump 走 TTL）
        let http = self.http().await;
        match target {
            VersionSource::NpmRegistry => npm::fetch(&http, &self.npm_base, idents).await,
            VersionSource::CratesIo => cratesio::fetch(&http, &self.crates_base, idents).await,
            VersionSource::BrewApi => brew::fetch(&http, &self.brew_base, idents).await,
            VersionSource::BrewCaskApi => {
                brew::fetch_cask(&http, &self.brew_cask_base, idents).await
            }
            VersionSource::GitRepo { host, repo } => {
                match githost::fetch_latest(
                    &http,
                    host,
                    repo,
                    &self.github_api,
                    self.github_token.as_deref(),
                )
                .await
                {
                    // 确定性答案才广播给组内全部键；整组失败 = 全部缺席（保留旧值待重查）
                    Some(value) => idents
                        .iter()
                        .map(|i| (i.clone(), Some(PackageMeta::version_only(value.clone()))))
                        .collect(),
                    None => HashMap::new(),
                }
            }
        }
    }
}

/// 有界并发执行一批异步请求（每源共用）。单项产出 [`FetchOutcome`]：
/// 确定性答案才进结果映射，失败项缺席——既不拖垮整批，也不抹掉旧值。
pub(crate) async fn bounded_fetch<F, Fut>(
    packages: &[String],
    make: F,
) -> HashMap<String, Option<PackageMeta>>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = FetchOutcome> + Send + 'static,
{
    let mut set = tokio::task::JoinSet::new();
    let mut out = HashMap::new();
    for pkg in packages {
        let owned = pkg.clone();
        let fut = make(pkg.clone());
        set.spawn(async move { (owned, fut.await) });
        while set.len() >= CONCURRENCY {
            // Some(value) 同时接住两种确定性答案：查到（value=Some）与确认
            // 不存在（value=None，404）；外层 None = 本次失败 → 缺席（保留
            // 旧值待重查），不进映射
            if let Some(Ok((pkg, Some(value)))) = set.join_next().await {
                out.insert(pkg, value);
            }
        }
    }
    // 收尾必须先接住全部 join 结果再按模式过滤——直接 `while let Some(Ok(
    // (pkg, Some(v))))` 会在撞到第一个失败项时终止循环，其后完成的成功项
    // 全部丢失（结果随任务完成顺序漂移，实测踩过）
    while let Some(joined) = set.join_next().await {
        if let Ok((pkg, Some(value))) = joined {
            out.insert(pkg, value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// bounded_fetch 三态单测：Some(Some) 查到 / Some(None) 确认不存在（404，
    /// 必须以 None 值进映射） / None 失败（缺席）——上层据此保旧值
    #[tokio::test]
    async fn bounded_fetch_three_state() {
        let pkgs: Vec<String> = ["hit", "gone", "fail"].map(str::to_string).to_vec();
        let out = bounded_fetch(&pkgs, |p| async move {
            match p.as_str() {
                "hit" => Some(Some(PackageMeta {
                    version: "1.0.0".to_string(),
                    description: Some("demo".to_string()),
                    license: Some("MIT".to_string()),
                    history: None,
                })),
                "gone" => Some(None),
                _ => None,
            }
        })
        .await;
        let hit = out.get("hit").cloned().flatten().expect("查到的必须在场");
        assert_eq!(hit.version, "1.0.0");
        assert_eq!(hit.description.as_deref(), Some("demo"));
        assert_eq!(hit.license.as_deref(), Some("MIT"));
        assert_eq!(out.get("gone"), Some(&None), "确认不存在必须以 None 值在场");
        assert_eq!(out.get("fail"), None, "失败必须缺席");
    }
}
