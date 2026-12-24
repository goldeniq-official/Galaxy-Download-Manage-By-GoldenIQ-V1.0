// SPDX-License-Identifier: RPL-1.5
//! The site grabber's own browser on the real WebView2 (browser.rs): "Process Javascript" runs a page's scripts with
//! no network at all, as seen by the server; a page that hangs is given up in time; a login's cookies come out.
#![cfg(windows)]
use gdm_app::browser;
use gdm_fixture::Fixture;
use std::time::{Duration, Instant};
use url::Url;

const PAGE: &str = r#"<html><head><link rel=stylesheet href="/static/s.css"><script src="/static/ext.js"></script></head>
<body><a href="plain.zip">p</a>
<script>
document.write('<a href="' + 'built' + '.zip">b</a>');
fetch('/static/fetch').catch(() => {});
new Image().src = '/static/img';
navigator.sendBeacon('/static/beacon', 'x');
try { new WebSocket('ws://' + location.host + '/ws'); } catch (e) {}
try { new Worker('/static/worker.js'); } catch (e) {}
alert('nobody waits for this');
setTimeout(() => { location.href = '/static/away'; }, 50);
</script>
<img src="/static/tag.png"><iframe src="/static/frame.html"></iframe><video src="/static/v.mp4" autoplay></video>
</body></html>"#;

#[tokio::test(flavor = "multi_thread")]
async fn process_javascript_runs_scripts_with_no_network() {
    let f = Fixture::start("127.0.0.1:0").await;
    let page = Url::parse(&f.url("/static/js/index.html")).unwrap();
    let r = browser::renderer();
    let run = r.0.clone().unwrap();
    let dom = run(page.clone(), PAGE.into()).await.expect("the page ran");
    assert!(dom.contains(r#"href="built.zip""#), "{dom}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(f.log().is_empty(), "the page reached the network: {:?}", f.log().iter().map(|q| q.target.clone()).collect::<Vec<_>>());

    // a page that never ends gives no links, in time, and the next page runs in a new browser
    let t = Instant::now();
    assert!(run(page.clone(), "<script>while (true) {}</script>".into()).await.is_none());
    assert!(t.elapsed() < Duration::from_secs(15), "{:?}", t.elapsed());
    let dom = run(page.clone(), "<script>document.write('<a href=again.zip>a</a>')</script>".into()).await.expect("next page");
    assert!(dom.contains("again.zip"));

    // the crawler stops waiting first (its own time is up): that browser, still stuck, never gets the next page
    assert!(tokio::time::timeout(Duration::from_secs(1), run(page.clone(), "<script>while (true) {}</script>".into())).await.is_err());
    let t = Instant::now();
    let dom = run(page.clone(), "<script>document.write('<a href=fresh.zip>a</a>')</script>".into()).await.expect("a fresh browser");
    assert!(dom.contains("fresh.zip"));
    assert!(t.elapsed() < Duration::from_secs(8), "waited for the stuck one: {:?}", t.elapsed());
    assert!(f.log().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logins_cookies_and_user_agent_come_out() {
    let f = Fixture::start("127.0.0.1:0").await;
    f.add_blob("c/index.html", b"<script>document.cookie = 'sid=abc; path=/'; document.cookie = 'deep=1; path=/members/';</script>ok".to_vec());
    let start = Url::parse(&f.url("/static/c/index.html")).unwrap();
    let b = browser::Browser::open(browser::Kind::Login, Some(start.clone()), false);
    let got = tokio::task::spawn_blocking(move || {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some((c, ua)) = b.cookies(&start).filter(|(c, _)| c.iter().any(|k| k.name == "sid" && k.value == "abc")) {
                return Some((c, ua));
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    })
    .await
    .unwrap();
    let (cookie, ua) = got.expect("the login's cookies");
    assert!(cookie.iter().any(|k| k.name == "deep" && k.path == "/members/"), "a deeper folder's cookie, with its folder: {cookie:?}");
    assert!(cookie.iter().any(|k| k.name == "sid" && k.path == "/"), "{cookie:?}");
    assert!(ua.starts_with("Mozilla/") && ua.contains("Edg/"), "{ua}");
}
