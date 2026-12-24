// SPDX-License-Identifier: RPL-1.5
//! Network policy (F05): TLS through rustls + the Windows platform verifier only (W-03), SSRF checks on every
//! connection and redirect hop with no second DNS lookup (W-02), no https -> http, <= 10 redirects, and
//! credentials only for their own origin (W-01).
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// raised by the resolver / redirect policy; found again by walking the reqwest error's source chain
#[derive(Debug)]
pub struct Forbidden(pub String);
impl std::fmt::Display for Forbidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "forbidden by GDM network policy: {}", self.0)
    }
}
impl std::error::Error for Forbidden {}

/// scheme + host + port
pub type Origin = (String, String, u16);
pub fn origin(u: &Url) -> Origin {
    (u.scheme().to_string(), u.host_str().unwrap_or("").to_ascii_lowercase(), u.port_or_known_default().unwrap_or(0))
}

/// Private / special addresses need the user's intent: the host the user typed (or confirmed) is listed in
/// `allow_private`; a redirect or a DNS answer that points anywhere else private is refused.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    pub allow_private: Vec<String>,
}

/// A host that names the local network by its form: a non-public IP literal, a single-label name, or a LAN
/// suffix. A download the user clicked in the browser on such a host may be private without the "Allow" step
/// (IDM never asks; NAS, router, intranet and dev-server downloads are common). A public-looking name that
/// resolves private still needs "Allow": the attacker's own domain could be re-pointed at the LAN between the
/// browser and GDM (DNS rebinding; council 2026-11-15). A public IP is not LAN (it may host an attacker's page).
pub fn lan_host(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(v)) => lan_ip(IpAddr::V4(v)),
        Some(url::Host::Ipv6(v)) => lan_ip(IpAddr::V6(v)),
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            !d.is_empty() && (!d.contains('.') || [".local", ".lan", ".home.arpa", ".internal", ".localhost"].iter().any(|s| d.ends_with(s)))
        }
        None => false,
    }
}

/// private / loopback / ULA, but never link-local in any form: 169.254.169.254 is the cloud metadata service
fn lan_ip(ip: IpAddr) -> bool {
    !public(ip) && !link_local(ip)
}

/// link-local in any form, also hidden in an IPv6 address that carries an IPv4 one
fn link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_link_local(),
        IpAddr::V6(v) => (v.segments()[0] & 0xffc0) == 0xfe80 || embedded_v4(v).is_some_and(|m| m.is_link_local()),
    }
}

/// the IPv4 address an IPv6 form carries: mapped ::ffff:a.b.c.d, compatible ::a.b.c.d, NAT64 64:ff9b::/96,
/// 6to4 2002:AABB:CCDD::/48
fn embedded_v4(v: std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = v.segments();
    let v4 = |hi: u16, lo: u16| std::net::Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    if let Some(m) = v.to_ipv4_mapped() {
        return Some(m);
    }
    match s {
        [0, 0, 0, 0, 0, 0, hi, lo] if hi != 0 => Some(v4(hi, lo)),
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => Some(v4(hi, lo)),
        [0x2002, hi, lo, ..] => Some(v4(hi, lo)),
        _ => None,
    }
}

#[cfg(test)]
mod lan_tests {
    #[test]
    fn only_names_that_say_lan_count() {
        let l = |s: &str| super::lan_host(&url::Url::parse(s).unwrap());
        for n in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[fe80::1]/x",
            "http://[::ffff:169.254.1.1]/x",
            "http://[64:ff9b::a9fe:a9fe]/x",
            "http://[::a9fe:a9fe]/x",
            "http://[2002:a9fe:a9fe::1]/x",
            "http://203.0.113.5/x",
            "http://8.8.8.8/x",
            "http://[2001:db8::1]/x",
        ] {
            assert!(!l(n), "{n}");
        }
        for y in [
            "http://192.168.1.10/a.zip",
            "http://127.0.0.1:8765/x",
            "http://[fd00::5]/x",
            "http://nas/f.iso",
            "http://localhost:3000/a",
            "http://router.lan/fw.bin",
            "http://pi.local/x",
            "http://box.home.arpa/x",
            "http://files.corp.internal/x",
            "http://NAS.LOCAL./x",
        ] {
            assert!(l(y), "{y}");
        }
        // an allowed name never resolves into link-local; a typed link-local IP stays allowed
        let p = super::Policy { allow_private: vec!["nas.local".into(), "169.254.1.5".into()] };
        let sa = |s: &str| vec![std::net::SocketAddr::new(s.parse().unwrap(), 80)];
        assert!(p.check("nas.local", &sa("192.168.1.9")).is_ok());
        assert!(p.check("nas.local", &sa("169.254.169.254")).is_err());
        assert!(p.check("169.254.1.5", &sa("169.254.1.5")).is_ok());
        for n in [
            "https://example.com/a.zip",
            "http://evil.example/x",
            "http://local.example.com/x",
            "http://lan.attacker.io/x",
            "http://xn--lan-9za.com/",
        ] {
            assert!(!l(n), "{n}");
        }
    }
}

pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified() || v.is_multicast() || v.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xC0) == 64)   // CGNAT 100.64/10
                || o[0] >= 240                            // reserved
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)) // IETF protocol assignments
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return public(IpAddr::V4(m));
            }
            let s = v.segments();
            if s[0] == 0x64 && s[1] == 0xff9b {
                return public(IpAddr::V4(std::net::Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8)));
            }
            !(v.is_loopback() || v.is_unspecified() || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00   // ULA
                || (s[0] & 0xffc0) == 0xfe80   // link-local
                || (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0))
            // v4-compatible
        }
    }
}

impl Policy {
    fn allowed_host(&self, host: &str) -> bool {
        let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        self.allow_private.iter().any(|a| a.eq_ignore_ascii_case(&h))
    }
    /// every answer must pass: a mixed public/private answer is refused as a whole
    pub fn check(&self, host: &str, addrs: &[SocketAddr]) -> Result<(), Forbidden> {
        if addrs.is_empty() {
            return Err(Forbidden(format!("{host}: no address")));
        }
        if self.allowed_host(host) {
            // an allowed NAME never reaches link-local (169.254.169.254 = cloud metadata): a LAN name can be
            // answered by anyone on the LAN (mDNS); only an IP the user typed itself may be link-local
            let literal = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok();
            return match addrs.iter().find(|a| !literal && link_local(a.ip())) {
                Some(a) => Err(Forbidden(format!("{host} -> {} (link-local address)", a.ip()))),
                None => Ok(()),
            };
        }
        match addrs.iter().find(|a| !public(a.ip())) {
            Some(a) => Err(Forbidden(format!("{host} -> {} (private or special address)", a.ip()))),
            None => Ok(()),
        }
    }
    /// scheme + IP-literal host check (literals never reach the resolver)
    pub fn check_url(&self, u: &Url) -> Result<(), Forbidden> {
        if !matches!(u.scheme(), "http" | "https") {
            return Err(Forbidden(format!("scheme {}", u.scheme())));
        }
        if !u.username().is_empty() || u.password().is_some() {
            return Err(Forbidden("credentials in URL".into()));
        }
        let port = u.port_or_known_default().unwrap_or(0);
        match u.host() {
            Some(url::Host::Ipv4(ip)) => self.check(&ip.to_string(), &[SocketAddr::new(ip.into(), port)]),
            Some(url::Host::Ipv6(ip)) => self.check(&ip.to_string(), &[SocketAddr::new(ip.into(), port)]),
            Some(url::Host::Domain(_)) => Ok(()),
            None => Err(Forbidden("no host".into())),
        }
    }
}

struct Resolver(Arc<Policy>);
impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let p = self.0.clone();
        let host = name.as_str().to_string();
        Box::pin(async move {
            // one lookup; reqwest connects only to these checked addresses (DNS rebinding cannot swap them)
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            p.check(&host, &addrs)?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// rustls ClientConfig: ring provider owned by this config (no process-global provider), TLS 1.2/1.3 only,
/// certificates checked by the Windows platform verifier (corporate CAs in the Windows store work).
pub fn tls_config(alpn: &[&[u8]]) -> Result<rustls::ClientConfig, rustls::Error> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut c = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_platform_verifier()?
        .with_no_client_auth();
    c.alpn_protocols = alpn.iter().map(|a| a.to_vec()).collect();
    Ok(c)
}

/// `h1_only`: the segmenter uses one TCP per segment like IDM (G3: over h2 all segments became streams on one
/// TCP, 9.9 MB/s). Otherwise h2 is offered by ALPN.
pub fn client(policy: Arc<Policy>, h1_only: bool, read_timeout: Duration) -> Result<reqwest::Client, String> {
    build(policy, h1_only, read_timeout, None, Follow::All, None)
}

/// a browser login's cookies (site grabber), as reqwest asks for them: on every request and on every redirect hop,
/// each address getting those of its own path (RFC 6265 §5.4), its origin only. A Cookie header set on the request
/// itself would be carried unchanged through a redirect, so these never go in one. Nothing a server sets is kept.
pub type Jar = Arc<Cookies>;
pub struct Cookies(Origin, Arc<[Cookie]>);
impl reqwest::cookie::CookieStore for Cookies {
    fn set_cookies(&self, _: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>, _: &Url) {}
    fn cookies(&self, u: &Url) -> Option<reqwest::header::HeaderValue> {
        (origin(u) == self.0).then(|| cookie_header(&self.1, u.path())).flatten().and_then(|h| h.parse().ok())
    }
}

pub const DEFAULT_UA: &str = concat!("GalaxyDownloadManager/", env!("CARGO_PKG_VERSION"));

/// a job's client: `client` with a User-Agent (None = GDM's own, never empty), sent with `send`, which carries on
/// when a redirect leaves the site
pub fn client_ua(policy: Arc<Policy>, h1_only: bool, read_timeout: Duration, ua: Option<&str>, jar: Option<Jar>) -> Result<reqwest::Client, String> {
    build(policy, h1_only, read_timeout, ua, Follow::Site, jar)
}

/// one connection at most (HTTP/1.1, one idle connection kept): NTLM / Negotiate bind the login to the connection,
/// so every leg of a handshake must reuse it (crate::winauth); a fresh client per request
pub fn client_single(policy: Arc<Policy>, read_timeout: Duration, ua: Option<&str>, jar: Option<Jar>) -> Result<reqwest::Client, String> {
    build_with(policy, true, read_timeout, ua, Follow::Site, 1, true, jar)
}

/// a form sent once (a POST download, IDM parity): HTTP/1.1, no connection kept or reused, redirects returned to
/// the caller, and no retry by reqwest at all (its default sends a request again on some protocol refusals; a
/// form must go out once). A fresh client per form.
pub fn client_once(policy: Arc<Policy>, read_timeout: Duration, ua: Option<&str>) -> Result<reqwest::Client, String> {
    build_with(policy, true, read_timeout, ua, Follow::No, 0, false, None)
}

/// the same client, but redirects are returned to the caller (site grabber F09: every hop is checked against
/// the project's scope, avoid list and robots.txt before it is requested; the caller applies `redirect_ok`)
pub fn client_manual(policy: Arc<Policy>, read_timeout: Duration, ua: Option<&str>, jar: Option<Jar>) -> Result<reqwest::Client, String> {
    build(policy, false, read_timeout, ua, Follow::No, jar)
}

/// which redirects reqwest follows by itself (each one checked by `redirect_ok`). Site: those inside one site; the
/// answer that leaves it is returned, as reqwest would tell the next site the same Referer
#[derive(Clone, Copy, PartialEq)]
enum Follow {
    No,
    Site,
    All,
}

/// send a job's request (`client_ua`, `client_single`; its headers from `creds.headers_for`) and follow it
pub async fn send(rq: reqwest::RequestBuilder, creds: &Creds) -> reqwest::Result<reqwest::Response> {
    let (c, req) = rq.build_split();
    let req = req?;
    let kept = req.try_clone();
    let r = c.execute(req).await?;
    match kept {
        Some(k) => follow(&c, k, r, creds).await,
        None => Ok(r),
    }
}

/// from an answer that leaves the site on: each next site gets the request with the page and the credentials that
/// are for it, as a browser does (at most 10 sites)
pub async fn follow(c: &reqwest::Client, mut req: reqwest::Request, mut r: reqwest::Response, creds: &Creds) -> reqwest::Result<reqwest::Response> {
    use reqwest::header::{HeaderName, HeaderValue, AUTHORIZATION, COOKIE, LOCATION, REFERER};
    for _ in 0..10 {
        let to = r.headers().get(LOCATION).filter(|_| matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308));
        let next = to.and_then(|l| r.url().join(std::str::from_utf8(l.as_bytes()).ok()?).ok());
        // a Digest login is signed for one address: redirected inside the site, it is signed anew for the last one
        let moved = r.status().as_u16() == 401 && creds.digest.is_some() && r.url() != req.url();
        let Some(next) = next.or_else(|| moved.then(|| r.url().clone())) else { break };
        *req.url_mut() = next.clone();
        let h = req.headers_mut();
        for k in [AUTHORIZATION, COOKIE, REFERER] {
            h.remove(k);
        }
        for (k, v) in creds.headers_for(&next) {
            if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                h.append(k, v);
            }
        }
        let Some(rq) = req.try_clone() else { break };
        r = c.execute(rq).await?;
    }
    Ok(r)
}

/// an answer's body, at most one chunk past `max`: longer than `max` = more than was asked for
pub async fn read_max(mut r: reqwest::Response, max: usize) -> reqwest::Result<Vec<u8>> {
    let mut b = Vec::new();
    while b.len() <= max {
        let Some(c) = r.chunk().await? else { break };
        b.extend_from_slice(&c);
    }
    Ok(b)
}

fn build(
    policy: Arc<Policy>,
    h1_only: bool,
    read_timeout: Duration,
    ua: Option<&str>,
    follow: Follow,
    jar: Option<Jar>,
) -> Result<reqwest::Client, String> {
    build_with(policy, h1_only, read_timeout, ua, follow, crate::seg::MAX_CONNS, true, jar)
}

#[allow(clippy::too_many_arguments)] // one private builder behind the named ones above
fn build_with(
    policy: Arc<Policy>,
    h1_only: bool,
    read_timeout: Duration,
    ua: Option<&str>,
    follow: Follow,
    idle: usize,
    retry: bool,
    jar: Option<Jar>,
) -> Result<reqwest::Client, String> {
    let tls = tls_config(if h1_only { &[b"http/1.1"] } else { &[b"h2", b"http/1.1"] }).map_err(|e| e.to_string())?;
    let p2 = policy.clone();
    let relay = crate::relay::global();
    if relay.is_none() && crate::relay::required() {
        return Err(crate::relay::UNAVAILABLE.into());
    }
    let ua = ua.filter(|u| !u.trim().is_empty() && u.len() <= 512 && !u.chars().any(|c| c.is_control())).unwrap_or(DEFAULT_UA);
    // referer(false): reqwest would tell each redirect's server the address before it, a signed link's secret too
    let mut b = reqwest::Client::builder().tls_backend_preconfigured(tls).no_proxy().user_agent(ua).referer(false);
    if let Some(r) = &relay {
        // a user proxy (W-05): every request goes through GDM's own relay, which resolves and checks the
        // destination itself (W-02) and hands the upstream proxy only the checked IP (council G7)
        let (u, pw) = r.register(&policy);
        b = b.proxy(reqwest::Proxy::all(r.url()).map_err(|e| e.to_string())?.basic_auth(&u, &pw));
    }
    let mut b = b
        .dns_resolver(Arc::new(Resolver(policy)))
        .read_timeout(read_timeout)
        .connect_timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(idle)
        .redirect(if follow == Follow::No {
            reqwest::redirect::Policy::none()
        } else {
            reqwest::redirect::Policy::custom(move |att| match redirect_ok(att.previous(), att.url(), &p2) {
                Ok(()) if follow == Follow::Site && att.previous().last().is_some_and(|p| origin(p) != origin(att.url())) => att.stop(),
                Ok(()) => att.follow(),
                Err(e) => att.error(e),
            })
        });
    if h1_only {
        b = b.http1_only();
    }
    if !retry {
        b = b.retry(reqwest::retry::never());
    }
    if let Some(j) = jar {
        b = b.cookie_provider(j);
    }
    b.build().map_err(|e| e.to_string())
}

/// one redirect hop: <= 10 hops, never https -> http, scheme + IP-literal policy on the new URL
pub fn redirect_ok(previous: &[Url], next: &Url, p: &Policy) -> Result<(), Forbidden> {
    if previous.len() >= 10 {
        return Err(Forbidden("more than 10 redirects".into()));
    }
    if previous.iter().any(|u| u.scheme() == "https") && next.scheme() != "https" {
        return Err(Forbidden("https -> http redirect".into()));
    }
    p.check_url(next)
}

/// credentials (Cookie / Authorization) captured for one origin; attached only to requests to that origin.
/// reqwest additionally strips them on a cross-host redirect, and we never follow https -> http.
#[derive(Clone, Debug, Default)]
pub struct Creds {
    pub origin: Option<Origin>,
    pub headers: Vec<(String, String)>,
    /// the browser's User-Agent for a download caught from it (IDM parity: a Cloudflare `cf_clearance` cookie
    /// is only valid with the UA it was issued to); used for every request of the job, memory only
    pub ua: Option<String>,
    /// a site login answered with Digest (RFC 7616): a fresh Authorization per request (nonce count + 1)
    pub digest: Option<Arc<Digest>>,
    /// Windows login (NTLM / Negotiate) to the job's own server: every request on its own connection (crate::winauth)
    pub windows: Option<Arc<WinLogin>>,
    /// a browser login's cookies (site grabber): each request of the origin gets those of its own path, redirects
    /// and resumes included (RFC 6265 §5.4); one list shared by every file of an exploration
    pub cookies: Arc<[Cookie]>,
    /// the page the download was found on: told to every server as a browser does (`referer`)
    pub referrer: Option<String>,
}

/// the Referer a browser sends (its default policy, strict-origin-when-cross-origin) for a file of `u` found on
/// `page`: the whole address to the page's own site, only its origin to another, nothing from https to http
pub fn referer(page: &str, u: &Url) -> Option<String> {
    let mut p = Url::parse(page).ok().filter(|p| matches!(p.scheme(), "http" | "https") && p.has_host())?;
    if p.scheme() == "https" && u.scheme() != "https" {
        return None;
    }
    if origin(&p) != origin(u) {
        return Some(format!("{}/", p.origin().ascii_serialization()));
    }
    let _ = (p.set_username(""), p.set_password(None));
    p.set_fragment(None);
    Some(p.into())
}

/// a cookie of a browser login, for the start page's origin (its domain, Secure and expiry were checked when it
/// was taken from the browser)
#[derive(Clone, Debug, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub path: String,
}

/// the Cookie header a browser sends to `path` (RFC 6265 §5.4: the cookie's path matches, longer paths first)
pub fn cookie_header(cookies: &[Cookie], path: &str) -> Option<String> {
    let fits = |cp: &str| {
        let cp = if cp.is_empty() { "/" } else { cp };
        path == cp || (path.starts_with(cp) && (cp.ends_with('/') || path[cp.len()..].starts_with('/')))
    };
    let mut v: Vec<&Cookie> = cookies.iter().filter(|c| fits(&c.path)).collect();
    v.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
    (!v.is_empty()).then(|| v.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
}

/// the Windows login a job uses for its own origin: the logged-on user (None, the user allowed this server), or a
/// site login's name and password (memory only, never logged)
pub struct WinLogin {
    pub user: Option<(String, String)>,
    /// set when the grant is taken back or replaced: a run that started with it (its own copy of the job's
    /// credentials) sends no further Windows login from then on
    pub revoked: std::sync::atomic::AtomicBool,
}

impl WinLogin {
    pub fn new(user: Option<(String, String)>) -> Self {
        WinLogin { user, revoked: Default::default() }
    }
    pub fn live(&self) -> bool {
        !self.revoked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// take a job's Windows login away, also from runs already holding it
pub fn revoke_windows(w: &mut Option<Arc<WinLogin>>) {
    if let Some(w) = w.take() {
        w.revoked.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl std::fmt::Debug for WinLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WinLogin({})", self.user.as_ref().map_or("this Windows user", |(u, _)| u.as_str()))
    }
}

#[derive(Debug)]
pub struct Digest {
    pub challenge: gdm_auth::Challenge,
    pub user: String,
    pub pass: String,
    pub nc: std::sync::atomic::AtomicU32,
    pub cnonce: String,
}

impl Creds {
    /// split a "User-Agent" pair out of credential headers (the browser handoff carries it with the cookie)
    pub fn new(origin: Origin, headers: Vec<(String, String)>) -> Creds {
        let (ua, headers): (Vec<_>, Vec<_>) = headers.into_iter().partition(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
        Creds {
            origin: Some(origin),
            headers,
            ua: ua.into_iter().next().map(|(_, v)| v),
            digest: None,
            windows: None,
            cookies: Default::default(),
            referrer: None,
        }
    }

    /// every header for a GET of `u`: the page it was found on, and to the credentials' own origin those too
    pub fn headers_for(&self, u: &Url) -> Vec<(String, String)> {
        let mut v = self.for_url(u).to_vec();
        v.extend(self.referrer.as_deref().and_then(|p| referer(p, u)).map(|r| ("Referer".to_string(), r)));
        if self.windows.is_some() && self.origin.as_ref() == Some(&origin(u)) {
            // the Windows handshake writes its own Authorization: a site login's Basic header never goes along
            v.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
            return v;
        }
        if let (Some(d), true) = (&self.digest, self.origin.as_ref() == Some(&origin(u))) {
            let n = d.nc.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let uri = match u.query() {
                Some(q) => format!("{}?{q}", u.path()),
                None => u.path().to_string(),
            };
            v.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
            v.push(("Authorization".into(), gdm_auth::authorization(&d.challenge, &d.user, &d.pass, "GET", &uri, n, &d.cnonce)));
        }
        v
    }

    /// the browser login's cookies for the clients of this job (None: it has none)
    pub fn jar(&self) -> Option<Jar> {
        match (&self.origin, self.cookies.is_empty()) {
            (Some(o), false) => Some(Arc::new(Cookies(o.clone(), self.cookies.clone()))),
            _ => None,
        }
    }

    pub fn for_url(&self, u: &Url) -> &[(String, String)] {
        match &self.origin {
            Some(o) if *o == origin(u) => &self.headers,
            _ => &[],
        }
    }
}

/// every error in the chain, including errors wrapped inside io::Error (whose source() skips them)
fn chain<'a>(e: &'a (dyn std::error::Error + 'static)) -> Vec<&'a (dyn std::error::Error + 'static)> {
    let mut v = vec![];
    let mut s: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(x) = s {
        v.push(x);
        s = match x.downcast_ref::<std::io::Error>().and_then(|io| io.get_ref()) {
            Some(inner) => Some(inner as &(dyn std::error::Error + 'static)),
            None => x.source(),
        };
        if v.len() > 32 {
            break;
        }
    }
    v
}

/// a policy refusal anywhere in the chain
pub fn forbidden(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    chain(e).into_iter().find_map(|x| x.downcast_ref::<Forbidden>().map(|f| f.0.clone()))
}

/// TLS certificate errors (W-03) are reported as such, never retried into success
pub fn tls_error(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    chain(e).into_iter().find_map(|x| x.downcast_ref::<rustls::Error>().map(|r| r.to_string()))
}

#[cfg(test)]
mod cookie_tests {
    use super::{cookie_header, Cookie};

    /// a browser login's cookies go to each request as the browser sends them (RFC 6265 §5.4)
    #[test]
    fn each_request_gets_the_cookies_of_its_own_path() {
        let c = |n: &str, v: &str, p: &str| Cookie { name: n.into(), value: v.into(), path: p.into() };
        let jar = [c("sid", "public", "/"), c("sid", "private", "/account"), c("t", "1", "/docs/")];
        assert_eq!(cookie_header(&jar, "/account/file.zip").as_deref(), Some("sid=private; sid=public"), "longer path first");
        assert_eq!(cookie_header(&jar, "/account").as_deref(), Some("sid=private; sid=public"));
        assert_eq!(cookie_header(&jar, "/accounting").as_deref(), Some("sid=public"), "a path is a whole folder");
        assert_eq!(cookie_header(&jar, "/docs/a.pdf").as_deref(), Some("t=1; sid=public"));
        assert_eq!(cookie_header(&jar, "/docs").as_deref(), Some("sid=public"), "/docs/ does not match /docs");
        assert_eq!(cookie_header(&[c("a", "1", "")], "/x").as_deref(), Some("a=1"), "no path: /");
        assert_eq!(cookie_header(&[c("a", "1", "/m/")], "/x"), None);
    }

    /// a download gets them by the address of each request: a redirect to another folder of the site, or to
    /// another site, does not carry a folder's cookie along
    #[test]
    fn a_downloads_requests_get_the_cookies_of_their_own_path() {
        let c = |n: &str, p: &str| Cookie { name: n.into(), value: "1".into(), path: p.into() };
        let u = |s: &str| url::Url::parse(s).unwrap();
        let mut cr = super::Creds::new(super::origin(&u("https://e.com/m/a.zip")), vec![]);
        cr.cookies = vec![c("site", "/"), c("m", "/m/")].into();
        use reqwest::cookie::CookieStore;
        let jar = cr.jar().unwrap();
        let cookie = |s: &str| jar.cookies(&u(s)).map(|v| v.to_str().unwrap().to_string());
        assert!(cr.headers_for(&u("https://e.com/m/a.zip")).is_empty(), "never a fixed Cookie header");
        assert_eq!(cookie("https://e.com/m/a.zip").as_deref(), Some("m=1; site=1"));
        assert_eq!(cookie("https://e.com/public/a.zip").as_deref(), Some("site=1"), "redirected to another folder");
        assert_eq!(cookie("https://cdn.e.com/m/a.zip"), None, "redirected to another host");
        assert_eq!(cookie("http://e.com/m/a.zip"), None, "never over http");
    }
}
