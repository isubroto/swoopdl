//! HTTP download rules adapted from Mister Download Manager 1783656
//! (ipc/src/siterules.rs and app/src/requestedit.rs), GPL-3.0-or-later.
use crate::{Options, Proxy};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use url::Url;

/// One rule: the sites it is for and what their downloads get.

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteRule {
    pub site: String,
    pub user_agent: String,
    pub headers: Vec<(String, String)>,
    pub connections: Option<u32>,
    pub proxy: Option<String>,
}
impl std::fmt::Debug for SiteRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SiteRule")
            .field("site", &self.site)
            .finish_non_exhaustive()
    }
}
pub fn proxy_url(typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return None;
    }
    let full = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("http://{typed}")
    };
    let url = Url::parse(&full).ok()?;
    let schemes = ["http", "https", "socks5", "socks5h", "socks4", "socks4a"];
    (schemes.contains(&url.scheme())
        && url.host_str().is_some_and(|h| !h.is_empty())
        && matches!(url.path(), "" | "/")
        && url.fragment().is_none()
        && url.query().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| full.trim_end_matches('/').to_owned())
}
pub fn matches(url: &Url, pattern: &str) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let pattern = pattern.trim().to_ascii_lowercase();
    let (scheme, rest) = match pattern.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, pattern.as_str()),
    };
    if scheme.is_some_and(|s| s != url.scheme()) {
        return false;
    }
    let server = rest.split(['/', '?', '#']).next().unwrap_or("");
    // A port after the name, outside an IPv6 address's brackets.
    let (name, port) = match server.rsplit_once(':') {
        Some((name, port))
            if !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && (!name.contains(':') || name.ends_with(']')) =>
        {
            let Ok(port) = port.parse::<u16>() else {
                return false;
            };
            (name, Some(port))
        }
        _ => (server, None),
    };
    let name = name.trim_end_matches('.');
    // "" names nothing, nor does "**" (a typo of "*", which names every site).
    if name.is_empty() || name.len() > 1 && name.bytes().all(|b| b == b'*') {
        return false;
    }
    if port.is_some_and(|p| Some(p) != url.port_or_known_default()) {
        return false;
    }
    glob(name.as_bytes(), host.as_bytes())
}

/// `*` matches any run of bytes (none included), every other byte itself.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // Where the last `*` was, and the text position it is matched up to.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((sp, st)) = star {
            // The `*` takes one more byte.
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|b| *b == b'*')
}

/// Select the first matching value independently for each setting and header.
pub fn for_url(rules: &[SiteRule], url: &Url) -> SiteRule {
    let mut out = SiteRule::default();
    for rule in rules.iter().filter(|r| matches(url, &r.site)) {
        let agent = rule.user_agent.trim();
        if out.user_agent.is_empty() && !agent.is_empty() {
            out.user_agent = agent.to_owned();
        }

        out.connections = out.connections.or(rule.connections);
        if out.proxy.is_none() {
            out.proxy.clone_from(&rule.proxy);
        }
        for (name, value) in &rule.headers {
            if !out
                .headers
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(name))
            {
                out.headers.push((name.clone(), value.clone()));
            }
        }
    }
    out
}

/// Headers SDL sets itself for each request, which a rule or a download may not: they say how
/// the request is made (its range, its connection), not what is asked.
pub const RESERVED_HEADERS: [&str; 12] = [
    "host",
    "range",
    "if-range",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "expect",
];

/// Why a line of headers was refused ([`parse_headers`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// Line `n` (from 1) has no `Name: value` shape.
    NoColon(usize),
    /// Line `n`'s name has a character a header's name can't have.
    BadName(usize),
    /// Line `n`'s value has a control character.
    BadValue(usize),
    /// Line `n` names a header SDL sets itself ([`RESERVED_HEADERS`]).
    Reserved(usize, String),
}

/// Headers typed one a line, `Name: value` (blank lines skipped). A name is a token (RFC 9110:
/// letters, digits and `!#$%&'*+-.^_`|~`); a value has no control characters but tabs.
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>, HeaderError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':').ok_or(HeaderError::NoColon(n))?;
        let (name, value) = (name.trim(), value.trim());
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        if name.is_empty() || !name.bytes().all(token) {
            return Err(HeaderError::BadName(n));
        }
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err(HeaderError::BadValue(n));
        }
        if RESERVED_HEADERS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(name))
        {
            return Err(HeaderError::Reserved(n, name.to_owned()));
        }
        out.push((name.to_owned(), value.to_owned()));
    }
    Ok(out)
}

/// `headers` one a line, as [`parse_headers`] reads them back.
pub fn headers_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(n, v)| format!("{n}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn add_headers(headers: &mut HeaderMap, agent: &mut Option<String>, list: &[(String, String)]) {
    for (name, value) in list {
        if name.eq_ignore_ascii_case("user-agent") {
            *agent = Some(value.clone());
            continue;
        }
        if RESERVED_HEADERS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(name))
        {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(n, v);
        }
    }
}

impl SiteRule {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.site.is_empty() {
            let p = self.site.trim().replace('*', "x");
            let p = if p.contains("://") {
                p
            } else {
                format!("https://{p}")
            };
            let u = Url::parse(&p).map_err(|_| "Invalid site pattern")?;
            if !matches!(u.scheme(), "http" | "https")
                || !matches(&u, &self.site)
                || u.path() != "/"
                || u.query().is_some()
                || u.fragment().is_some()
                || self.site.contains('@')
            {
                return Err("Invalid site pattern");
            }
        }
        if self.connections.is_some_and(|n| !(1..=128).contains(&n)) {
            return Err("Invalid connection count");
        }
        if self
            .proxy
            .as_deref()
            .is_some_and(|s| !s.is_empty() && proxy_url(s).is_none())
        {
            return Err("Invalid proxy address");
        }
        if !self.user_agent.is_empty() && HeaderValue::from_str(&self.user_agent).is_err() {
            return Err("Invalid User-Agent");
        }
        for (i, (name, v)) in self.headers.iter().enumerate() {
            if HeaderName::from_bytes(name.as_bytes()).is_err()
                || HeaderValue::from_str(v).is_err()
                || RESERVED_HEADERS
                    .iter()
                    .chain(
                        [
                            "user-agent",
                            "authorization",
                            "cookie",
                            "proxy-authorization",
                            "accept-encoding",
                            "if-match",
                            "if-none-match",
                            "if-modified-since",
                            "if-unmodified-since",
                        ]
                        .iter(),
                    )
                    .any(|n| name.eq_ignore_ascii_case(n))
                || self.headers[..i]
                    .iter()
                    .any(|(n, _)| name.eq_ignore_ascii_case(n))
            {
                return Err("Invalid, reserved or duplicate header");
            }
        }
        Ok(())
    }
    pub fn apply(&self, headers: &mut HeaderMap, opts: &mut Options, limit: u32) {
        if self.validate().is_err() {
            return;
        }
        let mut agent = None;
        add_headers(headers, &mut agent, &self.headers);
        if !self.user_agent.trim().is_empty() {
            headers.insert(
                reqwest::header::USER_AGENT,
                HeaderValue::from_str(self.user_agent.trim()).unwrap(),
            );
            opts.agent_fallback = None;
        }
        for name in self
            .headers
            .iter()
            .map(|(n, _)| n.as_str())
            .chain((!self.user_agent.trim().is_empty()).then_some("user-agent"))
        {
            if let Some(v) = headers.get_mut(name) {
                v.set_sensitive(true);
            }
        }
        if !self.headers.is_empty() || !self.user_agent.trim().is_empty() {
            opts.scoped_request = true;
        }
        if let Some(n) = self.connections {
            opts.max_connections = n.clamp(1, limit);
            opts.priority = None;
        }
        match self.proxy.as_deref() {
            None => {}
            Some("") => opts.proxy = Proxy::None,
            Some(s) => {
                opts.proxy = Proxy::Manual {
                    url: proxy_url(s).unwrap(),
                    login: None,
                    http: true,
                    https: true,
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn a_name_matches_its_own_host_only() {
        let u = url("https://dl.example.com/file.zip");
        assert!(matches(&u, "dl.example.com"));
        assert!(matches(&u, "DL.Example.COM"));
        assert!(matches(&u, " dl.example.com "));
        assert!(matches(&url("https://dl.example.com./f"), "dl.example.com"));
        assert!(matches(&u, "dl.example.com."));
        assert!(!matches(&u, "example.com"));
        assert!(!matches(&u, "l.example.com"));
        assert!(!matches(&u, "dl.example.co"));
        assert!(!matches(&u, ""));
        assert!(!matches(&u, "   "));
    }

    /// `*` is any text, dots included, and `*.example.com` doesn't name example.com itself.
    #[test]
    fn a_star_is_any_text() {
        let sub = url("https://a.b.example.com/x");
        let bare = url("https://example.com/x");
        assert!(matches(&sub, "*.example.com"));
        assert!(!matches(&bare, "*.example.com"));
        assert!(!matches(&url("https://badexample.com/x"), "*.example.com"));
        assert!(matches(&url("https://badexample.com/x"), "*example.com"));
        assert!(matches(
            &url("https://files3.example.net/x"),
            "files*.example.net"
        ));
        assert!(!matches(
            &url("https://files3.example.org/x"),
            "files*.example.net"
        ));
        assert!(matches(&url("http://127.0.0.1:8771/x"), "127.0.0.*"));
        assert!(matches(&sub, "*"));
        assert!(matches(&sub, "*.*.example.com"));
        assert!(!matches(&url("https://b.example.com/x"), "*.*.example.com"));
        assert!(matches(&sub, "a.*.com"));
        assert!(!matches(&sub, "**"), "a typo names nothing");
    }

    #[test]
    fn a_scheme_or_a_port_narrows_it() {
        let http = url("http://example.com:8080/x");
        assert!(matches(&http, "http://example.com"));
        assert!(!matches(&http, "https://example.com"));
        assert!(matches(&http, "example.com:8080"));
        assert!(!matches(&http, "example.com:8081"));
        assert!(matches(&url("https://example.com/x"), "example.com:443"));
        assert!(matches(&http, "http://example.com:8080/any/path?q"));
        assert!(matches(&url("ftp://example.com/x"), "ftp://example.com"));
        assert!(matches(&url("http://[::1]:8080/x"), "[::1]"));
        assert!(matches(&url("http://[::1]:8080/x"), "[::1]:8080"));
        assert!(!matches(&url("http://[::1]:8080/x"), "[::1]:9"));
    }

    /// The first rule that matches and sets a setting gives it, whatever comes after: a wildcard
    /// before a name wins, and of two rules for one pattern, the first.
    #[test]
    fn rule_order() {
        let mut a = SiteRule {
            site: "*.test".into(),
            user_agent: "first".into(),
            headers: vec![("X-Test".into(), "one".into())],
            ..Default::default()
        };
        let b = SiteRule {
            site: "a.test".into(),
            user_agent: "last".into(),
            headers: vec![("x-test".into(), "two".into())],
            connections: Some(3),
            ..Default::default()
        };
        let result = for_url(&[a.clone(), b], &url("https://a.test"));
        assert_eq!(result.user_agent, "first");
        assert_eq!(result.headers, a.headers);
        assert_eq!(result.connections, Some(3));
        a.headers.push(("Range".into(), "bad".into()));
        assert!(a.validate().is_err());
    }
}
