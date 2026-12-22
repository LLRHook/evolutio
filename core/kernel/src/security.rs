use std::collections::HashSet;
use std::sync::Mutex;

use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};

pub const PLAY_COOKIE_NAME: &str = "evolutio_play";
pub const KEEPER_COOKIE_NAME: &str = "evolutio_keeper";

pub const PLAY_CSP: &str = "default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'; connect-src 'self' data: blob:; frame-src 'self' blob:; form-action 'self'; base-uri 'self'; frame-ancestors 'self'";
pub const KEEPER_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src 'self'; form-action 'self'; base-uri 'self'; frame-ancestors 'none'";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginKind {
    Play,
    Keeper,
}

pub struct OriginGuard {
    pub kind: OriginKind,
    pub port: u16,
    pub cookie_name: &'static str,
    session_cookie: String,
    one_time_tokens: Mutex<HashSet<String>>,
}

impl OriginGuard {
    pub fn new(kind: OriginKind, port: u16) -> Self {
        let cookie_name = match kind {
            OriginKind::Play => PLAY_COOKIE_NAME,
            OriginKind::Keeper => KEEPER_COOKIE_NAME,
        };
        Self {
            kind,
            port,
            cookie_name,
            session_cookie: random_hex(32),
            one_time_tokens: Mutex::new(HashSet::new()),
        }
    }

    pub fn expected_host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn expected_origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Mints a new single-use exchange token for this origin.
    pub fn mint_token(&self) -> String {
        let token = random_hex(32);
        let mut set = self.one_time_tokens.lock().unwrap();
        set.insert(token.clone());
        token
    }

    /// Exchanges a single-use token for the session cookie value.
    pub fn exchange_token(&self, candidate: &str) -> Option<String> {
        let mut set = self.one_time_tokens.lock().unwrap();
        let matched = set
            .iter()
            .find(|t| constant_time_eq(t.as_bytes(), candidate.as_bytes()))
            .cloned();
        if let Some(tok) = matched {
            set.remove(&tok);
            Some(self.session_cookie.clone())
        } else {
            None
        }
    }

    /// Verifies that the Host header is present exactly once and matches `127.0.0.1:<port>`.
    pub fn verify_host(&self, headers: &HeaderMap) -> bool {
        let mut iter = headers.get_all(header::HOST).iter();
        let Some(val) = iter.next() else {
            return false;
        };
        if iter.next().is_some() {
            return false;
        }
        let Ok(host_str) = val.to_str() else {
            return false;
        };
        host_str == self.expected_host()
    }

    /// Verifies the Origin header:
    /// - For non-GET/HEAD requests, Origin MUST be present and MUST equal `http://127.0.0.1:<port>`.
    /// - For GET/HEAD requests, if Origin is present it MUST equal `http://127.0.0.1:<port>`.
    pub fn verify_origin(&self, method: &Method, headers: &HeaderMap) -> bool {
        let expected = self.expected_origin();
        let origin_headers: Vec<_> = headers.get_all(header::ORIGIN).iter().collect();
        if origin_headers.len() > 1 {
            return false;
        }
        if *method == Method::GET || *method == Method::HEAD {
            match origin_headers.first() {
                None => true,
                Some(v) => v.to_str().is_ok_and(|s| s == expected),
            }
        } else {
            match origin_headers.first() {
                None => false,
                Some(v) => v.to_str().is_ok_and(|s| s == expected),
            }
        }
    }

    /// Verifies the session cookie for THIS origin (rejecting missing or other-origin cookies).
    pub fn verify_cookie(&self, headers: &HeaderMap) -> bool {
        for cookie_hdr in headers.get_all(header::COOKIE) {
            let Ok(s) = cookie_hdr.to_str() else {
                continue;
            };
            for pair in s.split(';') {
                let Some((k, v)) = pair.trim().split_once('=') else {
                    continue;
                };
                if k.trim() == self.cookie_name
                    && constant_time_eq(v.trim().as_bytes(), self.session_cookie.as_bytes())
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn set_cookie_header_value(&self) -> HeaderValue {
        let val = format!(
            "{}={}; HttpOnly; SameSite=Strict; Path=/",
            self.cookie_name, self.session_cookie
        );
        HeaderValue::from_str(&val).expect("valid cookie header")
    }

    pub fn apply_security_headers(&self, headers: &mut HeaderMap) {
        headers.insert(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        match self.kind {
            OriginKind::Play => {
                headers.insert(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(PLAY_CSP),
                );
            }
            OriginKind::Keeper => {
                headers.insert(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(KEEPER_CSP),
                );
                headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
                headers.insert(
                    header::REFERRER_POLICY,
                    HeaderValue::from_static("no-referrer"),
                );
                headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            }
        }
    }

    /// Handles token exchange on `/_auth?token=...&next=...` or `/?token=...`.
    pub fn build_auth_redirect(&self, token: &str, next: &str) -> Response {
        let safe_next = sanitize_next_path(next);
        if self.exchange_token(token).is_some() {
            let mut resp = Redirect::to(&safe_next).into_response();
            resp.headers_mut()
                .insert(header::SET_COOKIE, self.set_cookie_header_value());
            self.apply_security_headers(resp.headers_mut());
            resp
        } else {
            let mut resp =
                (StatusCode::UNAUTHORIZED, "Invalid or expired link token.").into_response();
            self.apply_security_headers(resp.headers_mut());
            resp
        }
    }
}

fn sanitize_next_path(next: &str) -> String {
    if next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.contains('\r')
        && !next.contains('\n')
    {
        next.to_string()
    } else {
        "/".to_string()
    }
}

pub fn random_hex(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).expect("OS random source unavailable");
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
