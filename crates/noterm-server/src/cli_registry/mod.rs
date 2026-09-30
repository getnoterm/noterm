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

/// 单包注册表元数据：版本 + additive 的简介/License + 版本历史（P1 循环 B
/// 起 npm/crates.io 适配器一并解析；查不到的字段为 None——latest/description/
/// license 由引擎侧按各自语义落值，history 与 latest 同批覆盖）。P2 起加
/// GitHub 仓库身份与每版 release 摘要（范围裁定：只做 GitHub——npm
/// repository 字段 / crates.io repository / GitRepo{GitHub} 可确定仓库；
/// CNB 与通用 git 主机无统一 releases API，诚实降级，摘要缺席不阻塞时间线）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: String,
    pub description: Option<String>,
    pub license: Option<String>,
    /// 逐版发布历史（(版本, ISO 时间) → 时间倒序前 HISTORY_CAP 条）。
    /// brew 与 git 源没有逐版发布时间，恒 None——不拿安装时间冒充发布时间
    pub history: Option<Vec<noterm_engine::VersionPoint>>,
    /// 注册表 repository 字段解析出的 GitHub 仓库（规范化 "owner/repo"）——
    /// 每版摘要的拉取目标。None = 无 GitHub 仓库可定位
    pub github_repo: Option<String>,
    /// GitHub Releases 逐版摘要（与 history 版本交集后才保留——不做无
    /// history 的摘要）。None = 缺席（无 release/限流/仓库无 history）
    pub release_notes: Option<Vec<noterm_engine::ReleaseNote>>,
}

impl PackageMeta {
    /// 只有版本的元数据（githost 等无简介/License/历史通道的源）
    pub fn version_only(version: String) -> Self {
        Self {
            version,
            description: None,
            license: None,
            history: None,
            github_repo: None,
            release_notes: None,
        }
    }
}

/// 注册表 repository 字段 → 规范化 "owner/repo"（**只认 github.com**）。
/// 吃 {type,url} 对象的 url 与裸字符串、`git+https://` 前缀、`.git` 尾、
/// 深路径截断（复用引擎 `parse_repo_url` 的宽容解析）；`git+ssh://` 剥前缀
/// 后走同一解析。CNB/自建 host 与无 host 的 shorthand（"owner/repo"）不认
/// ——前者无 releases API 可用，后者无法确认就是 GitHub；`github:owner/repo`
/// 前缀 shorthand 例外（前缀本身即 GitHub 声明）
pub(crate) fn github_repo_from_field(raw: &str) -> Option<String> {
    let mut url = raw.trim();
    // npm 常见 `git+https://` 与 `git+ssh://git@host:path` 前缀；剥掉 ssh://
    // 后剩 SSH 形，parse_repo_url 原生支持
    for prefix in ["git+", "ssh://"] {
        url = url.strip_prefix(prefix).unwrap_or(url);
    }
    let github = |u: &str| match noterm_engine::parse_repo_url(u) {
        Some((noterm_engine::GitHostKind::GitHub, repo)) => Some(repo),
        _ => None,
    };
    github(url)
        .or_else(|| {
            // scp-like 斜杠形 `git@github.com/o/r.git`：剥用户名前缀后按 URL 形
            // 解析（冒号 SSH 形上面已原生接住，这里只兜斜杠变体）
            url.strip_prefix("git@").and_then(github)
        })
        .or_else(|| {
            // `github:owner/repo` shorthand：无 host 但前缀即 GitHub 声明，
            // 直接按 owner/repo 收（仍走两段形态校验，单段/三段拒绝）
            url.strip_prefix("github:")
                .filter(|r| r.split('/').count() == 2 && !r.is_empty())
                .map(|r| r.trim_end_matches(".git").to_string())
        })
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
        .map(|(version, iso_time)| noterm_engine::VersionPoint {
            version,
            iso_time,
            summary: None,
        })
        .collect()
}

/// 单项查询结果三分：`Some(Some(meta))` = 查到；`Some(None)` = 确认不存在
/// （404 等注册表的明确否定）；`None` = 本次失败（断网/超时/限流/应答不可
/// 解析）——真相未知，调用方必须保留旧值并允许下次重查。
pub(crate) type FetchOutcome = Option<Option<PackageMeta>>;

/// HTTP client 构造：builder 失败（如系统代理环境解析异常）回落默认 client，
/// 绝不 panic——构造点在 GUI 启动与异步命令路径上，panic 会带走整个壳。
fn build_http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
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
    http: reqwest::Client,
    npm_base: String,
    crates_base: String,
    brew_base: String,
    brew_cask_base: String,
    github_api: String,
    github_token: Option<String>,
    /// 403 限流后的退避截止：到期前整批跳过 releases 拉取（烧配额无意义），
    /// 跳过=缺席（保旧在上层）；实例级状态而非全局静态（测试天然隔离）
    releases_backoff: std::sync::Mutex<Option<std::time::Instant>>,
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
            http: build_http(),
            npm_base: env_or("NOTERM_NPM_REGISTRY", "https://registry.npmjs.org"),
            crates_base: env_or("NOTERM_CRATES_API", "https://crates.io/api/v1/crates"),
            brew_base: env_or("NOTERM_BREW_API", "https://formulae.brew.sh/api/formula"),
            brew_cask_base: env_or("NOTERM_BREW_CASK_API", "https://formulae.brew.sh/api/cask"),
            github_api: env_or("NOTERM_GITHUB_API", "https://api.github.com"),
            github_token: std::env::var("NOTERM_GITHUB_TOKEN").ok(),
            releases_backoff: std::sync::Mutex::new(None),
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
            http: build_http(),
            npm_base: npm_base.into(),
            crates_base: crates_base.into(),
            brew_cask_base: format!("{}/cask", brew_base.trim_end_matches("/formula")),
            brew_base,
            github_api: "https://api.github.com".into(),
            github_token: None,
            releases_backoff: std::sync::Mutex::new(None),
        }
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
        let mut out = match target {
            VersionSource::NpmRegistry => npm::fetch(&self.http, &self.npm_base, idents).await,
            VersionSource::CratesIo => cratesio::fetch(&self.http, &self.crates_base, idents).await,
            VersionSource::BrewApi => brew::fetch(&self.http, &self.brew_base, idents).await,
            VersionSource::BrewCaskApi => {
                brew::fetch_cask(&self.http, &self.brew_cask_base, idents).await
            }
            VersionSource::GitRepo { host, repo } => {
                match githost::fetch_latest(
                    &self.http,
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
                        .map(|i| {
                            // GitHub 分支天然有仓库身份；摘要仍要求 history 在场
                            //（git 源无逐版时间 → 恒 None，不冒充时间线）
                            let mut meta = PackageMeta::version_only(value.clone());
                            if matches!(host, noterm_engine::GitHostKind::GitHub) {
                                meta.github_repo = Some(repo.clone());
                            }
                            (i.clone(), Some(meta))
                        })
                        .collect(),
                    None => HashMap::new(),
                }
            }
        };
        // GitHub Releases 每版摘要（P2）：与 latest/history 同批同 TTL——
        // 有仓库且本次取到 history 就补拉（内部再按版本交集过滤）
        self.attach_release_notes(&mut out).await;
        out
    }

    /// GitHub Releases 每版摘要补拉：为带 `github_repo` 且本次取到非空
    /// history 的条目拉 `releases?per_page=30`，摘要只保留与 history 版本
    /// 交集的部分（不做无 history 的摘要——摘要服务于时间线）。**限流账**：
    /// 与 `releases/latest` 同一配额（未认证 60 次/时/IP，token 5000/时），
    /// per_page=30 封顶单次成本；请求计入调用方的组级并发纪律（lib.rs 的
    /// GROUP_CONCURRENCY，本方法整体在一次 fetch_latest 内）。**缺席语义**：
    /// 404（无 release）/403（限流）/其他失败 → 该批条目 release_notes=None
    /// ——不失败不重试，latest/history 的确定性答案不受累（上层无感）。
    async fn attach_release_notes(&self, out: &mut HashMap<String, Option<PackageMeta>>) {
        // 403 退避期内整批跳过：继续发只会烧配额且注定缺席（保旧在上层）
        if self
            .releases_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|until| std::time::Instant::now() < until)
        {
            return;
        }
        // 去重的仓库清单：只拉至少被一个"有 history"条目指向的仓库
        let mut seen = std::collections::HashSet::new();
        let repos: Vec<String> = out
            .values()
            .flatten()
            .filter(|m| {
                m.github_repo.is_some() && m.history.as_ref().is_some_and(|h| !h.is_empty())
            })
            .filter_map(|m| {
                let repo = m.github_repo.clone()?;
                seen.insert(repo.clone()).then_some(repo)
            })
            .collect();
        if repos.is_empty() {
            return;
        }
        // 单源内并发上限与注册表查询同纪律（CONCURRENCY=4），对 GitHub 礼貌
        let mut set = tokio::task::JoinSet::new();
        let mut notes: HashMap<String, Vec<noterm_engine::ReleaseNote>> = HashMap::new();
        let mut rate_limited = false;
        for repo in repos {
            let http = self.http.clone();
            let api = self.github_api.clone();
            let token = self.github_token.clone();
            set.spawn(async move {
                let found =
                    githost::github_release_notes(&http, &api, token.as_deref(), &repo).await;
                (repo, found)
            });
            while set.len() >= CONCURRENCY {
                if let Some(Ok((repo, outcome))) = set.join_next().await {
                    match outcome {
                        githost::ReleasesOutcome::Notes(found) => {
                            notes.insert(repo, found);
                        }
                        githost::ReleasesOutcome::RateLimited => rate_limited = true,
                        githost::ReleasesOutcome::Absent => {}
                    }
                }
            }
        }
        while let Some(joined) = set.join_next().await {
            if let Ok((repo, outcome)) = joined {
                match outcome {
                    githost::ReleasesOutcome::Notes(found) => {
                        notes.insert(repo, found);
                    }
                    githost::ReleasesOutcome::RateLimited => rate_limited = true,
                    githost::ReleasesOutcome::Absent => {}
                }
            }
        }
        if rate_limited {
            // 退避 10 分钟：未认证配额按小时计，短退避只是礼貌性止血，
            // 到期后自动恢复（缺席期间旧摘要保旧）
            *self
                .releases_backoff
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(600));
        }
        // 按 history 版本交集过滤进各条目；交集为空 → None（缺席）
        for meta in out.values_mut().flatten() {
            let Some(repo) = meta.github_repo.clone() else {
                continue;
            };
            let Some(hist) = &meta.history else {
                continue;
            };
            if hist.is_empty() {
                continue;
            }
            let versions: std::collections::HashSet<&str> =
                hist.iter().map(|p| p.version.as_str()).collect();
            meta.release_notes = notes
                .get(&repo)
                .map(|ns| {
                    ns.iter()
                        .filter(|n| versions.contains(n.version.as_str()))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .filter(|filtered| !filtered.is_empty());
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
                    github_repo: None,
                    release_notes: None,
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

    /// repository 字段归一矩阵：只认 github.com 的各形态；CNB/自建 host/
    /// 无 host shorthand 不认（诚实缺席，不硬猜）
    #[test]
    fn github_repo_from_field_shapes() {
        let f = github_repo_from_field;
        // npm 常见形态：{type,url} 对象由适配器拆出 url，这里收字符串本体
        assert_eq!(
            f("git+https://github.com/owner/repo.git").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(
            f("https://github.com/owner/repo").as_deref(),
            Some("owner/repo")
        );
        assert_eq!(f("github.com/owner/repo").as_deref(), Some("owner/repo"));
        assert_eq!(
            f("git+ssh://git@github.com/owner/repo.git").as_deref(),
            Some("owner/repo"),
            "git+ssh 剥前缀后走 SSH 形解析"
        );
        assert_eq!(
            f("github.com/owner/repo/tree/main/sub").as_deref(),
            Some("owner/repo"),
            "深路径截断与仓库解析同一套规则"
        );
        // 只认 github.com
        assert_eq!(f("git+https://cnb.cool/o/r.git"), None);
        assert_eq!(f("https://gitlab.com/o/r"), None);
        // 无 host 的 shorthand（"owner/repo"）与垃圾值不硬猜
        assert_eq!(f("owner/repo"), None);
        assert_eq!(f(""), None);
        assert_eq!(f("https://github.com"), None);
        // `github:` 前缀 shorthand：前缀即 GitHub 声明，两段形态才收
        assert_eq!(f("github:owner/repo").as_deref(), Some("owner/repo"));
        assert_eq!(f("github:owner/repo.git").as_deref(), Some("owner/repo"));
        assert_eq!(f("github:owner"), None, "单段拒绝");
        assert_eq!(f("github:owner/repo/extra"), None, "三段拒绝");
    }
    /// 403 退避期内 attach 整批跳过：不发请求、条目摘要保持缺席（不发网络，
    /// 早退路径本身即是被测行为）
    #[tokio::test]
    async fn releases_backoff_skips_entire_batch() {
        let reg = Registry::default();
        *reg.releases_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner()) =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(600));
        let mut out: HashMap<String, Option<PackageMeta>> = HashMap::from([(
            "noted".to_string(),
            Some(PackageMeta {
                version: "9.9.9".into(),
                description: None,
                license: None,
                github_repo: Some("o/notes".into()),
                history: Some(vec![noterm_engine::VersionPoint {
                    version: "9.9.9".into(),
                    iso_time: "2026-01-01T00:00:00Z".into(),
                    summary: None,
                }]),
                release_notes: None,
            }),
        )]);
        reg.attach_release_notes(&mut out).await;
        let meta = out.get("noted").cloned().flatten().unwrap();
        assert!(meta.release_notes.is_none(), "退避期内摘要保持缺席");
    }
}
