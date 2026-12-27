// SPDX-License-Identifier: RPL-1.5
//! Windows login to a job's own web server (NTLM / Negotiate, IDM parity gap 5: intranet IIS, SharePoint, a NAS).
//! These logins belong to one TCP connection, so each request gets a client of its own with one connection
//! (`net::client_single`): the plain request, then the handshake legs on that same connection, then the answer
//! goes back to the normal pipeline. Only the job's origin ever sees it (`Creds::windows`, checked by the
//! caller), only after the user allowed the server or gave a site login for it, and never over HTTP/2.
use crate::net::WinLogin;
use crate::Fail;
use reqwest::{Client, Request, Response};

/// which login the server offers, Negotiate first (Kerberos when the domain has it, else NTLM inside it)
pub fn offered(www_authenticate: &str) -> Option<&'static str> {
    let has = |s: &str| www_authenticate.split(',').any(|p| p.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(s)));
    if has("Negotiate") {
        Some("Negotiate")
    } else if has("NTLM") {
        Some("NTLM")
    } else {
        None
    }
}

fn challenge(r: &Response) -> String {
    r.headers().get_all("www-authenticate").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", ")
}

/// a 401's body is read (at most 64 KiB, 10 s in all) so its connection goes back to the client's pool for the
/// next leg (only the Windows handshake has legs: elsewhere it was dead code, clippy failed on unix CI 2026-12-27)
#[cfg(windows)]
async fn drain(mut r: Response) {
    let mut left = 64 * 1024usize;
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while let Ok(Ok(Some(c))) = tokio::time::timeout_at(end, r.chunk()).await {
        left = left.saturating_sub(c.len());
        if left == 0 {
            break;
        }
    }
}

/// send `req` on `c` (a fresh one-connection client) with the job's Windows login; the final answer is returned
/// as is (a 401 left = the login was refused: the caller's status check says Auth)
pub async fn send(c: &Client, req: Request, w: &WinLogin, map: impl Fn(&reqwest::Error) -> Fail) -> Result<Response, Fail> {
    let again = |q: &Request| q.try_clone().ok_or_else(|| Fail::Io("request with a body".into()));
    let r = c.execute(again(&req)?).await.map_err(|e| map(&e))?;
    if r.status().as_u16() != 401 {
        return Ok(r); // no login asked here (a public file on the same server)
    }
    let Some(pkg) = offered(&challenge(&r)).filter(|_| w.live()) else { return Ok(r) };
    handshake(c, req, w, pkg, r, map).await
}

#[cfg(windows)]
async fn handshake(
    c: &Client,
    req: Request,
    w: &WinLogin,
    pkg: &str,
    first: Response,
    map: impl Fn(&reqwest::Error) -> Fail,
) -> Result<Response, Fail> {
    use gdm_auth::{SspiClient, Step};
    let host = req.url().host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
    let spn = format!("HTTP/{host}");
    let mut ctx = match &w.user {
        Some((u, p)) => SspiClient::new_as(pkg, &spn, u, p),
        None => SspiClient::new(pkg, &spn),
    }
    .map_err(|_| Fail::Auth)?;
    let mut token = match ctx.step(None).map_err(|_| Fail::Auth)? {
        Step::Continue(t) | Step::Done(Some(t)) => t,
        Step::Done(None) => return Ok(first),
    };
    let mut r = first;
    // Negotiate/NTLM: at most 3 legs (NTLM: negotiate, authenticate; Kerberos: one)
    for _ in 0..3 {
        if !w.live() {
            return Ok(r); // taken back meanwhile: the 401 stands
        }
        drain(r).await;
        if !w.live() {
            return Err(Fail::Auth); // taken back while the 401 was read: no token goes out
        }
        let mut q = req.try_clone().ok_or_else(|| Fail::Io("request with a body".into()))?;
        let v = reqwest::header::HeaderValue::from_str(&format!("{pkg} {}", gdm_auth::b64(&token))).map_err(|_| Fail::Auth)?;
        q.headers_mut().insert(reqwest::header::AUTHORIZATION, v);
        r = c.execute(q).await.map_err(|e| map(&e))?;
        if r.status().as_u16() != 401 {
            return Ok(r);
        }
        let Some(next) = gdm_auth::parse_proxy_challenge(&challenge(&r), pkg) else { return Ok(r) };
        token = match ctx.step(Some(&next)) {
            Ok(Step::Continue(t) | Step::Done(Some(t))) => t,
            _ => return Ok(r),
        };
    }
    Ok(r)
}

/// no Windows login outside Windows: the server's 401 stands
#[cfg(not(windows))]
async fn handshake(_: &Client, _: Request, _: &WinLogin, _: &str, first: Response, _: impl Fn(&reqwest::Error) -> Fail) -> Result<Response, Fail> {
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiate_before_ntlm_and_nothing_else() {
        assert_eq!(offered("Negotiate, NTLM"), Some("Negotiate"));
        assert_eq!(offered("NTLM"), Some("NTLM"));
        assert_eq!(offered("Basic realm=\"x\", ntlm"), Some("NTLM"));
        assert_eq!(offered("Basic realm=\"NTLM, Negotiate\""), None, "inside a realm is no scheme");
        assert_eq!(offered("Digest realm=\"r\""), None);
    }
}
