// SPDX-License-Identifier: RPL-1.5
//! G7 F08 queues: N at once, retry to the end, finish actions with a recorded power call (Q-02).
use gdm_app::app::{lock, App};
use gdm_app::queue::Queue;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn app(tag: &str, q: Queue) -> (Arc<App>, Arc<Mutex<Vec<String>>>, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("gdm-q-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    {
        let mut s = lock(&a.settings);
        s.download_dir = d.join("dl").display().to_string();
        s.queues = vec![q, Queue { id: "sync".into(), sync: true, ..Default::default() }];
    }
    a.apply_limit();
    let rec = Arc::new(Mutex::new(vec![]));
    let r2 = rec.clone();
    *lock(&a.power) = Box::new(move |act, force| {
        r2.lock().unwrap().push(format!("{act}{}", if force { "+force" } else { "" }));
        Ok(())
    });
    a.countdown_ms.store(800, Ordering::Relaxed);
    (a, rec, d)
}

fn add(a: &Arc<App>, url: &str) -> String {
    let id = a.add_and_start(url, None, None, vec![], true, false).unwrap();
    a.queue_put(std::slice::from_ref(&id), Some("main")).unwrap();
    id
}

async fn ticks(a: &Arc<App>, secs: u64, mut until: impl FnMut(&Arc<App>) -> bool) -> bool {
    let t0 = std::time::Instant::now();
    let mut last = chrono::Utc::now();
    while t0.elapsed() < Duration::from_secs(secs) {
        let now = chrono::Utc::now();
        a.queue_tick(now, last).await;
        last = now;
        if until(a) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn q02_finish_countdown_then_power_and_main_queue_empties() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, rec, d) = app("done", Queue { id: "main".into(), max_active: 2, on_done: "sleep".into(), ..Default::default() });
    let ids: Vec<String> = (1..=4).map(|i| add(&a, &fx.url(&format!("/p/200000/{i}/400000/f{i}.bin")))).collect();
    a.queue_start("main", None).unwrap();
    let mut peak = 0;
    let done = ticks(&a, 60, |a| {
        let n = ids.iter().filter(|i| a.is_running(i)).count();
        peak = peak.max(n);
        !rec.lock().unwrap().is_empty()
    })
    .await;
    assert!(done, "power action never ran");
    assert!((1..=2).contains(&peak), "N at once = 2, saw {peak}");
    assert_eq!(*rec.lock().unwrap(), vec!["sleep".to_string()]);
    assert!(lock(&a.engine.store).queue_jobs("main").unwrap().is_empty(), "finished files leave the main queue");
    for i in &ids {
        assert_eq!(a.engine.job(i).unwrap().state, "complete");
    }
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn q02_manual_stop_and_cancel_and_new_work_never_shut_down() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, rec, d) = app("stop", Queue { id: "main".into(), on_done: "shutdown".into(), ..Default::default() });
    // 1. stopped by hand => no action at all
    let slow = add(&a, &fx.url("/p/5000000/9/100000/slow.bin"));
    a.queue_start("main", None).unwrap();
    ticks(&a, 5, |a| a.is_running(&slow)).await;
    a.queue_stop("main").await;
    ticks(&a, 3, |_| false).await;
    assert!(rec.lock().unwrap().is_empty(), "manual stop => no shutdown");
    a.remove(&slow, false).await.unwrap();

    // 2. finished => countdown; [cancel] => nothing
    add(&a, &fx.url("/p/100000/3/0/a.bin"));
    a.queue_start("main", None).unwrap();
    assert!(ticks(&a, 30, |a| a.queue_states().get("main").is_some_and(|s| s.countdown.is_some())).await);
    let c = a.counting().expect("the banner with [Cancel] shows it"); // the tick's: the page's queue list is older
    assert_eq!((c.id.as_str(), c.action.as_str()), ("main", "shutdown"));
    a.queue_cancel_action("main");
    assert!(a.counting().is_none());
    ticks(&a, 2, |_| false).await;
    assert!(rec.lock().unwrap().is_empty(), "cancelled countdown => no shutdown");

    // 3. finished => countdown; a download starts meanwhile => re-check refuses the action
    add(&a, &fx.url("/p/100000/4/0/b.bin"));
    a.queue_start("main", None).unwrap();
    assert!(ticks(&a, 30, |a| a.queue_states().get("main").is_some_and(|s| s.countdown.is_some())).await);
    let other = a.add_and_start(&fx.url("/p/5000000/5/100000/other.bin"), None, None, vec![], true, true).unwrap();
    ticks(&a, 3, |_| false).await;
    assert!(rec.lock().unwrap().is_empty(), "a running download => no shutdown");
    a.pause(&other).await;
    let _ = std::fs::remove_dir_all(d);
}

/// lead decision 2026-12-11: a queue whose every file failed does not hibernate/shut down the PC over files nobody
/// looked at (it used to run the action anyway); it says "N files need you" instead. Retries wait (30 s, 2 min,
/// 10 min; shortened here) before the queue tries a failed file again.
#[tokio::test(flavor = "multi_thread")]
async fn failed_file_retries_then_stops_and_no_power_action() {
    let (a, rec, d) = app("retry", Queue { id: "main".into(), retries: 1, on_done: "hibernate".into(), ..Default::default() });
    a.retry_ms.store(1500, Ordering::Relaxed);
    // 418: a plain HTTP error the engine does not retry by itself (not a decision, login or 404 case)
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let bad = add(&a, &fx.url("/status?code=418"));
    a.queue_start("main", None).unwrap();
    let t0 = std::time::Instant::now();
    let needs = |a: &Arc<App>| a.toasts_after(0).iter().any(|t| t.kind == "queue-needs-you" && t.name == "1");
    assert!(ticks(&a, 120, needs).await, "the queue must finish after the retries");
    assert!(t0.elapsed() >= Duration::from_millis(1500), "the retry waited");
    let row = a.view_rows(lock(&a.engine.store).list(None, 100).unwrap()).into_iter().find(|r| r.row.id == bad).unwrap();
    assert_eq!(row.row.state, "failed");
    assert_eq!(row.row.retries, 2, "tried once, retried once, then given up");
    ticks(&a, 2, |_| false).await;
    assert!(rec.lock().unwrap().is_empty(), "every file failed => no power action");
    assert!(a.queue_states().get("main").is_some_and(|s| s.countdown.is_none()));
    let _ = std::fs::remove_dir_all(d);
}

/// a file the user paused inside a running queue stays paused (it used to restart within a second)
#[tokio::test(flavor = "multi_thread")]
async fn a_user_pause_inside_a_running_queue_stays_paused() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, _rec, d) = app("upause", Queue { id: "main".into(), ..Default::default() });
    let slow = add(&a, &fx.url("/p/5000000/9/100000/slow.bin"));
    a.queue_start("main", None).unwrap();
    assert!(ticks(&a, 5, |a| a.is_running(&slow)).await);
    a.pause_user(&slow).await;
    assert!(!ticks(&a, 3, |a| a.is_running(&slow)).await, "restarted by the queue");
    assert_eq!(a.engine.job(&slow).unwrap().error_code.as_deref(), Some("User"));
    a.queue_stop("main").await;
    // Start Queue by hand (IDM) starts the files the user stopped too; it used to end at once with "needs you"
    a.queue_start_by_hand("main").unwrap();
    assert!(ticks(&a, 5, |a| a.is_running(&slow)).await, "Start Queue by hand left the user's pause");
    a.queue_stop("main").await;
    let _ = std::fs::remove_dir_all(d);
}

/// F11 quota (IDM "Download limits"): over the cap => downloads pause; the next period resumes them by itself
#[tokio::test(flavor = "multi_thread")]
async fn quota_pauses_then_resumes_next_period() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, _rec, d) = app("quota", Queue { id: "main".into(), ..Default::default() });
    lock(&a.settings).quota_mb = 2; // > one checkpoint (2 s) of transfer, so each period keeps its bytes
    lock(&a.quota).test_period = Some(Duration::from_secs(5));
    let id = a.add_and_start(&fx.url("/file?size=5242880&seed=21&trate=600000"), None, None, vec![], true, true).unwrap();
    let t0 = std::time::Instant::now();
    let mut paused_seen = false;
    loop {
        a.quota_tick().await;
        if !a.is_running(&id) && a.quota_blocked("") {
            paused_seen = true;
        }
        if a.engine.job(&id).unwrap().state == "complete" {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "never completed");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(paused_seen, "the quota never paused the download");
    assert!(t0.elapsed() > Duration::from_secs(5), "5 MB under a 2 MB/period quota needs more than one period");
    assert_eq!(
        gdm_core::finalize::sha_handle(&std::fs::File::open(a.engine.job(&id).unwrap().dir.join("file")).unwrap()).unwrap(),
        gdm_fixture::expected_sha256(21, 5242880)
    );
    let _ = std::fs::remove_dir_all(d);
}

/// IDM "Options on completion" of one download: the PC goes off after it, but only once nothing else downloads; a
/// failed or removed download, or [Cancel], leaves the PC on
#[tokio::test(flavor = "multi_thread")]
async fn one_download_when_done_waits_for_the_others_then_counts_down() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, rec, d) = app("after", Queue { id: "main".into(), ..Default::default() });
    let run = |u: String| a.add_and_start(&u, None, None, vec![], true, true).unwrap();
    // what the banner with [Cancel] shows
    let counting = |a: &Arc<App>| a.counting().is_some_and(|c| c.id == "job");
    let done = |a: &Arc<App>, id: &str| a.engine.job(id).is_ok_and(|j| j.state == "complete");
    // 1. another file is still downloading: no countdown until it ends too
    let other = run(fx.url("/p/1500000/11/300000/other.bin"));
    let id = run(fx.url("/p/100000/12/0/a.bin"));
    lock(&a.after).insert(id.clone(), "shutdown".into());
    assert!(ticks(&a, 30, |a| done(a, &id)).await);
    assert!(a.is_running(&other), "the test needs the other file to be slower");
    assert!(!ticks(&a, 1, counting).await, "a running download is never cut off");
    assert!(ticks(&a, 30, |_| !rec.lock().unwrap().is_empty()).await);
    assert_eq!(*rec.lock().unwrap(), vec!["shutdown".to_string()]);
    assert!(done(&a, &other) && a.toasts_after(0).iter().any(|t| t.kind == "countdown" && t.id == "job"));
    // 1b. two downloads, two wishes: one countdown, for the one that turns off more
    let (x, y) = (run(fx.url("/p/100000/14/0/x.bin")), run(fx.url("/p/100000/15/0/y.bin")));
    lock(&a.after).extend([(x.clone(), "shutdown".to_string()), (y.clone(), "sleep".to_string())]);
    assert!(ticks(&a, 30, |_| rec.lock().unwrap().len() == 2).await);
    ticks(&a, 2, |_| false).await;
    assert_eq!(*rec.lock().unwrap(), vec!["shutdown".to_string(), "shutdown".to_string()]);
    // 1c. a queue's countdown and a download's: only the one on screen, and [Cancel] leaves none behind
    lock(&a.settings).queues[0].on_done = "hibernate".into();
    let z = add(&a, &fx.url("/p/100000/16/0/z.bin"));
    lock(&a.after).insert(z, "sleep".into());
    a.queue_start("main", None).unwrap();
    assert!(ticks(&a, 30, counting).await);
    assert!(a.queue_states()["main"].countdown.is_none());
    a.queue_cancel_action("job");
    ticks(&a, 2, |_| false).await;
    assert_eq!(rec.lock().unwrap().len(), 2, "cancelled: nothing else goes off");
    // 2. [Cancel]
    let id = run(fx.url("/p/100000/13/0/b.bin"));
    lock(&a.after).insert(id.clone(), "sleep".into());
    assert!(ticks(&a, 30, counting).await);
    a.queue_cancel_action("job");
    // 3. a download that failed, and one removed
    let bad = run(fx.url("/status?code=404"));
    lock(&a.after).insert(bad.clone(), "sleep".into());
    ticks(&a, 3, |_| false).await;
    a.remove(&bad, false).await.unwrap();
    assert!(lock(&a.after).is_empty());
    ticks(&a, 2, |_| false).await;
    assert_eq!(rec.lock().unwrap().len(), 2, "only the first ones shut down");
    let _ = std::fs::remove_dir_all(d);
}

/// IDM "force processes to terminate": only when the queue says so, and only for a shutdown
#[tokio::test(flavor = "multi_thread")]
async fn force_goes_with_a_shutdown_only() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    for (i, (what, want)) in [("shutdown", "shutdown+force"), ("sleep", "sleep")].into_iter().enumerate() {
        let (a, rec, d) = app(&format!("force{i}"), Queue { id: "main".into(), on_done: what.into(), force: true, ..Default::default() });
        add(&a, &fx.url(&format!("/p/100000/{}/0/f.bin", 20 + i)));
        a.queue_start("main", None).unwrap();
        assert!(ticks(&a, 30, |_| !rec.lock().unwrap().is_empty()).await);
        assert_eq!(*rec.lock().unwrap(), vec![want.to_string()]);
        let _ = std::fs::remove_dir_all(d);
    }
}

/// IDM "Virus checking": the program the user set runs with the finished file, with no window press
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn the_users_scanner_runs_on_every_finished_file() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let (a, _rec, d) = app("scan", Queue { id: "main".into(), ..Default::default() });
    // stands in for a scanner: it leaves a mark on the file it was given
    let program = format!(r"{}\System32\attrib.exe", std::env::var("SystemRoot").unwrap());
    lock(&a.settings).hooks.insert("scan".into(), gdm_app::hook::Hook { program, args: vec!["+R".into(), "{file}".into()] });
    let id = a.add_and_start(&fx.url("/p/100000/31/0/s.bin"), None, None, vec![], true, true).unwrap();
    let ro = |a: &Arc<App>| {
        a.engine.job(&id).is_ok_and(|j| j.state == "complete" && std::fs::metadata(j.dir.join(&j.name)).is_ok_and(|m| m.permissions().readonly()))
    };
    assert!(ticks(&a, 30, ro).await, "the scanner did not get the file: {:?}", a.toasts_after(0).iter().map(|t| &t.name).collect::<Vec<_>>());
    let j = a.engine.job(&id).unwrap();
    let mut p = std::fs::metadata(j.dir.join(&j.name)).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    p.set_readonly(false);
    let _ = std::fs::set_permissions(j.dir.join(&j.name), p);
    let _ = std::fs::remove_dir_all(d);
}
