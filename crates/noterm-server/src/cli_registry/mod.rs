//! Registry adapters: CLI latest-version queries (networking lives only
//! in this layer).
//!
//! Architectural position: the server fetches the latest version and
//! writes it back via `Engine::set_cli_latest` — the engine is "told" the
//! result and never makes requests itself (single state authority,
//! networking at the edge). Adapters follow one governance pattern: a new
//! source = a new file + one dispatch arm in [`Registry::fetch_latest`],
//! with scheduling untouched. Base URLs are injectable — tests point at
//! local stubs, and enterprise mirror environments can override via env
//! vars (`NOTERM_NPM_REGISTRY` etc.).
//!
//! **Results contain deterministic answers only** (see
//! [`FetchOutcome`]): found / confirmed absent (404) enter the result
//! map; keys with network failures / unparseable responses are
//! **absent** — the caller keeps the engine's old latest and old
//! checked_at accordingly, and failed tools naturally get the next
//! recheck. One Wi-Fi hiccup must not erase a known latest into
//! "unchecked".
//!
//! The dispatch key is the **version source** (`VersionSource`), not the
//! install source ("install source decoupled from version source"):
//! npm/pnpm/bun/npx installs all share the npm registry; curl-installed
//! tools with a repo address go through githost; brew/cargo each use
//! their own API.

mod brew;
mod cratesio;
mod githost;
mod npm;

use std::collections::HashMap;

use noterm_engine::VersionSource;

/// Per-request timeout: an occasionally slow registry must not sink the
/// whole batch
const REQUEST_TIMEOUT_SECS: u64 = 5;
/// Concurrency cap within a single source: polite to public registries
/// and keeps tails short
const CONCURRENCY: usize = 4;
/// Per-HTTP-response body cap (2 MB): registry responses are small JSON;
/// an abnormally huge body (route mismatch / malicious service) can cost
/// at most this much memory — anything larger counts as a failure this
/// round
pub(crate) const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Version history entry cap: the timeline block tops out at 8 entries
/// (the v6 .tl shape); adapters truncate here to cut backfill and
/// on-disk size
pub(crate) const HISTORY_CAP: usize = 8;

/// Per-package registry metadata: version, additive description/license
/// and version history (parsed together by the npm/crates.io adapters;
/// fields not found are None — latest/description/license are settled by
/// the engine per their own semantics, and history overwrites in the same
/// batch as latest). (Per-release GitHub Releases summaries once lived
/// here and were removed: with the npm registry as the main
/// check-for-updates path, summaries were the only high-frequency call
/// still sensitive to GitHub rate limits, and the payoff did not justify
/// the combined rate-limit and DNS-pollution exposure.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: String,
    pub description: Option<String>,
    pub license: Option<String>,
    /// Per-release history ((version, ISO time) → newest-first, the first
    /// HISTORY_CAP entries). brew and git sources have no per-release
    /// timestamps and are always None — install times never stand in for
    /// release times
    pub history: Option<Vec<noterm_engine::VersionPoint>>,
}

impl PackageMeta {
    /// Metadata with version only (for sources like githost that have no
    /// description/license/history channel)
    pub fn version_only(version: String) -> Self {
        Self {
            version,
            description: None,
            license: None,
            history: None,
        }
    }
}

/// (version, ISO time) pairs → release history sorted newest-first,
/// deduped by version, truncated to the first HISTORY_CAP entries. Time
/// strings share one format per source (npm `…Z` with milliseconds /
/// crates.io `…Z` with microseconds), so lexicographic order is time
/// order; empty input yields an empty vec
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

/// Three-state result of a single query: `Some(Some(meta))` = found;
/// `Some(None)` = confirmed absent (an explicit registry negative like
/// 404); `None` = failed this round (offline/timeout/rate-limited/
/// unparseable response) — the truth is unknown, so the caller must keep
/// the old value and allow the next recheck.
pub(crate) type FetchOutcome = Option<Option<PackageMeta>>;

/// HTTP client construction: a builder failure (e.g. an unparseable
/// system proxy env) falls back to the default client — never panics:
/// the construction sites sit on GUI startup and async command paths,
/// where a panic would take down the whole shell. Direct-connection form
/// (used for initialization and the pinned test stub); proxy-aware
/// construction goes through [`build_http_with`]
fn build_http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")))
        // Truly direct: without an explicit proxy, reqwest falls back to
        // the process's http_proxy* environment — running tests from a
        // terminal with proxy vars set would let the environment proxy
        // hijack the pinned direct-connection stub (requests to the
        // 127.0.0.1 stub rerouted through the proxy)
        .no_proxy()
        .build()
        .unwrap_or_default()
}

/// Proxy-aware construction: version-check requests share the terminal's
/// channel. The engine side always adds the localhost trio to the
/// no_proxy exception list — local stubs and loopback stay proxy-free
fn build_http_with(resolved: &noterm_engine::proxy::ResolvedProxy) -> reqwest::Client {
    let builder = noterm_engine::proxy::apply_to_builder(
        reqwest::Client::builder().timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS)),
        resolved,
    )
    .user_agent(concat!("noterm/", env!("CARGO_PKG_VERSION")));
    builder.build().unwrap_or_default()
}

/// Two-way failure split of the capped read ([`read_body_capped`]):
/// **TooLarge** (the body itself is a normal response that merely exceeds
/// [`MAX_BODY_BYTES`] — the caller knows "the payload is too big" and can
/// retry a lighter endpoint, see the npm adapter's `/latest` fallback)
/// vs. **Network** (send/stream read error — truth unknown, absent keeps
/// the old value). Default handling unchanged: both failures are absent
/// for [`FetchOutcome`]
pub(crate) enum ReadBodyError {
    TooLarge,
    Network,
}

/// Read a response body with a cap, replacing `resp.json()`'s unbounded
/// read: a known-over-limit Content-Length aborts immediately (TooLarge);
/// exceeding the cap mid-stream aborts too (TooLarge); network/stream
/// read errors map to Network. Whether to use the TooLarge signal to
/// switch to a lighter endpoint is the caller's decision.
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
    /// Proxy-aware HTTP client cache: the key is the currently effective
    /// proxy's
    /// [`noterm_engine::proxy::ResolvedProxy::signature`]; a changed
    /// signature rebuilds in place — changing the proxy in Settings →
    /// Network takes effect hot, with no restart or new Registry. The
    /// test constructor ([`Registry::with_bases`]) pins the direct client
    /// under the [`PINNED`] signature: local stubs must never be hijacked
    /// by the machine's proxy environment
    http_cache: std::sync::Mutex<(String, reqwest::Client)>,
    npm_base: String,
    crates_base: String,
    brew_base: String,
    brew_cask_base: String,
    github_api: String,
    github_token: Option<String>,
}

/// Pinned signature prefix for test construction: real signatures start
/// with the source enum's Debug (`ShellEnv` etc.), which can never collide
/// with this prefix → the with_bases client is never rebuilt on
/// environment changes
const PINNED: &str = "\u{0}pinned";

impl Default for Registry {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Registry {
    /// Production construction: official sources + optional env var
    /// overrides (enterprise mirror scenarios)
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

    /// Test construction: bases point at local stubs (the cask base
    /// defaults to the brew base's origin)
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

    /// The HTTP client to use right now: cached by the effective proxy
    /// signature; a changed signature (proxy edited in settings /
    /// environment proxy flipped) rebuilds in place. reqwest::Client is
    /// Arc-backed, so cloning is cheap
    pub(crate) async fn http(&self) -> reqwest::Client {
        // The test stub (PINNED) short-circuits before resolution: no
        // global proxy state touched, no real shell spawned — the pinned
        // direct client is exactly what local stubs want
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

    /// Chainable test-constructor extension: point the GitHub API base at
    /// a local stub too (the default is the real api.github.com; stub
    /// tests for the GitRepo version source need it overridden)
    pub fn with_github_api(mut self, api: impl Into<String>) -> Self {
        self.github_api = api.into();
        self
    }

    /// Query the latest version and metadata for a batch of targets
    /// (package names or repo identities) by version source. The returned
    /// `ident → metadata` map holds **deterministic answers only**:
    /// `Some(meta)` = found; `None` = confirmed absent (an explicit
    /// negative like 404). **Keys whose query failed are not in the
    /// map** — the caller keeps their old latest and old checked_at, so
    /// failed tools are not blocked by TTL and the next check retries
    /// them naturally. A GitRepo group's ident is always a single repo;
    /// the deterministic answer maps to every key in the group
    /// (whole-group failure = all absent).
    pub async fn fetch_latest(
        &self,
        target: &VersionSource,
        idents: &[String],
    ) -> HashMap<String, Option<PackageMeta>> {
        // Resolve the current proxy once per batch (the signature cache
        // absorbs it; shell dumps go through TTL)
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
                    // Only a deterministic answer is broadcast to every
                    // key in the group; whole-group failure = all absent
                    // (old values kept for a recheck)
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

/// Run a batch of async requests with bounded concurrency (shared per
/// source). Each item yields a [`FetchOutcome`]: only deterministic
/// answers enter the result map, failures are absent — the batch is never
/// sunk and old values are never erased.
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
            // Some(value) catches both deterministic answers: found
            // (value=Some) and confirmed absent (value=None, 404); the
            // outer None = failed this round → absent (old value kept for
            // a recheck), not in the map
            if let Some(Ok((pkg, Some(value)))) = set.join_next().await {
                out.insert(pkg, value);
            }
        }
    }
    // The drain phase must accept every join result before
    // pattern-filtering — a direct `while let Some(Ok((pkg, Some(v))))`
    // would stop the loop at the first failure and lose every success
    // completing after it (results drift with task completion order; hit
    // in practice)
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

    /// Three-state unit test for bounded_fetch: Some(Some) found /
    /// Some(None) confirmed absent (404, must enter the map as a None
    /// value) / None failed (absent) — the layer above keeps old values
    /// accordingly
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
        let hit = out
            .get("hit")
            .cloned()
            .flatten()
            .expect("found entries must be present");
        assert_eq!(hit.version, "1.0.0");
        assert_eq!(hit.description.as_deref(), Some("demo"));
        assert_eq!(hit.license.as_deref(), Some("MIT"));
        assert_eq!(
            out.get("gone"),
            Some(&None),
            "confirmed-absent must be present as a None value"
        );
        assert_eq!(out.get("fail"), None, "failed entries must be absent");
    }
}
