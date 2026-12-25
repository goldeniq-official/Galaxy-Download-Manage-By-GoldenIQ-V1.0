// SPDX-License-Identifier: RPL-1.5
//! Applies the proxy setting: no proxy => direct as before; system or manual => every engine request goes
//! through gdm-core's policy relay with a router built from the setting (relay.rs, sysproxy.rs).
use crate::app::ProxySettings;
use gdm_core::relay::{self, ProxyAuth, Relay, Route, Router};
use std::sync::{Arc, Mutex};

static LAST: Mutex<Option<ProxySettings>> = Mutex::new(None);

pub fn router(p: &ProxySettings) -> Option<Router> {
    // the login of a SOCKS5 proxy (user and password; SOCKS has no Windows sign-in), only for the proxy it was set for
    let socks_at = relay::hostport(p.socks.trim(), 1080);
    let socks_login = if p.auth == "basic" && !p.socks.trim().is_empty() && p.auth_host.eq_ignore_ascii_case(&socks_at) {
        crate::creds::load("proxy")
    } else {
        None
    };
    let auth = match p.auth.as_str() {
        "basic" => crate::creds::load("proxy").map(|(u, pw)| ProxyAuth::Basic(relay::basic(&u, &pw))).unwrap_or(ProxyAuth::None),
        "windows" => ProxyAuth::Sspi("Negotiate".into()),
        _ => ProxyAuth::None,
    };
    let host = relay::hostport(&p.auth_host, 80).to_ascii_lowercase();
    let only_there = move |routes: Vec<Route>| -> Vec<Route> {
        routes
            .into_iter()
            .map(|r| match r {
                Route::Http(h, a) if h.to_ascii_lowercase() == host && !p_empty(&host) => Route::Http(h, a),
                Route::Http(h, _) => Route::Http(h, ProxyAuth::None),
                r => r,
            })
            .collect()
    };
    match p.mode.as_str() {
        "system" => {
            let inner = gdm_core::sysproxy::system_router(auth);
            Some(Arc::new(move |u: &url::Url| only_there(inner(u))))
        }
        "manual" => {
            let (http, socks, bypass) = (p.http.trim().to_string(), p.socks.trim().to_string(), p.bypass.clone());
            if http.is_empty() && socks.is_empty() {
                return None;
            }
            Some(Arc::new(move |u: &url::Url| {
                if relay::bypassed(&bypass, u.host_str().unwrap_or("")) {
                    return vec![Route::Direct];
                }
                if !socks.is_empty() {
                    return vec![Route::Socks5(socks_at.clone(), socks_login.clone())];
                }
                only_there(vec![Route::Http(relay::hostport(&http, 80), auth.clone())])
            }))
        }
        _ => None,
    }
}

fn p_empty(h: &str) -> bool {
    h.is_empty() || h == ":80"
}

/// the stored proxy password changed: it is not part of the setting, so `apply` saw nothing new and kept the old
/// Basic header until GDM restarted (every download failing with 407)
pub fn refresh(p: &ProxySettings) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    apply(p);
}

/// (re)start the relay when the setting changed; the relay itself is created on the async runtime
pub fn apply(p: &ProxySettings) {
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(p) {
            return;
        }
        *last = Some(p.clone());
    }
    match router(p) {
        None => {
            relay::set_required(false);
            relay::set_global(None);
        }
        Some(r) => {
            // from now on nothing goes direct: until the relay runs, downloads fail with "proxy-unavailable"
            relay::set_required(true);
            if let Some(cur) = relay::global() {
                cur.set_router(r);
                return;
            }
            tauri::async_runtime::spawn(async move {
                match Relay::start(r).await {
                    Ok(rl) => relay::set_global(Some(rl)),
                    // the next apply (a settings save, the next start) tries again
                    Err(_) => *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None,
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// security review G7: Windows sign-in (SSPI) or a saved proxy password goes only to the proxy it was set for
    #[test]
    fn proxy_credentials_only_to_their_host() {
        let u = url::Url::parse("https://files.example.com/a.zip").unwrap();
        let mut p = ProxySettings {
            mode: "manual".into(),
            http: "corp:8080".into(),
            auth: "windows".into(),
            auth_host: "corp:8080".into(),
            ..Default::default()
        };
        assert_eq!(router(&p).unwrap()(&u), vec![Route::Http("corp:8080".into(), ProxyAuth::Sspi("Negotiate".into()))]);
        p.http = "other:3128".into();
        assert_eq!(router(&p).unwrap()(&u), vec![Route::Http("other:3128".into(), ProxyAuth::None)], "another proxy gets no credentials");
        p.auth_host = String::new();
        assert_eq!(router(&p).unwrap()(&u), vec![Route::Http("other:3128".into(), ProxyAuth::None)]);
        // SOCKS5: the login saved for another proxy is never sent to this one
        let s = ProxySettings { mode: "manual".into(), socks: "s".into(), auth: "basic".into(), auth_host: "corp:1080".into(), ..Default::default() };
        assert_eq!(router(&s).unwrap()(&u), vec![Route::Socks5("s:1080".into(), None)]);
        p.bypass = vec!["*.example.com".into()];
        assert_eq!(router(&p).unwrap()(&u), vec![Route::Direct]);
        assert!(router(&ProxySettings::default()).is_none(), "no proxy by default");
    }
}
