// SPDX-License-Identifier: RPL-1.5
//! Grabber projects on a schedule (IDM grabber scheduler / synchronisation): a round of the project's queue
//! explores the site first, then its ticked files become downloads in that queue, never twice (src/grabproj.rs)
use gdm_app::app::{lock, App};
use gdm_app::grabproj::{self, Project};
use gdm_fixture::Fixture;
use std::time::Duration;

/// one crawl at a time in the app (GRAB_BUSY): the tests take turns
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn round(a: &std::sync::Arc<App>, q: &str) {
    a.queue_start(q, None).unwrap();
    for _ in 0..400 {
        if !lock(&a.qstate).get(q).is_some_and(|s| s.preparing) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the round never ended");
}

fn jobs_of(p: &Project) -> Vec<(&str, Option<&str>)> {
    let mut v: Vec<(&str, Option<&str>)> = p.files.iter().map(|i| (i.f.name.as_str(), i.job.as_deref())).collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_round_explores_then_queues_new_ticked_files_once() {
    let _s = SERIAL.lock().await;
    let d = std::env::temp_dir().join(format!("gdm-gproj-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).queues.push(gdm_app::queue::Queue { id: "q-1".into(), name: "Photos".into(), ..Default::default() });
    let f = Fixture::start("127.0.0.1:0").await;
    f.add_blob("s/index.html", br#"<a href="a.zip">a</a> <a href="b.zip">b</a>"#.to_vec());
    let mut p = Project { name: "Photos".into(), dir: d.join("dl"), queue: Some("q-1".into()), round: "explore-add".into(), ..Default::default() };
    p.cfg.start = f.url("/static/s/index.html");
    p.cfg.delay_ms = 0;
    p.cfg.types = "*.zip".into();
    grabproj::save(&a, &mut p).unwrap();
    assert_eq!(grabproj::owner(&a, "q-1").as_deref(), Some(p.id.as_str()));

    // round 1: both files found, ticked, each a download in the project's queue
    round(&a, "q-1").await;
    let p1 = grabproj::load(&a, &p.id).unwrap();
    assert!(jobs_of(&p1).iter().all(|(_, j)| j.is_some()), "{:?}", jobs_of(&p1));
    let queued = lock(&a.engine.store).queue_jobs("q-1").unwrap();
    assert_eq!(queued.len(), 2);

    // the user unticks nothing, the site gets a new file: round 2 queues only that one
    f.add_blob("s/index.html", br#"<a href="a.zip">a</a> <a href="b.zip">b</a> <a href="c.zip">c</a>"#.to_vec());
    round(&a, "q-1").await;
    let p2 = grabproj::load(&a, &p.id).unwrap();
    assert_eq!(p2.files.len(), 3);
    assert_eq!(lock(&a.engine.store).queue_jobs("q-1").unwrap().len(), 3, "a and b are not added twice");
    assert_eq!(jobs_of(&p2)[..2], jobs_of(&p1)[..2], "a and b keep their downloads");

    // "explore-list": a new file is only listed (unticked), nothing is queued
    let mut p3 = p2.clone();
    p3.round = "explore-list".into();
    grabproj::save(&a, &mut p3).unwrap();
    f.add_blob("s/index.html", br#"<a href="a.zip">a</a> <a href="d.zip">d</a>"#.to_vec());
    round(&a, "q-1").await;
    let p4 = grabproj::load(&a, &p.id).unwrap();
    let dfile = p4.files.iter().find(|i| i.f.name == "d.zip").unwrap();
    assert!(!dfile.on && dfile.job.is_none());
    assert_eq!(p4.files.len(), 4, "b and c, not linked this time, stay listed with their downloads");
    assert_eq!(lock(&a.engine.store).queue_jobs("q-1").unwrap().len(), 3);

    // "checked": no exploring at all; the ticked file without a download (d, ticked by the user) is queued
    let mut p5 = p4.clone();
    p5.round = "checked".into();
    p5.files.iter_mut().find(|i| i.f.name == "d.zip").unwrap().on = true;
    grabproj::save(&a, &mut p5).unwrap();
    let before = f.log().len();
    round(&a, "q-1").await;
    assert_eq!(f.log().len(), before, "no request to the site");
    assert_eq!(lock(&a.engine.store).queue_jobs("q-1").unwrap().len(), 4);

    // a round whose queue is stopped while it explores leaves the queue stopped, not preparing
    a.queue_stop("q-1").await;
    assert!(!lock(&a.qstate)["q-1"].preparing);
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

/// security review 2026-12-24: a stopped round adds nothing; a round never writes back a project deleted or edited
/// while it explored; a removed queue is no project's any more (its id "q-<n>" may be given to a new queue)
#[tokio::test(flavor = "multi_thread")]
async fn a_round_never_outlives_its_stop_its_project_or_its_queue() {
    let _s = SERIAL.lock().await;
    let d = std::env::temp_dir().join(format!("gdm-gproj2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).queues.push(gdm_app::queue::Queue { id: "q-1".into(), name: "Slow".into(), ..Default::default() });
    let f = Fixture::start("127.0.0.1:0").await;
    // the second page waits for the per-host delay: the round is still exploring when it is stopped
    f.add_blob("s/index.html", br#"<a href="a.zip">a</a> <a href="p2.html">2</a>"#.to_vec());
    f.add_blob("s/p2.html", br#"<a href="b.zip">b</a>"#.to_vec());
    let mut p = Project { name: "Slow".into(), dir: d.join("dl"), queue: Some("q-1".into()), round: "explore-add".into(), ..Default::default() };
    p.cfg.start = f.url("/static/s/index.html");
    p.cfg.delay_ms = 1500;
    p.cfg.types = "*.zip".into();
    p.cfg.robots = false;
    grabproj::save(&a, &mut p).unwrap();

    a.queue_start("q-1", None).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.queue_stop("q-1").await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(lock(&a.engine.store).queue_jobs("q-1").unwrap().is_empty(), "a stopped round adds nothing");
    assert!(grabproj::load(&a, &p.id).unwrap().files.is_empty());

    // deleted while it explores: not written back
    a.queue_start("q-1", None).unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    {
        let _g = grabproj::lock();
        grabproj::delete(&a, &p.id).unwrap();
    }
    for _ in 0..200 {
        if !lock(&a.qstate)["q-1"].preparing {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(grabproj::load(&a, &p.id).is_err(), "the deleted project stays deleted");
    assert!(lock(&a.engine.store).queue_jobs("q-1").unwrap().is_empty());

    // a removed queue: the project no longer owns its id
    let mut p = Project { name: "Q".into(), dir: d.join("dl"), queue: Some("q-1".into()), ..Default::default() };
    grabproj::save(&a, &mut p).unwrap();
    grabproj::forget_queues(&a, &["main".into(), "sync".into()]);
    assert_eq!(grabproj::load(&a, &p.id).unwrap().queue, None);
    assert_eq!(grabproj::owner(&a, "q-1"), None);
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}
