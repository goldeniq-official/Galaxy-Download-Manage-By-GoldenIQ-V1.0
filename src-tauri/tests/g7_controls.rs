// SPDX-License-Identifier: RPL-1.5
//! Runtime controls of a running download that no test covered (coverage map 2026-12-15): its own speed limit
//! (download window) and Pause all.
use gdm_app::app::{lock, App};
use std::time::{Duration, Instant};

async fn running(a: &std::sync::Arc<App>, id: &str) {
    for _ in 0..100 {
        if a.engine.job(id).unwrap().done > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id} never started");
}

#[tokio::test(flavor = "multi_thread")]
async fn c01_a_download_slows_to_its_own_limit() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-ct1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    // Live bytes written grow in whole 1 MiB write buffers per connection: at 256 KB/s over several connections a
    // 3 s window read 0, 1 or 2 MiB, i.e. 683 KB/s with a working limiter (CI 2026-12-15/20). One stream (no
    // ranges) and a window of several buffers keep that error under the margin; a 2x leak still fails.
    let id = a.add_and_start(&fx.url("/norange?size=268435456&seed=5&rate=20000000"), Some("big.bin".into()), None, vec![], true, true).unwrap();
    // no checkpoints without ranges: the store's `done` stays 0, so wait on the live count
    let written = || a.live().into_iter().find(|l| l.id == id).map_or(0, |l| l.done);
    for _ in 0..100 {
        if written() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(written() > 0, "never started");
    a.set_job_limit(&id, 1024); // KB/s, as the download window sends it
    assert_eq!(a.job_limit(&id), 1024);
    tokio::time::sleep(Duration::from_secs(1)).await; // bytes already in flight
    let (t0, d0) = (Instant::now(), written());
    tokio::time::sleep(Duration::from_secs(4)).await;
    let got = written() - d0;
    let rate = got as f64 / t0.elapsed().as_secs_f64();
    assert!(got > 0 && rate < 1024.0 * 1024.0 * 1.6, "limited to 1024 KB/s, measured {:.0} KB/s", rate / 1024.0);
    a.pause(&id).await;
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn c02_pause_all_pauses_every_running_download_as_the_users_pause() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-ct2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let ids: Vec<String> = (0..2)
        .map(|i| {
            a.add_and_start(&fx.url(&format!("/file?size=67108864&seed={i}&trate=2000000")), Some(format!("f{i}.bin")), None, vec![], true, true)
                .unwrap()
        })
        .collect();
    for id in &ids {
        running(&a, id).await;
    }
    a.pause_all(true).await;
    assert_eq!(a.running(), 0);
    for id in &ids {
        let j = a.engine.job(id).unwrap();
        assert_eq!((j.state.as_str(), j.error_code.as_deref()), ("paused", Some("User")), "{id}");
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn c03_resume_all_restarts_paused_downloads_but_not_failed_or_finished_ones() {
    // a server that takes the connection and never answers: no reply can end a run while the test looks. Typed, as
    // the user's own address: an untyped 127.0.0.1 is refused (private address) and the run ended at once, so
    // `is_running` was a race (macos-15-intel, CI 2026-12-18 and 2026-12-27)
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = silent.local_addr().unwrap();
    let d = std::env::temp_dir().join(format!("gdm-ct3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let cases = [("paused", Some("User"), true), ("paused", None, true), ("paused", Some("http-404"), false), ("complete", None, false)];
    let ids: Vec<String> = (0..cases.len())
        .map(|i| {
            let url = format!("http://{addr}/file?seed={i}");
            a.engine.add(gdm_core::NewJob { url, dir: d.join("dl"), typed: true, ..Default::default() }).unwrap()
        })
        .collect();
    for (id, (state, err, _)) in ids.iter().zip(cases) {
        lock(&a.engine.store).set_state(id, state, err).unwrap();
    }
    a.resume_paused().unwrap();
    for (id, (state, err, resumed)) in ids.iter().zip(cases) {
        let on = a.is_running(id);
        let j = a.engine.job(id).unwrap(); // a run that ended at once says why here
        assert_eq!(on, resumed, "{state} {err:?}: now {} {:?}", j.state, j.error_code);
    }
    a.pause_all(false).await;
    drop(silent);
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread")]
async fn c04_cli_list_fits_one_pipe_message_on_a_long_history() {
    let d = std::env::temp_dir().join(format!("gdm-ct4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let long = "p".repeat(900);
    let jobs = (0..1500)
        .map(|i| gdm_core::NewJob { url: format!("https://example.com/{long}/f{i}.bin"), dir: d.join("dl"), ..Default::default() })
        .collect();
    a.engine.add_many(jobs, true).unwrap();
    let v = gdm_app::cli::serve(&a, "list", None, None, None, false, true, false).await;
    assert!(v.to_string().len() <= gdm_bridge::MAX_MSG as usize, "reply {} bytes", v.to_string().len());
    assert_eq!((v["ok"].as_bool(), v["more"].as_bool()), (Some(true), Some(true)));
    let n = v["jobs"].as_array().unwrap().len();
    assert!(n > 100 && n < 1500, "{n} rows");
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

/// the updater stops the downloads; the GDM that starts next (or this one, if the installer fails) goes on with them
#[tokio::test(flavor = "multi_thread")]
async fn c05_downloads_stopped_for_an_update_go_on_by_themselves() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-ct5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let add = |n: &str| a.add_and_start(&fx.url("/file?size=67108864&seed=5&trate=2000000"), Some(n.into()), None, vec![], true, true).unwrap();
    let (run, hand) =
        (add("run.bin"), a.engine.add(gdm_core::NewJob { url: fx.url("/file?size=1000&seed=9"), dir: d.join("dl"), ..Default::default() }).unwrap());
    lock(&a.engine.store).set_state(&hand, "paused", Some("User")).unwrap();
    running(&a, &run).await;
    assert!(a.busy());
    a.pause_for_update().await;
    assert!(!a.busy());
    a.resume_interrupted();
    assert!(a.is_running(&run), "the update must not leave it paused");
    assert!(!a.is_running(&hand), "what the user paused stays paused");
    a.pause_all(false).await;
    // a queue between two retries has nothing running, yet an update would end it
    lock(&a.qstate).entry("main".into()).or_default().active = true;
    assert!(a.busy());
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

/// Properties > Move and a rename: a folder that is refused must not cost the user the download, and its queue and
/// description go with it
#[tokio::test(flavor = "multi_thread")]
async fn c06_moving_a_download_never_loses_it() {
    let d = std::env::temp_dir().join(format!("gdm-ct6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("dl")).unwrap();
    std::fs::create_dir_all(d.join("two")).unwrap();
    let id = a.engine.add(gdm_core::NewJob { url: "https://example.com/f.bin".into(), dir: d.join("dl"), ..Default::default() }).unwrap();
    {
        let mut s = lock(&a.engine.store);
        s.set_queue(std::slice::from_ref(&id), Some("main")).unwrap();
        s.set_description(&id, Some("my notes")).unwrap();
    }
    assert!(a.relocate(&id, d.join("not-there"), "f.bin".into()).await.is_err());
    assert_eq!(a.engine.job(&id).unwrap().name, "f.bin", "the refused folder left the job alone");
    let n = a.relocate(&id, d.join("two"), "f.bin".into()).await.unwrap();
    assert!(a.engine.job(&id).is_err(), "one row, not two");
    let row = |id: &str| lock(&a.engine.store).rows(&[id.to_string()]).unwrap().pop().unwrap();
    assert_eq!((row(&n).queue.as_deref(), row(&n).description.as_deref()), (Some("main"), Some("my notes")));
    let n = a.relocate(&n, d.join("two"), "F.bin".into()).await.unwrap();
    assert_eq!(a.engine.job(&n).unwrap().name, "F.bin", "a change of letter case is not a clash with itself");
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

/// Undo of a deleted smart folder brings its chosen folder back, but the page can never name a folder of its own
#[test]
fn c07_undo_of_a_deleted_smart_folder_keeps_its_folder() {
    let d = std::env::temp_dir().join(format!("gdm-ct7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    let put = |cats: &[gdm_app::app::Category]| {
        let s = a.merge_settings(serde_json::json!({ "categories": cats })).unwrap();
        *lock(&a.settings) = s;
        lock(&a.settings).categories.clone()
    };
    lock(&a.settings).categories[1].dir = r"D:\Archives".into();
    let full = lock(&a.settings).categories.clone();
    let gone = full[1].id.clone();
    let left: Vec<_> = full.iter().filter(|c| c.id != gone).cloned().collect();
    put(&left);
    assert_eq!(put(&full), full, "Undo");
    put(&left);
    let mut evil = full.clone();
    evil[1].dir = r"C:\Windows".into();
    assert_eq!(put(&evil)[1].dir, "", "a path only the page knows is dropped");
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}
