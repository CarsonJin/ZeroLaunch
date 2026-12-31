//! M30: pure web-target classification for the input router.
//!
//! Hard rule (user decision): 宁可漏判不可误判 — anything outside the
//! strict shapes below stays a plain search, including ambiguous dotted
//! numbers (`1.2`), partial IPs (`1.2.3`), out-of-range octets
//! (`999.1.1.1`), unknown TLDs (`readme.txt`) and `ftp://` (not adopted).

/// Explicit-TLD whitelist for bare domains (user-approved M30 list;
/// adjustments go through the task book, never silently).
pub const TLD_WHITELIST: &[&str] = &[
    "com", "cn", "net", "org", "io", "dev", "top", "xyz", "com.cn", "co.jp", "co.uk", "org.cn",
    "edu", "gov", "app",
];

/// What the router recognised in one input line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebTarget {
    /// Openable website. `url` is the FULL target (scheme included; bare
    /// domains get `https://`), `display` is the scheme-stripped body shown
    /// as the row title.
    Site { url: String, display: String },
    /// Mail address. `url` carries the `mailto:` scheme, `display` the bare
    /// address.
    Mail { url: String, display: String },
}

/// Classifies `input` (already trimmed by the router). `None` = keep it as a
/// search query (misses are cheap, false hits are not).
pub fn classify(input: &str) -> Option<WebTarget> {
    // Rule 2/3 “整体无空格” extends to every whitespace + control char.
    if input.is_empty()
        || input
            .chars()
            .any(|c| c.is_whitespace() || (c as u32) < 0x21)
    {
        return None;
    }

    let lowered = input.to_ascii_lowercase();
    // 1. Scheme whitelist (user-confirmed iron targets).
    if let Some(rest) = lowered
        .strip_prefix("https://")
        .or_else(|| lowered.strip_prefix("http://"))
    {
        // Iron target, but still refuse an empty remainder, quotes or
        // backslashes (garbage the shell can only fail on).
        if rest.is_empty() || rest.contains('"') || rest.contains('\\') {
            return None;
        }
        let cut = input.find("://").unwrap_or(0) + 3;
        return Some(WebTarget::Site {
            url: input.to_string(),
            display: input[cut..].to_string(),
        });
    }
    if let Some(rest) = lowered.strip_prefix("mailto:") {
        let addr = &input[7..];
        // Iron target only when the remainder is a recognisable address
        // (a bare `mailto:x` would launch the mail client on garbage).
        if let Some((local, domain)) = rest.split_once('@')
            && valid_local_part(local)
            && valid_domain_part(domain)
        {
            return Some(WebTarget::Mail {
                url: input.to_string(),
                display: addr.to_string(),
            });
        }
        return None;
    }
    if lowered.starts_with("ftp://") {
        return None; // not adopted (task book rule 5)
    }

    // 2. Bare IPv4 (optionally :port and /path). Three-segment shapes are
    // deliberately rejected so version-number searches survive.
    if bare_ipv4(&lowered).is_some() {
        return Some(WebTarget::Site {
            url: format!("https://{input}"),
            display: input.to_string(),
        });
    }

    // 3. Bare email: local@domain with a whitelisted TLD.
    if let Some((local, domain)) = input.split_once('@') {
        if input.matches('@').count() == 1 && valid_local_part(local) && valid_domain_part(domain) {
            return Some(WebTarget::Mail {
                url: format!("mailto:{input}"),
                display: input.to_string(),
            });
        }
        return None;
    }

    // 4. Bare domain: single-label-chain + whitelisted TLD, no port, no
    // slash. Auto-prefixed with https://.
    if lowered.contains('/') || lowered.contains(':') {
        return None;
    }
    if valid_domain_part(&lowered) {
        return Some(WebTarget::Site {
            url: format!("https://{input}"),
            display: input.to_string(),
        });
    }
    None
}

/// Strict four-octet IPv4 with optional `:port` (digits) and `/path`.
/// Returns the host portion on a match. Leading zeros (`01.2.3.4`) are
/// rejected (ambiguity = miss).
fn bare_ipv4(lowered: &str) -> Option<&str> {
    let host = match lowered.find('/') {
        Some(i) => &lowered[..i],
        None => lowered,
    };
    let host = match host.rfind(':') {
        Some(i)
            if i > 0
                && !host[i + 1..].is_empty()
                && host[i + 1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            &host[..i]
        }
        Some(_) => return None, // colon that is not a pure-digit port = miss
        None => host,
    };
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    for p in parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if p.len() > 1 && p.starts_with('0') {
            return None; // leading zero = miss (safer than misjudge)
        }
        if p.parse::<u32>().ok()? > 255 {
            return None;
        }
    }
    // With /path: everything after the slash must be non-space (already
    // checked globally) — accept.
    Some(host)
}

/// RFC-lean local part: ASCII letters/digits and `._%+-` only, non-empty,
/// no leading/trailing/consecutive dots (dot runs invite address bugs).
fn valid_local_part(local: &str) -> bool {
    if local.is_empty() || local.starts_with('.') || local.ends_with('.') {
        return false;
    }
    let mut prev_dot = false;
    for c in local.chars() {
        if c == '.' {
            if prev_dot {
                return false;
            }
            prev_dot = true;
        } else {
            prev_dot = false;
            if !(c.is_ascii_alphanumeric() || matches!(c, '_' | '%' | '+' | '-')) {
                return false;
            }
        }
    }
    true
}

/// Bare domain grammar: `label(.label)*.TLD` with TLD in the strict
/// whitelist (two-segment entries matched first). Labels allow ASCII
/// alphanumerics plus `-` and `_`, never empty, never starting/ending with
/// `-`. Pure all-digit hosts are rejected here so IPv4 fragments like
/// `1.2.3` can never route through the domain arm.
fn valid_domain_part(domain: &str) -> bool {
    if domain.is_empty()
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for l in &labels {
        if l.is_empty()
            || !l
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return false;
        }
        if l.starts_with('-') || l.ends_with('-') {
            return false;
        }
    }
    if labels.iter().all(|l| l.bytes().all(|b| b.is_ascii_digit())) {
        return false; // dotted numbers are IPv4 territory, not domains
    }
    let joined_all = labels.len() >= 3
        && TLD_WHITELIST
            .iter()
            .any(|t| t.contains('.') && *t == labels[labels.len() - 2..].join("."));
    if joined_all {
        return true;
    }
    TLD_WHITELIST
        .iter()
        .any(|t| !t.contains('.') && *t == labels[labels.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(input: &str) -> Option<WebTarget> {
        classify(input)
    }

    // ---- positives: scheme whitelist (>=3) ----
    #[test]
    fn m30_scheme_targets_route() {
        assert_eq!(
            site("http://baidu.com"),
            Some(WebTarget::Site {
                url: "http://baidu.com".into(),
                display: "baidu.com".into()
            })
        );
        assert_eq!(
            site("https://example.org/path?q=1"),
            Some(WebTarget::Site {
                url: "https://example.org/path?q=1".into(),
                display: "example.org/path?q=1".into()
            })
        );
        assert_eq!(
            site("mailto:someone@example.com"),
            Some(WebTarget::Mail {
                url: "mailto:someone@example.com".into(),
                display: "someone@example.com".into()
            })
        );
    }

    #[test]
    fn m30_scheme_matching_is_case_insensitive() {
        assert_eq!(
            site("HTTPS://Example.COM"),
            Some(WebTarget::Site {
                url: "HTTPS://Example.COM".into(),
                display: "Example.COM".into()
            })
        );
        assert_eq!(
            site("MailTo:User@Example.com"),
            Some(WebTarget::Mail {
                url: "MailTo:User@Example.com".into(),
                display: "User@Example.com".into()
            })
        );
        assert_eq!(
            site("HTTP://127.0.0.1:8080/x"),
            Some(WebTarget::Site {
                url: "HTTP://127.0.0.1:8080/x".into(),
                display: "127.0.0.1:8080/x".into()
            })
        );
    }

    // ---- positives: bare IPv4 (>=3) ----
    #[test]
    fn m30_bare_ipv4_routes_with_https_prefix() {
        assert_eq!(
            site("127.0.0.1"),
            Some(WebTarget::Site {
                url: "https://127.0.0.1".into(),
                display: "127.0.0.1".into()
            })
        );
        assert_eq!(
            site("192.168.1.1:8080/x"),
            Some(WebTarget::Site {
                url: "https://192.168.1.1:8080/x".into(),
                display: "192.168.1.1:8080/x".into()
            })
        );
        assert_eq!(
            site("8.8.8.8/path/here"),
            Some(WebTarget::Site {
                url: "https://8.8.8.8/path/here".into(),
                display: "8.8.8.8/path/here".into()
            })
        );
    }

    // ---- positives: bare domains (>=3, incl. Chinese-site style hosts) ----
    #[test]
    fn m30_bare_domains_route_with_https_prefix() {
        assert_eq!(
            site("baidu.com"),
            Some(WebTarget::Site {
                url: "https://baidu.com".into(),
                display: "baidu.com".into()
            })
        );
        assert_eq!(
            site("www.taobao.com.cn"),
            Some(WebTarget::Site {
                url: "https://www.taobao.com.cn".into(),
                display: "www.taobao.com.cn".into()
            })
        );
        assert_eq!(
            site("example.co.uk"),
            Some(WebTarget::Site {
                url: "https://example.co.uk".into(),
                display: "example.co.uk".into()
            })
        );
        assert_eq!(
            site("my-app_1.dev"),
            Some(WebTarget::Site {
                url: "https://my-app_1.dev".into(),
                display: "my-app_1.dev".into()
            })
        );
    }

    // ---- positives: bare emails (>=3) ----
    #[test]
    fn m30_bare_emails_route_to_mailto() {
        assert_eq!(
            site("user@example.com"),
            Some(WebTarget::Mail {
                url: "mailto:user@example.com".into(),
                display: "user@example.com".into()
            })
        );
        assert_eq!(
            site("first.last+tag@sub.org.cn"),
            Some(WebTarget::Mail {
                url: "mailto:first.last+tag@sub.org.cn".into(),
                display: "first.last+tag@sub.org.cn".into()
            })
        );
        assert_eq!(
            site("me_99%x@app.gov"),
            Some(WebTarget::Mail {
                url: "mailto:me_99%x@app.gov".into(),
                display: "me_99%x@app.gov".into()
            })
        );
    }

    // ---- negatives: every miss listed in the task book, with reasons ----
    #[test]
    fn m30_misses_never_misjudge() {
        // 1.2 — not four octets, and ".2" is no whitelisted TLD → search
        // (also proves decimal arithmetic inputs keep their old fate).
        assert_eq!(classify("1.2"), None);
        // 2.5+3 — contains '+' outside an email local part; not a domain
        // charset match ('+' illegal in labels); router asks calc BEFORE this
        // classifier anyway, and standalone it still misses.
        assert_eq!(classify("2.5+3"), None);
        // 1.2.3 — three-segment IP is explicitly untrusted.
        assert_eq!(classify("1.2.3"), None);
        // 999.1.1.1 — octet out of range; as a domain the last label "1" is
        // no TLD.
        assert_eq!(classify("999.1.1.1"), None);
        // jsq — plain search word, no dot at all.
        assert_eq!(classify("jsq"), None);
        // a.b — TLD "b" not in the whitelist.
        assert_eq!(classify("a.b"), None);
        // readme.txt — TLD "txt" not in the whitelist.
        assert_eq!(classify("readme.txt"), None);
        // Space-containing sentences never qualify (rule 2/3).
        assert_eq!(classify("open baidu.com please"), None);
        assert_eq!(classify("http://bad host.com"), None);
        // user@ — empty domain part.
        assert_eq!(classify("user@"), None);
        // @x.com — empty local part.
        assert_eq!(classify("@x.com"), None);
        // x@y — domain has no dot / no TLD.
        assert_eq!(classify("x@y"), None);
        // ftp:// is not adopted.
        assert_eq!(classify("ftp://example.com"), None);
        assert_eq!(classify("FTP://127.0.0.1"), None);
    }

    #[test]
    fn m30_extra_hardening_misses() {
        assert_eq!(classify("01.2.3.4"), None); // leading-zero octet = miss
        assert_eq!(classify("1.2.3.4.5"), None); // five segments
        assert_eq!(classify("evil.com.cn.exe"), None); // exe not whitelisted
        assert_eq!(classify("double..dot.com"), None); // empty label
        assert_eq!(classify("-dash.com"), None); // label starts with '-'
        assert_eq!(classify("user@@x.com"), None); // two at-signs
        assert_eq!(classify("mail"), None); // single label is not a domain
        assert_eq!(classify("mailto:"), None); // empty remainder
        assert_eq!(classify("mailto:nobody"), None); // no '@' in the address
        assert_eq!(classify("http://"), None); // empty remainder
        assert_eq!(classify(""), None);
        assert_eq!(classify("tab\there.com"), None);
    }

    #[test]
    fn m30_whitelist_membership() {
        // The exact list the task book asked to publish in the final report.
        assert_eq!(
            TLD_WHITELIST,
            &[
                "com", "cn", "net", "org", "io", "dev", "top", "xyz", "com.cn", "co.jp", "co.uk",
                "org.cn", "edu", "gov", "app"
            ]
        );
    }
}
