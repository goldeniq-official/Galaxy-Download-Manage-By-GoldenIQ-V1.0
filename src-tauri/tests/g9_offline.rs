// SPDX-License-Identifier: RPL-1.5
//! The grabber's offline copy (IDM "convert links to local for offline browsing"), end to end: a project round
//! explores a site, its pages are saved at once in the mirror folders (links to files not downloaded yet stay web
//! links), and once the files are downloaded the pages link to them on disk (src/offline.rs)
use gdm_app::app::{lock, App};
use gdm_app::grabproj::{self, Project};
use gdm_fixture::Fixture;
use std::time::Duration;

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_pages_link_to_downloads_once_they_are_on_disk() {
    let d = std::env::temp_dir().join(format!("gdm-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).queues.push(gdm_app::queue::Queue { id: "q-1".into(), name: "Docs".into(), ..Default::default() });
    let f = Fixture::start("127.0.0.1:0").await;
    f.add_blob(
        "s/index.html",
        br#"<html><head><link rel="stylesheet" href="site.css"><script src="app.js"></script></head><body>
        <a href="a.zip">a</a> <a href="p2.html#part">two</a> <a href="https://example.org/x">out</a> <img src="logo.png"></body></html>"#
            .to_vec(),
    );
    f.add_blob("s/p2.html", br#"<a href="index.html">home</a> <a href="a.zip">a</a>"#.to_vec());
    f.add_blob("s/a.zip", vec![7; 1000]);
    f.add_blob("s/logo.png", vec![1; 100]);
    f.add_blob("s/site.css", b"body { background: url(logo.png) } .x { background: url(//evil/share/x.png) }".to_vec());
    let mut p =
        Project { name: "Docs".into(), dir: d.join("dl"), keep: true, queue: Some("q-1".into()), round: "explore-add".into(), ..Default::default() };
    p.cfg.start = f.url("/static/s/index.html");
    p.cfg.delay_ms = 0;
    p.cfg.robots = false;
    p.cfg.types = "*.zip, *.png, *.css".into();
    p.cfg.offline = true;
    grabproj::save(&a, &mut p).unwrap();

    a.queue_start("q-1", None).unwrap();
    let host = url::Url::parse(&f.url("/")).unwrap();
    let site = d.join("dl").join(format!("{}_{}", host.host_str().unwrap(), host.port().unwrap())).join("static").join("s");
    let index = site.join("index.html");
    until("the pages are saved", || index.exists() && site.join("p2.html").exists()).await;
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    until("the saved page is complete", || read(&index).contains("Content-Security-Policy")).await;
    let first = read(&index);
    assert!(first.contains(r##"href="p2.html#part""##), "pages link to pages at once: {first}");
    assert!(first.contains(&f.url("/static/s/a.zip")), "a file not downloaded yet stays a web link: {first}");
    assert!(!first.contains("<script"));

    // the files are downloaded: the pages link to them on disk
    let jobs = lock(&a.engine.store).queue_jobs("q-1").unwrap();
    assert_eq!(jobs.len(), 3, "a.zip, logo.png, site.css");
    for j in &jobs {
        a.start(j, gdm_core::Unverified::Ask);
    }
    until("downloaded", || jobs.iter().all(|j| a.engine.job(j).is_ok_and(|j| j.state == "complete" || j.state == "unprotected"))).await;
    assert!(gdm_app::offline::pending(), "the ended downloads wait to be linked");
    gdm_app::offline::flush(&a);
    let o = read(&index);
    assert!(o.contains(r#"href="a.zip""#) && o.contains(r#"src="logo.png""#), "{o}");
    assert!(o.contains(r#"url("logo.png")"#) && !o.contains("evil") && !o.contains("site.css"), "the sheet is put in, made local: {o}");
    assert!(o.contains(r#"href="https://example.org/x""#), "a link to another site stays a web link");
    assert!(read(&site.join("p2.html")).contains(r#"href="index.html""#));
    assert!(site.join("a.zip").exists());
    #[cfg(windows)]
    {
        let z = read(&site.join("index.html:Zone.Identifier"));
        assert!(z.contains("ZoneId=3") && z.contains("HostUrl=http") && !z.contains('?'), "Mark of the Web: {z}");
    }

    // a page the user edited is not written over (its size and time are not GDM's any more)
    std::fs::write(site.join("p2.html"), b"my notes").unwrap();
    let set_again = std::fs::read_dir(d.join("data").join("grabber").join("pages")).unwrap().count();
    assert_eq!(set_again, 1);
    assert!(gdm_app::offline::write(&a, &p.id).is_ok());
    assert_eq!(std::fs::read(site.join("p2.html")).unwrap(), b"my notes", "the user's edit stays");
    assert!(read(&index).contains(r#"href="a.zip""#), "the other pages are still written");

    // a file on disk that is not one of its pages keeps its name: the next page is saved beside it
    std::fs::remove_file(site.join("p2.html")).unwrap();
    std::fs::write(site.join("p2.html"), b"mine").unwrap();
    f.add_blob("s/index.html", br#"<a href="p2.html">two</a>"#.to_vec());
    let mut p2 = grabproj::load(&a, &p.id).unwrap();
    p2.files.clear();
    grabproj::save(&a, &mut p2).unwrap();
    gdm_app::offline::forget(&a, &p.id);
    a.queue_stop("q-1").await;
    a.queue_start("q-1", None).unwrap();
    until("saved beside it", || site.join("p2_2.html").exists()).await;
    assert_eq!(std::fs::read(site.join("p2.html")).unwrap(), b"mine");
    a.queue_stop("q-1").await;
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}
