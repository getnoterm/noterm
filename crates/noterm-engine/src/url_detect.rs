//! Extract local access-entry URLs from service log lines (Phase 3 access
//! entry detection).
//!
//! Strategy: only accept hosts openable on this machine (localhost /
//! 127.0.0.1 / 0.0.0.0 / [::1]); lines carrying framework cue words
//! (Local / Listening / Running on…) take priority; debugger and doc-server
//! noise lines are excluded; 0.0.0.0 is normalized to localhost (equivalent
//! browser semantics, more stable to compare). Accuracy evaluation lives in
//! docs/research/access-url-detection.md.

/// Allowlist of local hosts (lowercased before matching; IPv6 in
/// bracket-stripped form)
const HOST_ALLOWLIST: [&str; 4] = ["localhost", "127.0.0.1", "0.0.0.0", "::1"];

/// Common cue words when frameworks print a local entry (a hit gives that
/// line's URL priority)
const LINE_HINTS: [&str; 8] = [
    "local",
    "listening",
    "running on",
    "available",
    "serving",
    "ready",
    "started",
    "address",
];

/// Noise-line exclusion words: debugger / docs / hot-reload and other
/// localhost URLs that are not access entries
const LINE_EXCLUDES: [&str; 5] = ["inspect", "debugger", "devtools", "docs", "hmr"];

/// Terminator characters for a URL token (space, quotes, parens, slash,
/// comma, etc.)
fn is_url_terminator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'/' | b'"' | b'\'' | b'`' | b')' | b'(' | b',' | b'<' | b'>'
    )
}

/// Parse host and port from a URL token (e.g. "localhost:5173" /
/// "0.0.0.0:8123" / "[::1]:8080"); valid only when the host is in the
/// allowlist; 0.0.0.0 / [::1] / 127.0.0.1 all normalize to localhost.
fn parse_host_port(token: &str) -> Option<(String, Option<String>)> {
    let (host, port) = if let Some(rest) = token.strip_prefix('[') {
        // IPv6 form [::1]:8080
        let close = rest.find(']')?;
        let port = rest[close + 1..].strip_prefix(':').map(str::to_string);
        (rest[..close].to_string(), port)
    } else {
        match token.rfind(':') {
            Some(i) => (token[..i].to_string(), Some(token[i + 1..].to_string())),
            None => (token.to_string(), None),
        }
    };
    let host_lower = host.to_ascii_lowercase();
    if !HOST_ALLOWLIST.contains(&host_lower.as_str()) {
        return None;
    }
    // Normalization: equivalent browser semantics (127.0.0.1 / 0.0.0.0 /
    // [::1] all point at this machine), unified as localhost
    Some(("localhost".to_string(), port))
}

/// Extract an access-entry URL from a single log line. When multiple URLs
/// appear, lines carrying cue words win as a whole; within a line, the first
/// valid one in order of appearance is taken.
pub fn extract_local_url(line: &str) -> Option<String> {
    // to_ascii_lowercase preserves byte length, so indices into the
    // lowercase copy can slice the original
    let lower = line.to_ascii_lowercase();
    if LINE_EXCLUDES.iter().any(|k| lower.contains(k)) {
        return None;
    }
    let hinted = LINE_HINTS.iter().any(|k| lower.contains(k));

    let mut fallback: Option<String> = None;
    for (idx, _) in lower.match_indices("http") {
        let (scheme_len, rest) = if lower[idx..].starts_with("https://") {
            (8, &line[idx + 8..])
        } else if lower[idx..].starts_with("http://") {
            (7, &line[idx + 7..])
        } else {
            continue;
        };
        let bytes = rest.as_bytes();
        let mut end = 0;
        while end < bytes.len() && !is_url_terminator(bytes[end]) {
            end += 1;
        }
        let Some((host, port)) = parse_host_port(&rest[..end]) else {
            continue;
        };
        let url = format!(
            "{}{host}{}",
            &lower[idx..idx + scheme_len],
            port.map(|p| format!(":{p}")).unwrap_or_default()
        );
        if hinted {
            return Some(url);
        }
        if fallback.is_none() {
            fallback = Some(url);
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::extract_local_url;

    #[test]
    fn vite_local_line() {
        assert_eq!(
            extract_local_url("➜  Local:   http://localhost:5173/"),
            Some("http://localhost:5173".into())
        );
    }

    #[test]
    fn uvicorn_zero_host_normalized() {
        assert_eq!(
            extract_local_url(
                "INFO:     Uvicorn running on http://0.0.0.0:8000 (Press CTRL+C to quit)"
            ),
            Some("http://localhost:8000".into())
        );
    }

    #[test]
    fn flask_and_rails_styles() {
        assert_eq!(
            extract_local_url(" * Running on http://127.0.0.1:5000"),
            Some("http://localhost:5000".into())
        );
        assert_eq!(
            extract_local_url("* Listening on http://127.0.0.1:3000"),
            Some("http://localhost:3000".into())
        );
    }

    #[test]
    fn python_http_server_parenthesized() {
        assert_eq!(
            extract_local_url("Serving HTTP on 0.0.0.0 port 8123 (http://0.0.0.0:8123/) ..."),
            Some("http://localhost:8123".into())
        );
    }

    #[test]
    fn ipv6_and_https_preserved() {
        assert_eq!(
            extract_local_url("Listening at http://[::1]:8080"),
            Some("http://localhost:8080".into())
        );
        assert_eq!(
            extract_local_url("ready - https://localhost:4443 started"),
            Some("https://localhost:4443".into())
        );
    }

    #[test]
    fn debugger_and_docs_lines_rejected() {
        assert_eq!(
            extract_local_url("Debugger listening on ws://127.0.0.1:9229"),
            None
        );
        assert_eq!(
            extract_local_url("API docs at http://localhost:9999/docs"),
            None
        );
        assert_eq!(
            extract_local_url("devtools probe http://localhost:9229/json"),
            None
        );
    }

    #[test]
    fn external_hosts_rejected() {
        assert_eq!(
            extract_local_url("For help, see https://example.com/getting-started"),
            None
        );
        assert_eq!(
            extract_local_url("➜  Network: http://192.168.1.5:5173/"),
            None
        );
    }

    #[test]
    fn unhinted_line_still_matches_as_fallback() {
        assert_eq!(
            extract_local_url("http://localhost:4000"),
            Some("http://localhost:4000".into())
        );
    }

    #[test]
    fn hinted_line_wins_over_noise() {
        // External link and local entry mixed in one line: the cue-word
        // line takes the local URL directly
        assert_eq!(
            extract_local_url("Join https://vite.dev! ➜ Local: http://localhost:5173/"),
            Some("http://localhost:5173".into())
        );
    }
}
