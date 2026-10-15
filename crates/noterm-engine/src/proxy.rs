//! 网络代理配置（0.9.2）：让应用拉起的包管理器动作与版本检测请求
//! **与终端行为一致**。
//!
//! 背景（2026-10-15 apifox/gh 排查定案）：从 Finder/Dock 启动的 GUI 进程
//! 继承 launchd 干净环境——用户 shell 里的代理变量（星际之门式 rc 注入）
//! 一个都不在场，macOS 系统代理层（Clash 式）npm/brew 又不读。于是终端
//! 3 秒完成的更新，应用里直连爬行直到 180 秒超时；brew 的版本数据源
//! formulae.brew.sh 直连约 25KB/s，检测必报错。
//!
//! 三态模型（设置 → 网络，默认 Auto）：
//! - **Auto**：复刻终端行为——①本进程环境（dev 从终端启动时直接继承）；
//!   ②登录+交互式 shell 的 env dump（shellenv 同一链路，打包版主路径）；
//!   ③macOS 系统代理（scutil），**翻译成代理 URL** 后子进程也能用。
//!   都没有 = 直连。
//! - **Direct**：显式直连（排障兜底）。
//! - **Custom**：用户手填代理 URL（http://、https://、socks5://）。
//!
//! 铁律：
//! - 环境探测不进终身缓存（代理工具中途开关须跟得上）——shell/系统探测
//!   走 TTL 缓存（[PROBE_TTL]）；
//! - 引擎自己访问 127.0.0.1 的客户端继续 `.no_proxy()`，与本模块无关；
//! - 代理 URL 可能带凭据（stargate 的 token）——注入子进程与终端同信任域，
//!   但任何展示（设置页「当前」行、测试结果、错误文案）必须先过
//!   [`sanitize_proxy_url`] 抹掉 userinfo；
//! - 本模块给 reqwest 客户端的 no_proxy 例外表**恒补** localhost 三件套
//!   （localhost,127.0.0.1,::1）——版本检测客户端在测试里指向本地桩，
//!   绝不能被机器上的代理劫走回环请求。

use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 环境探测（shell dump + scutil）结果的缓存时限：窗口内复用，窗口外
/// 重探——动作/检测都是低频事件，30s 的分辨率足够跟上代理工具开关
const PROBE_TTL: Duration = Duration::from_secs(30);

/// 测试连接的探针目标：brew 版本数据源的真实端点（也是直连最疼的那条
/// 路线——测它最有诊断价值）
const PROBE_URL: &str = "https://formulae.brew.sh/api/formula/gh.json";

/// 测试连接整体超时与读取上限
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_MAX_BYTES: usize = 256 * 1024;

/// 三态代理模式（设置 → 网络的持久化形态）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    Auto,
    Direct,
    Custom {
        /// 代理 URL：`http(s)://[user:pass@]host:port` 或 `socks5://host:port`
        url: String,
    },
}

/// 生效代理的来源（设置页「当前」行的展示语义）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxySource {
    /// 用户 shell 环境变量（含 dev 终端启动时继承的本进程环境）
    ShellEnv,
    /// macOS 系统代理（翻译自 scutil）
    SystemProxy,
    /// 设置页手填
    Custom,
    Direct,
}

/// 解析后的生效代理。通道地址保留原始值（可含凭据——注入子进程用）；
/// 展示一律经 [`ResolvedProxy::display_address`] 抹凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProxy {
    pub source: ProxySource,
    pub http: Option<String>,
    pub https: Option<String>,
    pub all: Option<String>,
    pub no_proxy: Option<String>,
}

impl ResolvedProxy {
    fn direct() -> Self {
        Self {
            source: ProxySource::Direct,
            http: None,
            https: None,
            all: None,
            no_proxy: None,
        }
    }

    fn has_channel(&self) -> bool {
        self.http.is_some() || self.https.is_some() || self.all.is_some()
    }

    /// 展示地址（已抹凭据）：all → https → http 取第一个在场通道
    pub fn display_address(&self) -> Option<String> {
        self.all
            .as_deref()
            .or(self.https.as_deref())
            .or(self.http.as_deref())
            .map(sanitize_proxy_url)
    }

    /// 客户端缓存的失效签名：任一通道/例外表/来源变化即重建
    pub fn signature(&self) -> String {
        fn join(v: &Option<String>) -> &str {
            v.as_deref().unwrap_or("")
        }
        format!(
            "{:?}|{}|{}|{}|{}",
            self.source,
            join(&self.http),
            join(&self.https),
            join(&self.all),
            join(&self.no_proxy),
        )
    }
}

static CONFIG: OnceLock<StdMutex<NetworkConfig>> = OnceLock::new();
static AUTO_CACHE: OnceLock<StdMutex<Option<(Instant, AutoProbe)>>> = OnceLock::new();

/// 网络 pane 的完整持久化配置（network.json）。`mode` 扁平展开（serde
/// flatten）：存档/命令载荷形如 `{"mode":"custom","url":…,"bypass":[…],
/// "pass_to_services":false}`——首版存档（仅 mode 一个字段）因此天然兼容，
/// 新字段全部带 serde 默认值
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConfig {
    #[serde(flatten)]
    pub mode: ProxyMode,
    /// 用户自定义的绕过列表（Bypass 分区）：并入 no_proxy；localhost 三件套
    /// 由引擎恒定保证，不需要用户维护
    #[serde(default)]
    pub bypass: Vec<String>,
    /// 「将代理传递给服务」：launch_session 注入代理环境变量（服务自配
    /// env 在其后、可覆盖）；改动在服务下次启动生效
    #[serde(default)]
    pub pass_to_services: bool,
}

impl NetworkConfig {
    /// 旧调用面兼容：只改模式时保留其余字段
    pub fn with_mode(mut self, mode: ProxyMode) -> Self {
        self.mode = mode;
        self
    }
}

fn config_slot() -> &'static StdMutex<NetworkConfig> {
    CONFIG.get_or_init(|| StdMutex::new(NetworkConfig::default()))
}

/// 写入完整配置（设置页保存时；进程启动时从存档恢复）
pub fn set_config(config: NetworkConfig) {
    *config_slot().lock().unwrap_or_else(|e| e.into_inner()) = config;
}

pub fn current_config() -> NetworkConfig {
    config_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 写入当前模式（保留 bypass / 服务开关；启动恢复与单点改模式共用）
pub fn set_mode(mode: ProxyMode) {
    let mut g = config_slot().lock().unwrap_or_else(|e| e.into_inner());
    g.mode = mode;
}

pub fn current_mode() -> ProxyMode {
    config_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .mode
        .clone()
}

/// 解析当前模式的生效代理
pub async fn resolve_current() -> ResolvedProxy {
    resolve(&current_mode()).await
}

/// 解析指定模式的生效代理（设置页「测试连接」对未保存的候选模式探测用）。
/// Auto 的环境探测走 TTL 缓存；Custom/Direct 即时。绕过列表取当前存档值，
/// 与注入子进程/客户端时的语义一致
pub async fn resolve(mode: &ProxyMode) -> ResolvedProxy {
    let bypass = current_config().bypass;
    let mut resolved = resolve_raw(mode).await;
    apply_bypass(&mut resolved, &bypass);
    resolved
}

async fn resolve_raw(mode: &ProxyMode) -> ResolvedProxy {
    match mode {
        ProxyMode::Direct => ResolvedProxy::direct(),
        ProxyMode::Custom { url } => {
            if looks_like_proxy_url(url) {
                ResolvedProxy {
                    source: ProxySource::Custom,
                    http: None,
                    https: None,
                    all: None,
                    no_proxy: None,
                }
                .with_single_url(url)
            } else {
                // 写入时已挡过一轮；运行期拿到畸形值（手改存档）按直连兜底
                ResolvedProxy::direct()
            }
        }
        ProxyMode::Auto => cached_auto_probe().await.proxy,
    }
}

/// 绕过列表并入 no_proxy 头部（用户可见顺序：shell 原值 → 自定义绕过 →
/// localhost 三件套由 merged_no_proxy 兜底）。直连（无通道）不掺和——
/// 不注入代理时例外表没有意义
fn apply_bypass(r: &mut ResolvedProxy, bypass: &[String]) {
    if bypass.is_empty() || !r.has_channel() {
        return;
    }
    let mut parts: Vec<String> = r
        .no_proxy
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .filter_map(|p| {
            let t = p.trim();
            (!t.is_empty()).then_some(t.to_string())
        })
        .collect();
    for b in bypass {
        let b = b.trim();
        if !b.is_empty() && !parts.iter().any(|p| p == b) {
            parts.push(b.to_string());
        }
    }
    r.no_proxy = Some(parts.join(","));
}

impl ResolvedProxy {
    /// 单一自定义 URL 按协议分流：http(s) 同时供 http/https 通道（用户意图
    /// =全走它）；socks5 只进 all（npm/undici 不认 socks，塞进 http/https
    /// 通道反而弄坏 npm，curl 系子进程照常受益）
    fn with_single_url(mut self, url: &str) -> Self {
        let url = url.trim().to_string();
        if url.starts_with("socks") {
            self.all = Some(url);
        } else {
            self.http = Some(url.clone());
            self.https = Some(url);
        }
        self
    }
}

/// Auto 档一次探测的完整产出：生效解析 + 两个来源各自的检出结果
/// （设置页「终端环境变量 / macOS 系统代理」两行的透明化数据）
#[derive(Debug, Clone)]
pub struct AutoProbe {
    pub proxy: ResolvedProxy,
    /// shell 环境里检出的代理地址（进程环境或 env dump；已抹凭据）
    pub shell_source: Option<String>,
    /// macOS 系统代理检出的地址（已抹凭据）
    pub system_source: Option<String>,
}

/// Auto 来源透明化查询（设置页专用）：走与 resolve 同一份 TTL 缓存，
/// 返回两个来源各自的检出地址（None = 未设置，行显示置灰的「未设置」）
pub async fn auto_sources() -> (Option<String>, Option<String>) {
    let probe = cached_auto_probe().await;
    (probe.shell_source, probe.system_source)
}

async fn cached_auto_probe() -> AutoProbe {
    let slot = AUTO_CACHE.get_or_init(|| StdMutex::new(None));
    if let Some((_, cached)) = slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|(at, _)| at.elapsed() < PROBE_TTL)
    {
        return cached;
    }
    let probed = auto_probe().await;
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), probed.clone()));
    probed
}

/// Auto 的三级探测：本进程环境 → shell env dump → macOS 系统代理。
/// 前两级是「终端语义」（星际之门式注入只到 shell）；第三级补 Clash 式
/// 系统代理用户——npm/brew 不读系统代理层，所以必须翻译成 URL。
/// 来源透明化：前两级任一命中即 shell_source 有值；系统代理独立探测
/// （UI 两行各自陈述，即便生效的是 shell、系统代理行也如实显示检出值）
async fn auto_probe() -> AutoProbe {
    if let Some(vars) = shell_proxy_vars_from_dump(&env_snapshot()) {
        return AutoProbe {
            shell_source: vars.display_address(),
            system_source: system_proxy_raw().await.display_address(),
            proxy: vars,
        };
    }
    // 第二级（打包版主路径）：GUI 从 Finder 启动继承 launchd 干净环境，
    // 用户 shell 里的代理变量只有起「登录+交互式」shell 抓 env dump 才
    // 拿得到（与 shellenv 的 PATH 注入同一链路）
    if let Some(dump) = crate::shellenv::env_dump().await
        && let Some(vars) = shell_proxy_vars_from_dump(&dump)
    {
        return AutoProbe {
            shell_source: vars.display_address(),
            system_source: system_proxy_raw().await.display_address(),
            proxy: vars,
        };
    }
    let system = system_proxy_raw().await;
    AutoProbe {
        shell_source: None,
        system_source: system.display_address(),
        proxy: system,
    }
}

/// 本进程环境快照（dev 从终端启动时代理变量直接在场，免去起 shell）
fn env_snapshot() -> String {
    let mut lines = Vec::new();
    for key in [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "all_proxy",
        "ALL_PROXY",
        "no_proxy",
        "NO_PROXY",
    ] {
        if let Ok(v) = std::env::var(key) {
            lines.push(format!("{key}={v}"));
        }
    }
    lines.join("\n")
}

/// 从 env dump 提取代理四件套；无任一通道在场返回 None（交给下一级）。
/// 值必须是 URL 形状（含 `://`）——rc 杂音防御
fn shell_proxy_vars_from_dump(dump: &str) -> Option<ResolvedProxy> {
    let pick = |lower: &str, upper: &str| {
        crate::shellenv::extract_var(dump, lower, upper).filter(|v| v.contains("://"))
    };
    let http = pick("http_proxy", "HTTP_PROXY");
    let https = pick("https_proxy", "HTTPS_PROXY");
    let all = pick("all_proxy", "ALL_PROXY");
    let no_proxy = crate::shellenv::extract_var(dump, "no_proxy", "NO_PROXY");
    if http.is_none() && https.is_none() && all.is_none() {
        return None;
    }
    Some(ResolvedProxy {
        source: ProxySource::ShellEnv,
        http,
        https,
        all,
        no_proxy,
    })
}

/// macOS 系统代理（`scutil --proxy`）→ [`ResolvedProxy`]。HTTP/HTTPS 代理
/// 翻译成 http:// URL（子进程可用的形态）；SOCKS 只进 all（同自定义分流
/// 理由）。PAC（ProxyAutoConfig）无法静态翻译，视同没查到——回落直连。
/// 未检出时返回的是 source=Direct 的空解析（display_address 即 None）
async fn system_proxy_raw() -> ResolvedProxy {
    let out = tokio::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return ResolvedProxy::direct(),
    };
    parse_scutil_proxy(&text)
        .filter(|r| r.has_channel())
        .unwrap_or_else(ResolvedProxy::direct)
}

/// scutil --proxy 输出解析（纯函数，测试锚点）。形状：
/// `HTTPEnable : 1` / `HTTPProxy : 127.0.0.1` / `HTTPPort : 7890`
fn parse_scutil_proxy(text: &str) -> Option<ResolvedProxy> {
    let get = |key: &str| -> Option<String> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let enabled = |key: &str| get(key).as_deref() == Some("1");
    let url_of = |prefix: &str| -> Option<String> {
        enabled(&format!("{prefix}Enable"))
            .then(|| {
                get(&format!("{prefix}Proxy"))
                    .zip(get(&format!("{prefix}Port")).and_then(|p| p.parse::<u16>().ok()))
            })
            .flatten()
            .map(|(host, port)| format!("http://{host}:{port}"))
    };
    // https 缺省回落 http 代理地址（浏览器同款语义）
    let http = url_of("HTTP");
    let https = url_of("HTTPS").or_else(|| http.clone());
    let all = if enabled("SOCKSEnable") {
        get("SOCKSProxy")
            .zip(get("SOCKSPort").and_then(|p| p.parse::<u16>().ok()))
            .map(|(host, port)| format!("socks5://{host}:{port}"))
    } else {
        None
    };
    if http.is_none() && https.is_none() && all.is_none() {
        return None;
    }
    Some(ResolvedProxy {
        source: ProxySource::SystemProxy,
        http,
        https,
        all,
        no_proxy: None,
    })
}

/// 注入子进程的代理环境变量（大小写双写，覆盖 npm/brew/git/cargo 各家
/// 的读取习惯）。Custom/Direct 模式同样生效——自定义代理的意图正是让
/// 动作走它；无任何通道在场（Direct）返回空表（等价不注入）。
/// no_proxy 恒含 localhost 三件套：代理工具劫持回环请求是实测踩过的坑
/// （stargate 407），子进程访问本机服务绝不改道代理
pub async fn child_env_vars() -> Vec<(String, String)> {
    let r = resolve_current().await;
    if !r.has_channel() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push = |k: &str, v: &str| {
        out.push((k.to_string(), v.to_string()));
        out.push((k.to_ascii_uppercase(), v.to_string()));
    };
    if let Some(v) = &r.http {
        push("http_proxy", v);
    }
    if let Some(v) = &r.https {
        push("https_proxy", v);
    }
    if let Some(v) = &r.all {
        push("all_proxy", v);
    }
    push("no_proxy", &merged_no_proxy(r.no_proxy.as_deref()));
    out
}

/// 用户 no_proxy 例外表 ∪ localhost 三件套（客户端构造与子进程注入共用：
/// 回环流量绝不走代理）
fn merged_no_proxy(user: Option<&str>) -> String {
    let mut np = user.unwrap_or_default().to_string();
    for must in ["localhost", "127.0.0.1", "::1"] {
        if !np.split(',').any(|p| p.trim() == must) {
            if !np.is_empty() {
                np.push(',');
            }
            np.push_str(must);
        }
    }
    np
}

/// 给 reqwest ClientBuilder 套上生效代理。例外表 = 用户 no_proxy ∪
/// localhost 三件套（铁律：本地桩/回环绝不走代理）。socks 通道需要
/// reqwest socks feature——当前未启用，遇 socks 通道跳过（子进程注入
/// 不受影响），待真有 SOCKS-only 用户再补 feature。
pub fn apply_to_builder(
    mut builder: reqwest::ClientBuilder,
    r: &ResolvedProxy,
) -> reqwest::ClientBuilder {
    let no_proxy = reqwest::NoProxy::from_string(&merged_no_proxy(r.no_proxy.as_deref()));
    let http_url = r.http.as_deref().filter(|u| u.starts_with("http"));
    let https_url = r.https.as_deref().filter(|u| u.starts_with("http"));
    let mut any = false;
    if let Some(p) = http_url.and_then(|u| reqwest::Proxy::http(u).ok()) {
        builder = builder.proxy(p.no_proxy(no_proxy.clone()));
        any = true;
    }
    if let Some(p) = https_url
        .or(http_url)
        .and_then(|u| reqwest::Proxy::https(u).ok())
    {
        builder = builder.proxy(p.no_proxy(no_proxy.clone()));
        any = true;
    }
    if !any
        && let Some(p) = r
            .all
            .as_deref()
            .filter(|u| u.starts_with("http"))
            .and_then(|u| reqwest::Proxy::all(u).ok())
    {
        builder = builder.proxy(p.no_proxy(no_proxy));
        any = true;
    }
    if !any {
        // 直连（或 socks 等引擎侧暂不认的通道）必须显式掐掉 reqwest 的
        // 自动环境变量代理：不加任何显式代理时 reqwest 默认回落读进程
        // 环境的 http_proxy 系——应用若从带代理变量的终端/启动器拉起，
        // Direct 排障兜底会被静默绕过，测试连接也测了个寂寞
        return builder.no_proxy();
    }
    builder
}

/// 抹掉代理 URL 里的 userinfo（`http://user:pass@host` → `http://host`）。
/// 凭据只进进程环境（与终端同信任域），展示/日志/错误文案一律先过这里
pub fn sanitize_proxy_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    match rest.rfind('@') {
        Some(at) => format!("{}://{}", &url[..scheme_end], &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// 代理 URL 形状判定（写入时挡畸形值；socks4/socks5/socks5h 都放行，
/// 分流只看 socks 前缀）
pub fn looks_like_proxy_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("http://")
        || u.starts_with("https://")
        || u.starts_with("socks4://")
        || u.starts_with("socks5://")
        || u.starts_with("socks5h://")
}

/// 测试连接：拿 [PROBE_URL] 经指定解析结果走一次真实握手，返回耗时。
/// 错误信息经 [`sanitize_proxy_url`] 抹凭据（reqwest 的错误串常内嵌代理 URL）
pub async fn probe_connectivity(r: &ResolvedProxy) -> Result<Duration, String> {
    let builder = apply_to_builder(reqwest::Client::builder().timeout(PROBE_TIMEOUT), r);
    let client = builder
        .build()
        .map_err(|e| sanitize_error(&e.to_string(), r))?;
    let started = Instant::now();
    let resp = client.get(PROBE_URL).send().await;
    let elapsed = started.elapsed();
    match resp {
        Ok(resp) if resp.status().is_success() => {
            // 限量读完即弃（握手+首字节已证明链路通；gh.json 本体 ~200KB）
            let mut resp = resp;
            let mut read = 0usize;
            while read < PROBE_MAX_BYTES {
                match resp.chunk().await {
                    Ok(Some(c)) => read += c.len(),
                    Ok(None) => break,
                    Err(e) => return Err(sanitize_error(&e.to_string(), r)),
                }
            }
            Ok(elapsed)
        }
        Ok(resp) => Err(format!("HTTP {}", resp.status())),
        Err(e) => Err(sanitize_error(&e.to_string(), r)),
    }
}

/// 错误串里内嵌的带凭据代理 URL 一律替换成抹过的形态
fn sanitize_error(msg: &str, r: &ResolvedProxy) -> String {
    let mut out = msg.to_string();
    for url in [&r.http, &r.https, &r.all].into_iter().flatten() {
        if url.contains('@') {
            out = out.replace(url.as_str(), &sanitize_proxy_url(url));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 模式全局状态是进程级单例——动它的测试（子进程注入三连）共用这把
    /// 锁串行，防止并行执行时互相踩 mode（异步锁：守卫要跨 await 持有）
    static MODE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn sanitize_strips_userinfo_keeps_rest() {
        assert_eq!(
            sanitize_proxy_url("http://stargate:tok123@127.0.0.1:20501"),
            "http://127.0.0.1:20501"
        );
        assert_eq!(
            sanitize_proxy_url("http://127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(sanitize_proxy_url("socks5://u:p@h:1"), "socks5://h:1");
        // 多段 @ 取最后一段（URL 规范：userinfo 里的 @ 须编码，但防御性取尾段）
        assert_eq!(sanitize_proxy_url("http://a@b:c@h:1"), "http://h:1");
    }

    #[test]
    fn url_shape_gate() {
        assert!(looks_like_proxy_url(" http://127.0.0.1:7890 "));
        assert!(looks_like_proxy_url("socks5://h:1080"));
        assert!(!looks_like_proxy_url("127.0.0.1:7890"));
        assert!(!looks_like_proxy_url("ftp://x"));
        assert!(!looks_like_proxy_url(""));
    }

    #[test]
    fn custom_url_routes_by_scheme() {
        let http_kind = ResolvedProxy {
            source: ProxySource::Custom,
            ..ResolvedProxy::direct()
        }
        .with_single_url("http://p:1");
        assert_eq!(http_kind.http.as_deref(), Some("http://p:1"));
        assert_eq!(http_kind.https.as_deref(), Some("http://p:1"));
        assert_eq!(http_kind.all, None);

        let socks_kind = ResolvedProxy {
            source: ProxySource::Custom,
            ..ResolvedProxy::direct()
        }
        .with_single_url("socks5://p:1080");
        // socks 不进 http/https 通道：npm/undici 不认，塞了反而弄坏它
        assert_eq!(socks_kind.http, None);
        assert_eq!(socks_kind.https, None);
        assert_eq!(socks_kind.all.as_deref(), Some("socks5://p:1080"));
    }

    #[test]
    fn shell_dump_extraction_requires_url_shape() {
        let dump = "http_proxy=http://127.0.0.1:20501\nno_proxy=localhost,127.0.0.1\n";
        let r = shell_proxy_vars_from_dump(dump).unwrap();
        assert_eq!(r.source, ProxySource::ShellEnv);
        assert_eq!(r.http.as_deref(), Some("http://127.0.0.1:20501"));
        assert_eq!(r.no_proxy.as_deref(), Some("localhost,127.0.0.1"));
        // 杂音值（无 ://）不算数
        assert!(shell_proxy_vars_from_dump("http_proxy=yes\n").is_none());
        assert!(shell_proxy_vars_from_dump("PATH=/usr/bin\n").is_none());
    }

    #[test]
    fn scutil_parses_enabled_proxies_and_falls_back() {
        let text = "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890\n  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 7891\n}\n";
        let r = parse_scutil_proxy(text).unwrap();
        assert_eq!(r.source, ProxySource::SystemProxy);
        assert_eq!(r.http.as_deref(), Some("http://127.0.0.1:7890"));
        // HTTPS 未启用回落 HTTP 代理（浏览器同款语义）
        assert_eq!(r.https.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(r.all.as_deref(), Some("socks5://127.0.0.1:7891"));

        // 全关 = None（调用方回落直连）
        let off = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 0\n}\n";
        assert!(parse_scutil_proxy(off).is_none());
        // 只开 HTTPS：https 通道在场，http 不在场
        let https_only = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 1\n  HTTPSProxy : p.local\n  HTTPSPort : 8080\n}\n";
        let r = parse_scutil_proxy(https_only).unwrap();
        assert_eq!(r.http, None);
        assert_eq!(r.https.as_deref(), Some("http://p.local:8080"));
    }

    #[test]
    fn display_address_prefers_all_then_https_and_sanitizes() {
        let mut r = ResolvedProxy::direct();
        r.http = Some("http://u:p@h:1".into());
        assert_eq!(r.display_address().as_deref(), Some("http://h:1"));
        r.https = Some("http://u:p@h2:2".into());
        assert_eq!(r.display_address().as_deref(), Some("http://h2:2"));
        r.all = Some("socks5://u:p@h3:3".into());
        assert_eq!(r.display_address().as_deref(), Some("socks5://h3:3"));
        assert_eq!(ResolvedProxy::direct().display_address(), None);
    }

    #[test]
    fn signature_covers_every_mutating_field() {
        let base = ResolvedProxy {
            source: ProxySource::ShellEnv,
            http: Some("http://a:1".into()),
            https: None,
            all: None,
            no_proxy: None,
        };
        assert_ne!(
            base.signature(),
            {
                ResolvedProxy {
                    https: Some("http://a:1".into()),
                    ..base.clone()
                }
            }
            .signature()
        );
        assert_ne!(
            base.signature(),
            {
                ResolvedProxy {
                    source: ProxySource::Custom,
                    ..base.clone()
                }
            }
            .signature()
        );
        assert_ne!(
            base.signature(),
            {
                ResolvedProxy {
                    no_proxy: Some("x".into()),
                    ..base
                }
            }
            .signature()
        );
    }

    #[test]
    fn sanitize_error_replaces_credentialed_urls() {
        let mut r = ResolvedProxy::direct();
        r.http = Some("http://sg:secret@127.0.0.1:20501".into());
        let msg = sanitize_error(
            "error sending request for url (http://sg:secret@127.0.0.1:20501)",
            &r,
        );
        assert!(msg.contains("http://127.0.0.1:20501"));
        assert!(!msg.contains("secret"));
    }

    /// Direct 模式注入为空（等价不注入，不覆盖子进程继承的环境）
    #[tokio::test]
    async fn direct_mode_injects_nothing() {
        let _guard = MODE_TEST_LOCK.lock().await;
        set_mode(ProxyMode::Direct);
        assert!(child_env_vars().await.is_empty());
        set_mode(ProxyMode::Auto);
    }

    /// Custom 模式注入 http/https 双通道大小写四变量
    #[tokio::test]
    async fn custom_mode_injects_all_cases() {
        let _guard = MODE_TEST_LOCK.lock().await;
        set_mode(ProxyMode::Custom {
            url: "http://127.0.0.1:7890".into(),
        });
        let vars = child_env_vars().await;
        let get = |k: &str| {
            vars.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
                .unwrap_or_default()
        };
        assert_eq!(get("http_proxy"), "http://127.0.0.1:7890");
        assert_eq!(get("HTTP_PROXY"), "http://127.0.0.1:7890");
        assert_eq!(get("https_proxy"), "http://127.0.0.1:7890");
        assert_eq!(get("HTTPS_PROXY"), "http://127.0.0.1:7890");
        assert_eq!(get("all_proxy"), "");
        // no_proxy 恒补 localhost 三件套（防代理劫持回环）
        assert_eq!(get("no_proxy"), "localhost,127.0.0.1,::1");
        set_mode(ProxyMode::Auto);
    }

    /// 畸形自定义 URL（手改存档）运行期按直连兜底，不把垃圾注入子进程
    #[tokio::test]
    async fn malformed_custom_falls_back_to_direct() {
        let _guard = MODE_TEST_LOCK.lock().await;
        set_mode(ProxyMode::Custom {
            url: "127.0.0.1:7890".into(),
        });
        assert!(child_env_vars().await.is_empty());
        set_mode(ProxyMode::Auto);
    }

    /// 例外表合并：用户表在场则去重补齐，缺省则纯 localhost 三件套
    #[test]
    fn merged_no_proxy_appends_missing_localhost_entries() {
        assert_eq!(merged_no_proxy(None), "localhost,127.0.0.1,::1");
        assert_eq!(
            merged_no_proxy(Some(" corp.local,localhost ")),
            // 用户条目原样保留（含空格，识别时 trim），只追加缺失项
            " corp.local,localhost ,127.0.0.1,::1",
        );
        // 已含的条目不重复（trim 后比较）
        assert_eq!(
            merged_no_proxy(Some("localhost,127.0.0.1,::1")),
            "localhost,127.0.0.1,::1",
        );
    }

    /// 客户端构建：带凭据代理可构建成功（运行时链路冒烟；不出网）
    #[test]
    fn apply_to_builder_accepts_credentialed_proxy() {
        let mut r = ResolvedProxy::direct();
        r.http = Some("http://u:p@127.0.0.1:20501".into());
        r.https = Some("http://u:p@127.0.0.1:20501".into());
        let builder = reqwest::Client::builder();
        let builder = apply_to_builder(builder, &r);
        assert!(builder.build().is_ok());
    }

    /// 存档向后兼容：0.9.2 之前的 network.json 只有 mode 一个字段——新字段
    /// 靠 serde 默认值兜住，升级用户的存档不作废
    #[test]
    fn network_config_deserializes_legacy_mode_only_archive() {
        let legacy = r#"{"mode":"custom","url":"http://127.0.0.1:7890"}"#;
        let cfg: NetworkConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(
            cfg.mode,
            ProxyMode::Custom {
                url: "http://127.0.0.1:7890".into()
            }
        );
        assert!(cfg.bypass.is_empty());
        assert!(!cfg.pass_to_services);

        // 绕过列表并入 no_proxy（resolve 的 post-processing 单测锚点）
        let mut r = ResolvedProxy {
            source: ProxySource::ShellEnv,
            http: Some("http://a:1".into()),
            https: None,
            all: None,
            no_proxy: Some("corp.internal".into()),
        };
        apply_bypass(
            &mut r,
            &["*.corp.com".into(), "corp.internal".into(), " ".into()],
        );
        // 原值在前、追加去重、空条目丢弃
        assert_eq!(r.no_proxy.as_deref(), Some("corp.internal,*.corp.com"));
        // 无通道（直连）时例外表不掺和
        let mut direct = ResolvedProxy::direct();
        apply_bypass(&mut direct, &["x.com".into()]);
        assert_eq!(direct.no_proxy, None);
    }

    /// 新档往返稳定（serde flatten + 内部 tag 组合的回归锚点）：序列化
    /// （set_network_settings 的落盘形态）→ 反序列化（启动恢复）逐字段相等，
    /// 且键序 = 声明序（mode 在前，绕过/开关随后）
    #[test]
    fn network_config_round_trips_through_json() {
        let cfg = NetworkConfig {
            mode: ProxyMode::Custom {
                url: "http://127.0.0.1:7890".into(),
            },
            bypass: vec!["*.corp.com".into(), "corp.internal".into()],
            pass_to_services: true,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            json,
            r#"{"mode":"custom","url":"http://127.0.0.1:7890","bypass":["*.corp.com","corp.internal"],"pass_to_services":true}"#
        );
        let back: NetworkConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);

        // Auto/Direct（无附加字段）两形态同样往返
        for mode in [ProxyMode::Auto, ProxyMode::Direct] {
            let cfg = NetworkConfig {
                mode,
                ..Default::default()
            };
            let back: NetworkConfig =
                serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(back, cfg);
        }
    }
}
