//! 从服务日志行提取本机访问入口 URL（Phase 3 访问入口识别）。
//!
//! 策略：只认本机可打开的主机（localhost / 127.0.0.1 / 0.0.0.0 / [::1]），
//! 带框架提示词（Local / Listening / Running on…）的行优先，排除调试器与
//! 文档服务类干扰行；0.0.0.0 归一化为 localhost（浏览器语义等价、比较稳定）。
//! 识别准确率评估见 docs/research/access-url-detection.md。

/// 本机主机白名单（匹配前已转小写；IPv6 为剥掉方括号后的形式）
const HOST_ALLOWLIST: [&str; 4] = ["localhost", "127.0.0.1", "0.0.0.0", "::1"];

/// 框架输出"本机入口"时的常见提示词（命中则该行 URL 优先采用）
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

/// 干扰行排除词：调试器 / 文档 / 热更新等非访问入口的 localhost URL
const LINE_EXCLUDES: [&str; 5] = ["inspect", "debugger", "devtools", "docs", "hmr"];

/// URL 令牌的终止字符（空格、引号、括号、斜杠、逗号等）
fn is_url_terminator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'/' | b'"' | b'\'' | b'`' | b')' | b'(' | b',' | b'<' | b'>'
    )
}

/// 从 URL 令牌（如 "localhost:5173" / "0.0.0.0:8123" / "[::1]:8080"）解析主机与端口，
/// 主机在白名单内才有效；0.0.0.0 / [::1] / 127.0.0.1 统一归一化为 localhost。
fn parse_host_port(token: &str) -> Option<(String, Option<String>)> {
    let (host, port) = if let Some(rest) = token.strip_prefix('[') {
        // IPv6 形式 [::1]:8080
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
    // 归一化：浏览器语义等价（127.0.0.1 / 0.0.0.0 / [::1] 均指向本机），统一 localhost
    Some(("localhost".to_string(), port))
}

/// 从一行日志中提取访问入口 URL。行内出现多个 URL 时，带提示词的行整行优先，
/// 同行内按出现顺序取第一个有效者。
pub fn extract_local_url(line: &str) -> Option<String> {
    // to_ascii_lowercase 字节长度不变，可用小写副本的索引回切原文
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
        // 同一行混合外部链接与本机入口：提示词行直接取本机 URL
        assert_eq!(
            extract_local_url("Join https://vite.dev! ➜ Local: http://localhost:5173/"),
            Some("http://localhost:5173".into())
        );
    }
}
