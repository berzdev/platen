//! Protection against browsers being used as a proxy into the scanner.
//!
//! platend has no login (it is meant for a trusted LAN), but every web page the user opens can
//! still make their browser send requests to it:
//!
//! * **DNS rebinding**: evil.example resolves to the scanner's IP after the page loaded, so the
//!   page can read and change everything. Defence: only accept a `Host` header that is an IP
//!   literal, `localhost`, this machine's hostname (also `.local`/`.lan`), or a name allowed with
//!   `--allow-host`.
//! * **CSRF**: a cross-site `POST` without a body needs no CORS preflight. Defence: a request that
//!   changes something must come without `Origin` (curl, scripts) or from an allowed origin.

use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::net::IpAddr;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct HostGuard {
    names: Arc<Vec<String>>,
}

impl HostGuard {
    /// `extra` are additional host names (without port), e.g. a reverse proxy or Tailscale name.
    /// `*` disables the host check (not the origin check of unsafe requests).
    pub fn new(extra: &[String]) -> Self {
        let mut names: Vec<String> = vec!["localhost".into()];
        if let Some(h) = hostname() {
            names.push(format!("{h}.local"));
            names.push(format!("{h}.lan"));
            names.push(h);
        }
        names.extend(extra.iter().map(|s| s.trim().to_ascii_lowercase()));
        names.retain(|n| !n.is_empty());
        HostGuard {
            names: Arc::new(names),
        }
    }

    /// `host` as in a Host header or URL authority: `name`, `name:port`, `1.2.3.4:80`, `[::1]:80`.
    pub fn allows(&self, host: &str) -> bool {
        let name = strip_port(host).to_ascii_lowercase();
        let name = name.trim_end_matches('.');
        if name.parse::<IpAddr>().is_ok() || name == "localhost" || name.ends_with(".localhost") {
            return true;
        }
        self.names.iter().any(|n| n == "*" || n == name)
    }

    fn allows_origin(&self, origin: &str) -> bool {
        // "null" (sandboxed iframes, file://) is never allowed
        let Some(rest) = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
        else {
            return false;
        };
        let authority = rest.split('/').next().unwrap_or("");
        let name = strip_port(authority).to_ascii_lowercase();
        // the wildcard only relaxes the Host check: an origin must be a real allowed name
        name.parse::<IpAddr>().is_ok()
            || name == "localhost"
            || self.names.iter().any(|n| n != "*" && *n == name)
    }
}

fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        // [v6]:port
        return rest.split(']').next().unwrap_or("");
    }
    match host.rsplit_once(':') {
        // a bare IPv6 address has several colons and no port
        Some((h, p)) if !h.contains(':') && p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    }
}

fn hostname() -> Option<String> {
    let h = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())?;
    let h = h.trim().to_ascii_lowercase();
    (!h.is_empty()).then_some(h)
}

pub async fn check(State(g): State<HostGuard>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().authority().map(|a| a.as_str()))
        .unwrap_or("");
    if !g.allows(host) {
        tracing::warn!(
            host,
            "rejected request with unknown Host header (see --allow-host)"
        );
        return (
            StatusCode::FORBIDDEN,
            "platend: unknown host name. Start platend with --allow-host <name> to use this name.\n",
        )
            .into_response();
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe {
        if let Some(origin) = headers.get(header::ORIGIN) {
            let ok = origin.to_str().map(|o| g.allows_origin(o)).unwrap_or(false);
            if !ok {
                tracing::warn!(?origin, "rejected cross-site request");
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(serde_json::json!({ "error": "cross-site request rejected" })),
                )
                    .into_response();
            }
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> HostGuard {
        HostGuard {
            names: Arc::new(vec![
                "localhost".into(),
                "scanbox".into(),
                "scanbox.local".into(),
            ]),
        }
    }

    #[test]
    fn hosts() {
        let g = g();
        for ok in [
            "192.168.1.5:8480",
            "127.0.0.1",
            "[::1]:8480",
            "::1",
            "localhost:5173",
            "ScanBox:8480",
            "scanbox.local",
            "app.localhost",
        ] {
            assert!(g.allows(ok), "{ok}");
        }
        for bad in [
            "evil.example",
            "evil.example:8480",
            "scanbox.evil.example",
            "",
        ] {
            assert!(!g.allows(bad), "{bad}");
        }
    }

    #[test]
    fn origins() {
        let g = g();
        assert!(g.allows_origin("http://localhost:5173"));
        assert!(g.allows_origin("http://192.168.1.5:8480"));
        assert!(g.allows_origin("https://scanbox.local"));
        assert!(!g.allows_origin("null"));
        assert!(!g.allows_origin("https://evil.example"));
        let any = HostGuard {
            names: Arc::new(vec!["*".into()]),
        };
        assert!(any.allows("whatever.example"));
        assert!(!any.allows_origin("https://evil.example"));
    }
}
