//! One bounded boundary for untrusted diagnostic text, before storage or display.
const LIMIT: usize = 1024;

/// Best-effort recognition of yt-dlp's ERROR: [IE_NAME] convention, never URLs.
/// Generic log prefixes and generic extractors do not identify a site extractor.
pub(super) fn extractor_prefix(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix("ERROR: [")?;
    let (name, tail) = rest.split_once(']')?;
    if name.len() > 64
        || !name.bytes().next()?.is_ascii_alphabetic()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:+".contains(&b))
        || !tail.starts_with(char::is_whitespace)
        || tail.trim().is_empty()
        || [
            "generic", "download", "debug", "info", "warning", "error", "http", "https", "ffmpeg",
            "redacted",
        ]
        .contains(&name.to_ascii_lowercase().as_str())
    {
        return None;
    }
    Some((name, tail.trim_start()))
}

pub(super) fn diagnostic(text: &str) -> String {
    // Bound work as well as retained output. Remove terminal escape sequences.
    let mut plain = String::new();
    let mut escape = false;
    for c in text.chars().take(16384) {
        if c == '\u{1b}' {
            escape = true;
            continue;
        }
        if escape {
            if c.is_ascii_alphabetic() {
                escape = false;
            }
            continue;
        }
        if c == '\n' || c == '\r' {
            plain.push('\n');
        } else if !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            plain.push(c);
        } else {
            plain.push(' ');
        }
    }
    let mut output = String::new();
    let mut credentials = false;
    for original in plain.lines().filter(|l| !l.trim().is_empty()) {
        let mut body = original;
        let heading = if let Some((name, tail)) = extractor_prefix(original) {
            body = tail;
            if let Some((id, detail)) = tail.split_once(": ")
                && (!id.contains(char::is_whitespace) || id.contains(['/', '\\', '?']))
            {
                body = detail;
            }
            format!("ERROR: [{name}] ")
        } else {
            String::new()
        };
        // Remove addresses and paths before checking header/credential prose:
        // a query token must not cause the surrounding error text to disappear.
        let mut body = redact_tokens(body);
        let lower = body.to_ascii_lowercase();
        let sensitive = [
            "cookie",
            "authorization",
            "bearer ",
            "header",
            "session",
            "token",
            "signature",
            "password",
            "api-key",
            "api_key",
            "referer:",
            "user-agent:",
        ]
        .iter()
        .any(|word| lower.contains(word))
            || lower.trim_start().starts_with("x-");
        let continuation = credentials && original.starts_with(char::is_whitespace);
        let header = [
            "cookie:",
            "set-cookie:",
            "authorization:",
            "proxy-authorization:",
            "x-",
            "http-header",
        ]
        .iter()
        .any(|prefix| lower.trim_start().starts_with(prefix));
        credentials = header || continuation;
        if sensitive || continuation {
            // A credential-bearing line can also contain useful HTTP evidence.
            // Keep only the recognizable prefix and three digits, never its
            // arbitrary suffix (which might contain more credentials).
            body = http_excerpt(&body).unwrap_or_else(|| "[redacted]".into());
        }
        let safe = format!("{heading}{body}");
        if !output.is_empty() && output.len() < LIMIT {
            output.push('\n');
        }
        for c in safe.trim().chars() {
            if output.len() + c.len_utf8() > LIMIT {
                return output;
            }
            output.push(c);
        }
    }
    output
}

fn redact_tokens(body: &str) -> String {
    let mut safe = String::new();
    let mut private_quote = None;
    for token in body.split_whitespace() {
        if let Some(quote) = private_quote {
            if token.contains(quote) {
                private_quote = None;
            }
            continue;
        }
        if !safe.is_empty() {
            safe.push(' ');
        }
        let private =
            token.contains(['/', '\\', '?', '=']) || token.to_ascii_lowercase().contains("%2f");
        if private
            && let Some(quote @ ('\'' | '"')) = token.chars().next()
            && !token[quote.len_utf8()..].contains(quote)
        {
            private_quote = Some(quote);
        }
        safe.push_str(if private { "[redacted]" } else { token });
    }
    safe
}
fn http_excerpt(text: &str) -> Option<String> {
    for prefix in ["HTTP Error ", "HTTP error ", "HTTP ", "Server returned "] {
        if let Some((_, tail)) = text.split_once(prefix) {
            let code: String = tail.chars().take(3).collect();
            if code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit()) {
                return Some(format!("{prefix}{code}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_error_while_removing_private_identifiers() {
        let text = "ERROR: [LxhereSite] shows/private/movie?session=secret: Unable to download JSON metadata: HTTP Error 403: Forbidden";
        let safe = diagnostic(text);
        assert!(safe.contains("HTTP Error 403: Forbidden"));
        assert!(safe.contains("Unable to download JSON metadata"));
        let multiline = diagnostic(
            "ERROR: [LxhereSite] shows/private?session=SECRET:\n  Unable to download JSON metadata:\n  HTTP Error 403: Forbidden",
        );
        assert!(multiline.contains("Unable to download JSON metadata"));
        assert!(!multiline.contains("SECRET"));
        // Credential marker must not discard the useful failure description.
        assert!(!safe.contains("secret") && !safe.contains("shows/"));
        let safe = diagnostic(
            "ERROR: [LxhereSite] shows/private/movie: Unable to download JSON metadata: HTTP Error 403: Forbidden",
        );
        assert_eq!(
            safe,
            "ERROR: [LxhereSite] Unable to download JSON metadata: HTTP Error 403: Forbidden"
        );
    }
    #[test]
    fn secrets_urls_paths_headers_and_unicode_are_bounded() {
        for text in [
            "https://host/path?key=SECRET HTTP Error 403: Forbidden",
            "open /private/SECRET failed",
            "open shows/SECRET failed",
            "Authorization: Bearer SECRET",
            "Cookie: SECRET",
            "X-Secret: SECRET",
            "session_id=SECRET",
            "file C:\\private\\SECRET failed",
            "Cookie: SECRET\n  SECRET",
            "Cookie: SECRET HTTP Error 403 authorization: SECRET",
            "Could not open '/private/title SECRET.mp4': HTTP Error 403",
            "Could not open \"shows/private title SECRET.mp4\": HTTP Error 403",
        ] {
            assert!(!diagnostic(text).contains("SECRET"), "{text}");
        }
        assert!(
            diagnostic("https://host/private?key=SECRET HTTP Error 403: Forbidden")
                .contains("HTTP Error 403")
        );
        let safe = diagnostic("Failed to open https://host/media?token=SECRET: HTTP 403 Forbidden");
        assert!(safe.contains("HTTP 403 Forbidden"));
        assert!(!safe.contains("SECRET"));
        let bounded = diagnostic(&"雪".repeat(2000));
        assert!(bounded.len() <= LIMIT && !bounded.is_empty());
        assert_eq!(
            diagnostic(&diagnostic(
                "ERROR: [Site] x/y: Unable to download metadata: HTTP Error 403"
            )),
            diagnostic("ERROR: [Site] x/y: Unable to download metadata: HTTP Error 403")
        );
        assert!(!diagnostic("\u{1b}[31mERROR\u{1b}[0m\u{202e}").contains('\u{1b}'));
    }
}
