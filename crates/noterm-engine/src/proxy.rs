//! Network proxy configuration: keeps package-manager actions and version
//! checks launched by the app **consistent with terminal behavior**.
//!
//! Background: a GUI process launched from Finder/Dock inherits a clean
//! launchd environment — none of the proxy variables from the user's shell
//! (rc-injected by tools like Stargate) are present, and npm/brew don't
//! read the macOS system-proxy layer (Clash-style) either. Updates that
//! take 3 seconds in a terminal crawl over a direct connection in the app
//! until the 180-second timeout; brew's version data source
//! formulae.brew.sh crawls at ~25KB/s direct, so checks reliably error out.
//!
//! Three-state model (Settings → Network, default Auto):
//! - **Auto**: replicate terminal behavior — ① this process's environment
//!   (directly inherited when dev is launched from a terminal); ② the env
//!   dump of a login + interactive shell (same chain as shellenv, the main
//!   path for packaged builds); ③ the macOS system proxy (scutil),
//!   **translated into a proxy URL** so subprocesses can use it too.
//!   None found = direct connection.
//! - **Direct**: explicit direct connection (troubleshooting fallback).
//! - **Custom**: user-entered proxy URL (http://, https://, socks5://).
//!
//! Hard rules:
//! - Environment probing never goes into a permanent cache (proxy tools
//!   toggled mid-session must be picked up) — shell/system probes use a
//!   TTL cache ([PROBE_TTL]);
//! - The engine's own clients reaching 127.0.0.1 keep `.no_proxy()`,
//!   unrelated to this module;
//! - Proxy URLs may carry credentials (stargate's token) — injecting them
//!   into subprocesses shares the terminal's trust domain, but any display
//!   (the settings page "Current" row, test results, error copy) must go
//!   through [`sanitize_proxy_url`] first to strip userinfo;
//! - The no_proxy exception list handed to reqwest clients **always**
//!   includes the localhost trio (localhost,127.0.0.1,::1) — version-check
//!   clients point at local stubs in tests, and loopback requests must
//!   never be hijacked by a machine-wide proxy.

use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Cache window for environment probes (shell dump + scutil): reused within
/// the window, re-probed outside it — actions/checks are low-frequency
/// events, and 30s resolution is enough to track proxy-tool toggles
const PROBE_TTL: Duration = Duration::from_secs(30);

/// Probe target for the connectivity test: the real endpoint of brew's
/// version data source (also the route that hurts most over a direct
/// connection — testing it carries the most diagnostic value)
const PROBE_URL: &str = "https://formulae.brew.sh/api/formula/gh.json";

/// Overall timeout and read cap for the connectivity test
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_MAX_BYTES: usize = 256 * 1024;

/// Three-state proxy mode (the persisted shape of Settings → Network)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    Auto,
    Direct,
    Custom {
        /// Proxy URL: `http(s)://[user:pass@]host:port` or `socks5://host:port`
        url: String,
    },
}

/// Source of the effective proxy (display semantics of the settings page's
/// "Current" row)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxySource {
    /// User's shell environment variables (including this process's
    /// environment when dev is launched from a terminal)
    ShellEnv,
    /// macOS system proxy (translated from scutil)
    SystemProxy,
    /// Manually entered on the settings page
    Custom,
    Direct,
}

/// The resolved effective proxy. Channel addresses keep their raw values
/// (they may carry credentials — used for subprocess injection); anything
/// displayed goes through [`ResolvedProxy::display_address`] to strip them.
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

    /// Display address (credentials stripped): first present channel among
    /// all → https → http
    pub fn display_address(&self) -> Option<String> {
        self.all
            .as_deref()
            .or(self.https.as_deref())
            .or(self.http.as_deref())
            .map(sanitize_proxy_url)
    }

    /// Invalidation signature for the client cache: rebuild whenever any
    /// channel / exception list / source changes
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

/// Full persisted config of the Network pane (network.json). `mode` is
/// flattened (serde flatten): the archive/command payload looks like
/// `{"mode":"custom","url":…,"bypass":[…],"pass_to_services":false}` — the
/// first-version archive (only a mode field) is therefore naturally
/// compatible, and all new fields carry serde defaults
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConfig {
    #[serde(flatten)]
    pub mode: ProxyMode,
    /// User-defined bypass list (Bypass section): merged into no_proxy; the
    /// localhost trio is guaranteed by the engine and needs no user
    /// maintenance
    #[serde(default)]
    pub bypass: Vec<String>,
    /// "Pass proxy to services": launch_session injects the proxy
    /// environment variables (a service's own env comes after and can
    /// override); changes take effect on the service's next start
    #[serde(default)]
    pub pass_to_services: bool,
}

impl NetworkConfig {
    /// Legacy call-surface compatibility: changing only the mode preserves
    /// the other fields
    pub fn with_mode(mut self, mode: ProxyMode) -> Self {
        self.mode = mode;
        self
    }
}

fn config_slot() -> &'static StdMutex<NetworkConfig> {
    CONFIG.get_or_init(|| StdMutex::new(NetworkConfig::default()))
}

/// Write the full config (on settings-page save; restored from the archive
/// at process start)
pub fn set_config(config: NetworkConfig) {
    *config_slot().lock().unwrap_or_else(|e| e.into_inner()) = config;
}

pub fn current_config() -> NetworkConfig {
    config_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Write the current mode (preserving bypass / the services toggle; shared
/// by startup restore and single-point mode changes)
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

/// Resolve the effective proxy for the current mode
pub async fn resolve_current() -> ResolvedProxy {
    resolve(&current_mode()).await
}

/// Resolve the effective proxy for a given mode (used by the settings
/// page's "Test connection" to probe unsaved candidate modes). Auto's
/// environment probe goes through the TTL cache; Custom/Direct are
/// immediate. The bypass list comes from the current archive, matching the
/// semantics used when injecting into subprocesses/clients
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
                // Already gated at write time; a malformed value at runtime
                // (hand-edited archive) falls back to direct
                ResolvedProxy::direct()
            }
        }
        ProxyMode::Auto => cached_auto_probe().await.proxy,
    }
}

/// Merge the bypass list into the no_proxy header (user-visible order:
/// shell's original value → custom bypass → localhost trio via the
/// merged_no_proxy fallback). Direct connections (no channel) are left
/// alone — an exception list is meaningless when no proxy is injected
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
    /// Route a single custom URL by scheme: http(s) feeds both the http and
    /// https channels (user intent = route everything through it); socks5
    /// goes into all only (npm/undici don't understand socks — putting it
    /// into the http/https channels would break npm, while curl-style
    /// subprocesses still benefit)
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

/// Full output of one Auto-tier probe: the effective resolution plus each
/// source's own detection result (the transparency data behind the settings
/// page's "terminal environment variables / macOS system proxy" rows)
#[derive(Debug, Clone)]
pub struct AutoProbe {
    pub proxy: ResolvedProxy,
    /// Proxy address detected in the shell environment (process env or env
    /// dump; credentials stripped)
    pub shell_source: Option<String>,
    /// Address detected from the macOS system proxy (credentials stripped)
    pub system_source: Option<String>,
}

/// Auto source transparency query (settings page only): goes through the
/// same TTL cache as resolve, returning each source's detected address
/// (None = not set; the row shows a grayed-out "not set")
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

/// Auto's three-tier probe: this process's environment → shell env dump →
/// macOS system proxy. The first two tiers are "terminal semantics"
/// (rc-injected proxies only reach the shell); the third covers
/// system-proxy users (Clash-style) — npm/brew don't read the system proxy
/// layer, so it must be translated into a URL. Source transparency:
/// shell_source is set when either of the first two tiers hits; the system
/// proxy is probed independently (the two UI rows each state their own
/// detection, so even when shell wins, the system row still shows its
/// detected value)
async fn auto_probe() -> AutoProbe {
    if let Some(vars) = shell_proxy_vars_from_dump(&env_snapshot()) {
        return AutoProbe {
            shell_source: vars.display_address(),
            system_source: system_proxy_raw().await.display_address(),
            proxy: vars,
        };
    }
    // Second tier (the main path for packaged builds): a GUI launched from
    // Finder inherits a clean launchd environment; the proxy variables in
    // the user's shell are only obtainable by capturing an env dump from a
    // login + interactive shell (same chain as shellenv's PATH injection)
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

/// Snapshot of this process's environment (proxy variables are directly
/// present when dev is launched from a terminal — no shell needed)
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

/// Extract the proxy quartet from an env dump; None when no channel is
/// present (hand over to the next tier). Values must be URL-shaped
/// (contain `://`) — rc noise defense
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

/// macOS system proxy (`scutil --proxy`) → [`ResolvedProxy`]. HTTP/HTTPS
/// proxies are translated into http:// URLs (a form subprocesses can use);
/// SOCKS goes into all only (same routing rationale as custom). PAC
/// (ProxyAutoConfig) cannot be translated statically and is treated as not
/// found — falls back to direct. When nothing is detected, the result is an
/// empty resolution with source=Direct (display_address is None)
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

/// Parse `scutil --proxy` output (pure function, test anchor). Shape:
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
    // https falls back to the http proxy address when absent
    // (same semantics as browsers)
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

/// Proxy environment variables injected into subprocesses (written in both
/// cases, covering the read habits of npm/brew/git/cargo). Applies to
/// Custom/Direct modes too — the intent of a custom proxy is precisely to
/// route actions through it; with no channel present (Direct) an empty list
/// is returned (equivalent to no injection). no_proxy always contains the
/// localhost trio: proxy tools hijacking loopback requests is a pitfall hit
/// in practice (stargate 407) — subprocesses reaching local services must
/// never be rerouted through a proxy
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

/// User's no_proxy exception list ∪ the localhost trio (shared by client
/// construction and subprocess injection: loopback traffic never goes
/// through a proxy)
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

/// Apply the effective proxy to a reqwest ClientBuilder. The exception
/// list = user's no_proxy ∪ the localhost trio (hard rule: local stubs /
/// loopback never go through a proxy). The socks channel needs the reqwest
/// socks feature — currently not enabled, so socks channels are skipped
/// (subprocess injection is unaffected); add the feature once real
/// SOCKS-only users show up.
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
        // Direct (or channels the engine doesn't recognize yet, e.g. socks)
        // must explicitly cut off reqwest's automatic environment-variable
        // proxy: with no explicit proxy added, reqwest falls back to reading
        // http_proxy et al. from the process environment — if the app was
        // launched from a terminal/launcher carrying proxy variables, the
        // Direct troubleshooting fallback would be silently bypassed and
        // the connectivity test would test nothing
        return builder.no_proxy();
    }
    builder
}

/// Strip the userinfo from a proxy URL (`http://user:pass@host` →
/// `http://host`). Credentials only enter the process environment (same
/// trust domain as a terminal); display/logs/error copy always go through
/// here first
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

/// Proxy URL shape check (gates malformed values at write time;
/// socks4/socks5/socks5h are all accepted — routing only looks at the
/// socks prefix)
pub fn looks_like_proxy_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("http://")
        || u.starts_with("https://")
        || u.starts_with("socks4://")
        || u.starts_with("socks5://")
        || u.starts_with("socks5h://")
}

/// Connectivity test: run one real handshake against [PROBE_URL] through
/// the given resolution and return the elapsed time. Error messages go
/// through [`sanitize_proxy_url`] to strip credentials (reqwest error
/// strings often embed the proxy URL)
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
            // Read a capped amount then discard (handshake + first byte
            // already prove the link; the gh.json body is ~200KB)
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

/// Replace any credentialed proxy URL embedded in an error string with its
/// sanitized form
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

    /// The mode global is a process-level singleton — tests that touch it
    /// (the subprocess-injection trio) share this lock and run serially, to
    /// avoid trampling each other's mode under parallel execution (async
    /// lock: the guard must be held across awaits)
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
        // Multiple @ segments: take the last one (per the URL spec, @ in
        // userinfo must be encoded, but take the tail defensively)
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
        // socks never enters the http/https channels: npm/undici don't
        // understand it and would break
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
        // Noise values (no ://) don't count
        assert!(shell_proxy_vars_from_dump("http_proxy=yes\n").is_none());
        assert!(shell_proxy_vars_from_dump("PATH=/usr/bin\n").is_none());
    }

    #[test]
    fn scutil_parses_enabled_proxies_and_falls_back() {
        let text = "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890\n  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSProxy : 127.0.0.1\n  SOCKSPort : 7891\n}\n";
        let r = parse_scutil_proxy(text).unwrap();
        assert_eq!(r.source, ProxySource::SystemProxy);
        assert_eq!(r.http.as_deref(), Some("http://127.0.0.1:7890"));
        // HTTPS not enabled: falls back to the HTTP proxy
        // (same semantics as browsers)
        assert_eq!(r.https.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(r.all.as_deref(), Some("socks5://127.0.0.1:7891"));

        // All off = None (caller falls back to direct)
        let off = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 0\n}\n";
        assert!(parse_scutil_proxy(off).is_none());
        // HTTPS only: the https channel present, http absent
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

    /// Direct mode injects nothing (equivalent to no injection — does not
    /// override the subprocess's inherited environment)
    #[tokio::test]
    async fn direct_mode_injects_nothing() {
        let _guard = MODE_TEST_LOCK.lock().await;
        set_mode(ProxyMode::Direct);
        assert!(child_env_vars().await.is_empty());
        set_mode(ProxyMode::Auto);
    }

    /// Custom mode injects both http/https channels as four variables in
    /// both cases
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
        // no_proxy always gains the localhost trio (loopback hijack
        // protection)
        assert_eq!(get("no_proxy"), "localhost,127.0.0.1,::1");
        set_mode(ProxyMode::Auto);
    }

    /// A malformed custom URL (hand-edited archive) falls back to direct at
    /// runtime — garbage is never injected into subprocesses
    #[tokio::test]
    async fn malformed_custom_falls_back_to_direct() {
        let _guard = MODE_TEST_LOCK.lock().await;
        set_mode(ProxyMode::Custom {
            url: "127.0.0.1:7890".into(),
        });
        assert!(child_env_vars().await.is_empty());
        set_mode(ProxyMode::Auto);
    }

    /// Exception-list merge: deduplicated completion when a user list is
    /// present, plain localhost trio otherwise
    #[test]
    fn merged_no_proxy_appends_missing_localhost_entries() {
        assert_eq!(merged_no_proxy(None), "localhost,127.0.0.1,::1");
        assert_eq!(
            merged_no_proxy(Some(" corp.local,localhost ")),
            // User entries kept verbatim (spaces included, trimmed at
            // matching time); only missing entries appended
            " corp.local,localhost ,127.0.0.1,::1",
        );
        // Entries already present are not duplicated (compared after trim)
        assert_eq!(
            merged_no_proxy(Some("localhost,127.0.0.1,::1")),
            "localhost,127.0.0.1,::1",
        );
    }

    /// Client construction: a credentialed proxy builds successfully
    /// (runtime-path smoke test; no network access)
    #[test]
    fn apply_to_builder_accepts_credentialed_proxy() {
        let mut r = ResolvedProxy::direct();
        r.http = Some("http://u:p@127.0.0.1:20501".into());
        r.https = Some("http://u:p@127.0.0.1:20501".into());
        let builder = reqwest::Client::builder();
        let builder = apply_to_builder(builder, &r);
        assert!(builder.build().is_ok());
    }

    /// Archive backward compatibility: older network.json files carry only
    /// the mode field — new fields are covered by serde defaults, so
    /// upgrading users' archives stay valid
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

        // Bypass list merged into no_proxy (unit-test anchor for resolve's
        // post-processing)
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
        // Original values first, appended without duplicates, empty
        // entries dropped
        assert_eq!(r.no_proxy.as_deref(), Some("corp.internal,*.corp.com"));
        // No channel (direct): the exception list is left alone
        let mut direct = ResolvedProxy::direct();
        apply_bypass(&mut direct, &["x.com".into()]);
        assert_eq!(direct.no_proxy, None);
    }

    /// New-archive round-trip stability (regression anchor for the serde
    /// flatten + internal-tag combination): serialization (the on-disk form
    /// written by set_network_settings) → deserialization (startup restore)
    /// is field-for-field equal, and key order = declaration order (mode
    /// first, bypass/toggle after)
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

        // Auto/Direct (no extra fields) round-trip the same way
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
