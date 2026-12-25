// SPDX-License-Identifier: RPL-1.5
//! FTP / FTPS downloads (IDM parity, gap 1): one file, passive mode, binary, resumable with REST.
//! - `ftp://` is plain FTP (anonymous, or a saved login only over TLS: `AUTH TLS` is required before a password);
//!   `ftps://` is implicit TLS (port 990), control and data channels both encrypted (PROT P).
//! - W-02: the control host passes the same policy as HTTP (one lookup, every address checked, the connection goes
//!   to a checked address only). The data connection goes to that same server address whatever PASV/EPSV name:
//!   a server never steers GDM to another host (FTP bounce, a LAN port scan).
//! - W-05: with a proxy set, both connections go through it like every download (the relay's routes, to the
//!   checked IP); never direct instead.
//! - The path comes from the URL, percent-decoded; CR, LF and NUL are refused (no command injection).
use crate::net::Policy;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use url::Url;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// the file to fetch, as the server should read it: relative to the login folder (RFC 1738), decoded. Only a
/// final `;type=a|i` is the transfer type (always binary here); `;type=d` (a listing) is no file.
pub fn path_of(u: &Url) -> Result<String, String> {
    if !matches!(u.scheme(), "ftp" | "ftps") {
        return Err(format!("scheme {}", u.scheme()));
    }
    let raw = match u.path().rsplit_once(";type=") {
        Some((p, t)) if t.eq_ignore_ascii_case("a") || t.eq_ignore_ascii_case("i") => p,
        Some((_, t)) if t.eq_ignore_ascii_case("d") => return Err("ftp-path".into()),
        _ => u.path(),
    };
    let decoded = percent_decode(raw.trim_start_matches('/'));
    let s = String::from_utf8(decoded).map_err(|_| "ftp-path".to_string())?;
    if s.is_empty() || s.ends_with('/') || s.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("ftp-path".into());
    }
    Ok(s)
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// the server's default port: 990 for implicit FTPS, 21 for FTP
pub fn port_of(u: &Url) -> u16 {
    u.port().unwrap_or(if u.scheme() == "ftps" { 990 } else { 21 })
}

/// what the server says about the file before it is fetched: its size and modification time (MDTM), the pair a
/// resume is checked against
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Remote {
    pub size: Option<u64>,
    pub mdtm: Option<String>,
}

/// RFC 3659 time-val: YYYYMMDDHHMMSS[.sss]; anything else is no time (it cannot prove two files are the same)
fn mdtm_of(t: &str) -> Option<String> {
    let v = t.lines().next()?.get(4..)?.trim();
    let (whole, frac) = v.split_once('.').map_or((v, None), |(a, b)| (a, Some(b)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (whole.len() == 14 && digits(whole) && frac.is_none_or(|f| f.len() <= 9 && digits(f))).then(|| v.to_string())
}

pub struct Session {
    ctrl: BufReader<Box<dyn Io>>,
    peer: IpAddr,
    host: String,
    /// the relay of the user's proxy (None = direct) and the address its routes are chosen for
    via: Option<(Arc<crate::relay::Relay>, Url)>,
    /// Some = the data channel is TLS too (PROT P)
    tls: Option<Arc<rustls::ClientConfig>>,
    timeout: Duration,
}

const MAX_LINE: usize = 8 * 1024;
const MAX_LINES: usize = 200;

async fn tls_wrap(cfg: &Arc<rustls::ClientConfig>, host: &str, s: Box<dyn Io>, timeout: Duration) -> Result<Box<dyn Io>, String> {
    let name = rustls::pki_types::ServerName::try_from(host.trim_start_matches('[').trim_end_matches(']').to_string())
        .map_err(|_| "ftp-tls: bad name".to_string())?;
    let t = tokio::time::timeout(timeout, tokio_rustls::TlsConnector::from(cfg.clone()).connect(name, s))
        .await
        .map_err(|_| "Timeout: ftp tls".to_string())?
        .map_err(|e| format!("Tls: {e}"))?;
    Ok(Box::new(t))
}

/// a connection to a checked address: through the user's proxy when one is set (never direct instead), else direct
async fn connect(via: &Option<(Arc<crate::relay::Relay>, Url)>, a: SocketAddr, timeout: Duration) -> Result<TcpStream, String> {
    match via {
        Some((relay, dest)) => relay.connect(dest, a).await,
        None => tokio::time::timeout(timeout, TcpStream::connect(a))
            .await
            .map_err(|_| "net: connect timeout".to_string())?
            .map_err(|e| format!("net: {e}")),
    }
}

/// one lookup, every answer checked (W-02), then a connection to a checked address only
async fn dial(
    policy: &Policy,
    host: &str,
    port: u16,
    via: &Option<(Arc<crate::relay::Relay>, Url)>,
    timeout: Duration,
) -> Result<(TcpStream, IpAddr), String> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::time::timeout(timeout, tokio::net::lookup_host((bare, port)))
            .await
            .map_err(|_| "net: dns timeout".to_string())?
            .map_err(|e| format!("net: {e}"))?
            .collect(),
    };
    policy.check(bare, &addrs).map_err(|e| format!("Forbidden: {e:?}"))?;
    let mut last = "net: no address".to_string();
    // the time is shared by the addresses (as reqwest's HTTP connector does): a host whose 4 addresses do not
    // answer fails in `timeout`, not in 4 times it; each still gets at least 3 s
    let addrs: Vec<SocketAddr> = addrs.into_iter().take(8).collect();
    let each = (timeout / addrs.len().max(1) as u32).max(Duration::from_secs(3)).min(timeout);
    for a in addrs {
        match connect(via, a, each).await {
            Ok(s) => return Ok((s, a.ip())),
            Err(e) if e.starts_with("Proxy:") => return Err(e), // the proxy itself failed: no other address helps
            Err(e) => last = e,
        }
    }
    Err(last)
}

impl Session {
    /// connect, (TLS), log in, binary mode. `login` None = anonymous. A password over plain FTP is never sent:
    /// `ftp://` with a login asks for AUTH TLS first and stops when the server has none.
    pub async fn open(u: &Url, policy: &Policy, login: Option<(String, String)>, timeout: Duration) -> Result<Session, String> {
        let host = u.host_str().ok_or("ftp-path")?.to_string();
        let implicit = u.scheme() == "ftps";
        let port = port_of(u);
        let via = match crate::relay::global() {
            Some(r) => Some((r, Url::parse(&format!("{}://{}:{port}/", u.scheme(), u.host_str().unwrap_or(""))).map_err(|_| "ftp-path")?)),
            None if crate::relay::required() => return Err(format!("Proxy: {}", crate::relay::UNAVAILABLE)),
            None => None,
        };
        let (tcp, peer) = dial(policy, &host, port, &via, timeout).await?;
        let cfg = Arc::new(crate::net::tls_config(&[]).map_err(|e| format!("Tls: {e}"))?);
        let mut s: Box<dyn Io> = Box::new(tcp);
        if implicit {
            s = tls_wrap(&cfg, &host, s, timeout).await?;
        }
        let mut r = BufReader::new(s);
        expect(&mut r, None, &[220], timeout).await?;
        let mut tls = implicit.then(|| cfg.clone());
        if !implicit && login.is_some() {
            expect(&mut r, Some("AUTH TLS"), &[234], timeout).await.map_err(|_| "ftp-insecure-login".to_string())?;
            // nothing may follow 234 in plain text: the TLS handshake starts on the bare socket
            r = BufReader::new(tls_wrap(&cfg, &host, r.into_inner(), timeout).await?);
            tls = Some(cfg);
        }
        let mut me = Session { ctrl: r, peer, host: host.clone(), via, tls, timeout };
        if me.tls.is_some() {
            me.expect(Some("PBSZ 0"), &[200]).await?;
            me.expect(Some("PROT P"), &[200]).await?;
        }
        let (user, pass) = login.unwrap_or_else(|| ("anonymous".into(), "anonymous@".into()));
        if [&user, &pass].iter().any(|s| s.chars().any(|c| c == '\r' || c == '\n' || c == '\0')) {
            return Err("ftp-login".into());
        }
        // RFC 959: 230 = in; 331 = PASS next; 332 (an account) and anything else = no login GDM can complete
        match me.cmd(Some(&format!("USER {user}"))).await?.0 {
            230 => {}
            331 if me.cmd(Some(&format!("PASS {pass}"))).await?.0 == 230 => {}
            c => return Err(format!("ftp-login: {c}")),
        }
        me.expect(Some("TYPE I"), &[200]).await?;
        Ok(me)
    }

    async fn cmd(&mut self, line: Option<&str>) -> Result<(u16, String), String> {
        cmd(&mut self.ctrl, line, self.timeout).await
    }

    async fn expect(&mut self, line: Option<&str>, ok: &[u16]) -> Result<String, String> {
        expect(&mut self.ctrl, line, ok, self.timeout).await
    }

    /// SIZE and MDTM, either may be unknown. A 550 to SIZE does not mean the file is missing (RFC 3659 §4.1):
    /// RETR says that.
    pub async fn stat(&mut self, path: &str) -> Result<Remote, String> {
        let (c, t) = self.cmd(Some(&format!("SIZE {path}"))).await?;
        let size = (c == 213).then(|| t.lines().next().and_then(|l| l.get(4..)).and_then(|n| n.trim().parse().ok())).flatten();
        let (c, t) = self.cmd(Some(&format!("MDTM {path}"))).await?;
        let mdtm = (c == 213).then(|| mdtm_of(&t)).flatten();
        Ok(Remote { size, mdtm })
    }

    /// passive data connection to the control connection's own server (the address in a PASV answer is ignored)
    async fn data(&mut self) -> Result<Box<dyn Io>, String> {
        let port = match self.cmd(Some("EPSV")).await? {
            (229, t) => epsv_port(&t),
            _ => match self.cmd(Some("PASV")).await? {
                (227, t) => pasv_port(&t),
                (c, _) => return Err(format!("net: ftp {c} no passive mode")),
            },
        }
        .ok_or("net: ftp bad passive answer")?;
        Ok(Box::new(connect(&self.via, SocketAddr::new(self.peer, port), self.timeout).await?))
    }

    /// RETR from `offset` (REST); returns the stream and where it really starts (0 when the server has no REST).
    /// After the stream ends, hand it to `done`.
    pub async fn retr(&mut self, path: &str, offset: u64) -> Result<(Box<dyn Io>, u64), String> {
        let d = self.data().await?;
        // REST right before RETR (RFC 959): servers forget it after an EPSV/PASV and send the whole file
        let mut from = 0;
        if offset > 0 && self.cmd(Some(&format!("REST {offset}"))).await?.0 == 350 {
            from = offset;
        }
        let (c, _) = self.cmd(Some(&format!("RETR {path}"))).await?;
        match c {
            125 | 150 => {}
            550 => return Err("ftp-missing".into()),
            c => return Err(format!("net: ftp {c} on RETR")),
        }
        let d = match &self.tls {
            Some(cfg) => tls_wrap(&cfg.clone(), &self.host.clone(), d, self.timeout).await?,
            None => d,
        };
        Ok((d, from))
    }

    /// close the data stream (TLS close_notify first: servers answer 426 without it), then the transfer's final
    /// answer (226/250): a short file is never taken for a whole one
    pub async fn done(&mut self, mut data: Box<dyn Io>) -> Result<(), String> {
        let _ = tokio::time::timeout(self.timeout, data.shutdown()).await;
        drop(data);
        self.expect(None, &[226, 250]).await.map(|_| ())
    }

    /// end a transfer before its end and keep the login: the data connection is closed, and the server's one or two
    /// answers to that (426, 226, 451 ...) are read up to its answer to NOOP. Err = this login is of no more use.
    pub async fn cut(&mut self, data: Box<dyn Io>) -> Result<(), String> {
        drop(data);
        let short = self.timeout.min(Duration::from_secs(5));
        let mut line = Some("NOOP");
        for _ in 0..4 {
            match cmd(&mut self.ctrl, line.take(), short).await? {
                (200, _) => return Ok(()),
                (421, t) => return Err(format!("net: ftp {t}")),
                _ => {}
            }
        }
        Err("net: ftp no answer to NOOP".into())
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// whether the data channel is TLS (an end without close_notify is then only accepted with a known size)
    pub fn tls(&self) -> bool {
        self.tls.is_some()
    }
}

/// one command (None = only read the next reply): the final code and the reply text (multi-line replies joined).
/// One deadline for the whole reply, at most MAX_LINES lines of MAX_LINE bytes, each ended by a newline: a server
/// is not trusted to stop, and a cut line is never read as a reply.
async fn cmd(r: &mut BufReader<Box<dyn Io>>, line: Option<&str>, timeout: Duration) -> Result<(u16, String), String> {
    tokio::time::timeout(timeout, async {
        if let Some(l) = line {
            let w = r.get_mut();
            w.write_all(l.as_bytes()).await.map_err(|e| format!("net: {e}"))?;
            w.write_all(b"\r\n").await.map_err(|e| format!("net: {e}"))?;
            w.flush().await.map_err(|e| format!("net: {e}"))?;
        }
        let mut text = String::new();
        let mut first: Option<String> = None;
        for _ in 0..MAX_LINES {
            let mut buf = Vec::new();
            let n = (&mut *r).take(MAX_LINE as u64).read_until(b'\n', &mut buf).await.map_err(|e| format!("net: {e}"))?;
            if n == 0 {
                return Err("net: ftp connection closed".to_string());
            }
            if buf.last() != Some(&b'\n') {
                return Err("net: ftp bad reply".to_string()); // too long, or the connection ended mid-line
            }
            let l = String::from_utf8_lossy(&buf).trim_end().to_string();
            text.push_str(&l);
            text.push('\n');
            let code = l.get(..3).filter(|c| c.bytes().all(|b| b.is_ascii_digit()));
            match (&first, code, l.as_bytes().get(3)) {
                (None, Some(c), Some(b'-')) => first = Some(c.to_string()),
                (None, Some(c), Some(b' ') | None) => return Ok((c.parse().unwrap_or(0), text)),
                (Some(f), Some(c), Some(b' ') | None) if f == c => return Ok((c.parse().unwrap_or(0), text)),
                (None, _, _) => return Err("net: ftp bad reply".to_string()),
                _ => {}
            }
        }
        Err("net: ftp reply too long".to_string())
    })
    .await
    .map_err(|_| "Timeout: ftp".to_string())?
}

async fn expect(r: &mut BufReader<Box<dyn Io>>, line: Option<&str>, ok: &[u16], timeout: Duration) -> Result<String, String> {
    let (c, t) = cmd(r, line, timeout).await?;
    if ok.contains(&c) {
        Ok(t)
    } else {
        Err(format!("net: ftp {c} {}", t.lines().next().unwrap_or("").chars().take(120).collect::<String>()))
    }
}

/// "229 Entering Extended Passive Mode (|||6446|)"
fn epsv_port(t: &str) -> Option<u16> {
    let inner = t.split('(').nth(1)?.split(')').next()?;
    let d = inner.chars().next()?;
    inner.split(d).nth(3)?.parse().ok().filter(|p| *p > 0)
}

/// "227 Entering Passive Mode (h1,h2,h3,h4,p1,p2)" (parentheses optional): only the port is used
fn pasv_port(t: &str) -> Option<u16> {
    let first = t.lines().next()?.get(4..)?;
    first.split(|c: char| !c.is_ascii_digit() && c != ',').find_map(|tok| {
        let n: Vec<u16> = tok.split(',').map(|s| s.parse().ok()).collect::<Option<_>>()?;
        match n.as_slice() {
            [_, _, _, _, p1, p2] if *p1 < 256 && *p2 < 256 => Some(p1 * 256 + p2).filter(|p| *p > 0),
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    #[test]
    fn paths_are_decoded_and_injection_refused() {
        let p = |s: &str| path_of(&Url::parse(s).unwrap());
        assert_eq!(p("ftp://h/pub/a%20b.iso").unwrap(), "pub/a b.iso");
        assert_eq!(p("ftp://h//etc/x").unwrap(), "etc/x");
        assert_eq!(p("ftp://h/f.bin;type=i").unwrap(), "f.bin");
        assert_eq!(p("ftp://h/a;type=x/f.bin").unwrap(), "a;type=x/f.bin", "only a final ;type= is the type");
        assert!(p("ftp://h/pub;type=d").is_err(), "a listing is no file");
        assert_eq!(p("ftps://h/%E1%9E%80.zip").unwrap(), "\u{1780}.zip");
        for bad in ["ftp://h/a%0d%0aDELE%20x", "ftp://h/a%0Ab", "ftp://h/a%00", "ftp://h/", "ftp://h/dir/", "http://h/a"] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_real_time_proves_the_same_file() {
        assert_eq!(mdtm_of("213 20261223010203\r\n").as_deref(), Some("20261223010203"));
        assert_eq!(mdtm_of("213 20261223010203.125").as_deref(), Some("20261223010203.125"));
        for bad in ["213 unknown", "213 ", "213 2026", "213 2026122301020x", "213 20261223010203.", "213 20261223010203.1x"] {
            assert_eq!(mdtm_of(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn a_cut_or_endless_reply_is_no_reply() {
        let read = |bytes: Vec<u8>| async move {
            let (a, mut b) = tokio::io::duplex(64 * 1024);
            b.write_all(&bytes).await.unwrap();
            drop(b);
            let mut r = BufReader::new(Box::new(a) as Box<dyn Io>);
            cmd(&mut r, None, Duration::from_secs(5)).await
        };
        assert_eq!(read(b"226-a\r\n226 ok\r\n".to_vec()).await.unwrap().0, 226);
        assert!(read(b"226 do".to_vec()).await.is_err(), "the connection ended mid-line");
        let mut long = b"226 ".to_vec();
        long.extend(vec![b'x'; MAX_LINE + 10]);
        long.extend(b"\r\n");
        assert!(read(long).await.is_err(), "an endless line");
        assert!(read(b"2260 x\r\n".to_vec()).await.is_err(), "no separator after the code");
    }

    #[test]
    fn passive_answers_give_a_port_only() {
        assert_eq!(epsv_port("229 Entering Extended Passive Mode (|||6446|)\n"), Some(6446));
        assert_eq!(epsv_port("229 x (!!!21!)"), Some(21));
        assert_eq!(epsv_port("229 x (|||0|)"), None);
        assert_eq!(epsv_port("229 garbage"), None);
        // the address in PASV is never used: 10.0.0.1 here, the data socket still goes to the control peer
        assert_eq!(pasv_port("227 Entering Passive Mode (10,0,0,1,4,1).\n"), Some(1025));
        assert_eq!(pasv_port("227 Entering Passive Mode 192,168,1,2,200,10\n"), Some(51210));
        assert_eq!(pasv_port("227 (1,2,3,4,300,1)"), None);
        assert_eq!(pasv_port("227 nothing"), None);
    }

    /// a scripted FTP server: anonymous only, one file, REST, PASV that names a foreign address
    async fn server(body: &'static [u8], pasv_lies: bool) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut r = BufReader::new(r);
            let mut seen = vec![];
            w.write_all(b"220-welcome\r\n220 ready\r\n").await.unwrap();
            let mut rest = 0usize;
            let mut data: Option<TcpListener> = None;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let (c, arg) = line.split_once(' ').unwrap_or((&line, ""));
                let reply = match c {
                    "USER" => "331 pass".to_string(),
                    "PASS" => "230 ok".into(),
                    "TYPE" => "200 ok".into(),
                    "SIZE" if arg == "pub/f.bin" => format!("213 {}", body.len()),
                    "MDTM" if arg == "pub/f.bin" => "213 20261223010203".into(),
                    "SIZE" | "MDTM" | "RETR" if arg != "pub/f.bin" => "550 no".into(),
                    "REST" => {
                        rest = arg.parse().unwrap();
                        "350 ok".into()
                    }
                    "EPSV" if pasv_lies => "502 no".into(),
                    "EPSV" | "PASV" => {
                        rest = 0; // like real servers: REST only counts right before RETR
                        let d = TcpListener::bind("127.0.0.1:0").await.unwrap();
                        let p = d.local_addr().unwrap().port();
                        data = Some(d);
                        if c == "EPSV" {
                            format!("229 x (|||{p}|)")
                        } else {
                            format!("227 x (203,0,113,9,{},{})", p / 256, p % 256)
                        }
                    }
                    "RETR" => {
                        w.write_all(b"150 here\r\n").await.unwrap();
                        let (mut d, _) = data.take().unwrap().accept().await.unwrap();
                        d.write_all(&body[rest..]).await.unwrap();
                        drop(d);
                        "226 done".into()
                    }
                    "QUIT" => break,
                    _ => "502 no".into(),
                };
                w.write_all(format!("{reply}\r\n").as_bytes()).await.unwrap();
            }
            seen
        });
        (port, h)
    }

    fn local() -> Policy {
        Policy { allow_private: vec!["127.0.0.1".into()] }
    }

    async fn fetch(port: u16, path: &str, from: u64) -> Result<(Remote, Vec<u8>, u64), String> {
        let u = Url::parse(&format!("ftp://127.0.0.1:{port}/{path}")).unwrap();
        let mut s = Session::open(&u, &local(), None, Duration::from_secs(5)).await?;
        let p = path_of(&u)?;
        let st = s.stat(&p).await?;
        let (mut r, at) = s.retr(&p, from).await?;
        let mut v = vec![];
        r.read_to_end(&mut v).await.unwrap();
        s.done(r).await?;
        Ok((st, v, at))
    }

    #[tokio::test]
    async fn anonymous_download_and_resume() {
        let (port, h) = server(b"0123456789", false).await;
        let (st, v, at) = fetch(port, "pub/f.bin", 4).await.unwrap();
        assert_eq!(st, Remote { size: Some(10), mdtm: Some("20261223010203".into()) });
        assert_eq!((v.as_slice(), at), (&b"456789"[..], 4));
        let seen = h.await.unwrap();
        assert!(seen.contains(&"USER anonymous".to_string()) && seen.contains(&"RETR pub/f.bin".to_string()), "{seen:?}");
    }

    #[tokio::test]
    async fn pasv_address_is_ignored_and_missing_file_is_named() {
        // the server says 203.0.113.9: the data connection still goes to 127.0.0.1 (else this would time out)
        let (port, _h) = server(b"abc", true).await;
        let (_, v, _) = fetch(port, "pub/f.bin", 0).await.unwrap();
        assert_eq!(v, b"abc");
        let (port, _h) = server(b"abc", false).await;
        assert_eq!(fetch(port, "pub/none", 0).await.unwrap_err(), "ftp-missing", "RETR 550, not SIZE 550, says it");
    }

    #[tokio::test]
    async fn private_server_is_refused_and_no_password_goes_out_in_plain_text() {
        let (port, h) = server(b"abc", false).await;
        let u = Url::parse(&format!("ftp://127.0.0.1:{port}/pub/f.bin")).unwrap();
        let e = Session::open(&u, &Policy { allow_private: vec![] }, None, Duration::from_secs(5)).await.err().unwrap();
        assert!(e.starts_with("Forbidden: "), "{e}");
        h.abort();
        let (port, h) = server(b"abc", false).await;
        let u = Url::parse(&format!("ftp://127.0.0.1:{port}/pub/f.bin")).unwrap();
        let e = Session::open(&u, &local(), Some(("me".into(), "secret".into())), Duration::from_secs(5)).await.err().unwrap();
        assert_eq!(e, "ftp-insecure-login");
        drop(e);
        // the server never saw USER or PASS
        let seen = tokio::time::timeout(Duration::from_secs(5), h).await.unwrap().unwrap();
        assert_eq!(seen, vec!["AUTH TLS".to_string()]);
    }
}
