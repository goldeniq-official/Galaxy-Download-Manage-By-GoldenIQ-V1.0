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
    let id = a.add_and_start(&fx.url("/file?size=268435456&seed=5&trate=20000000"), Some("big.bin".into()), None, vec![], true, true).unwrap();
    running(&a, &id).await;
    a.set_job_limit(&id, 256); // KB/s, as the download window sends it
    assert_eq!(a.job_limit(&id), 256);
    tokio::time::sleep(Duration::from_secs(1)).await; // bytes already in flight
                                                      // live bytes written: the store's `done` is saved in steps of about 1 MiB, too coarse for a 3 s window
    let written = || a.live().into_iter().find(|l| l.id == id).unwrap().done;
    let (t0, d0) = (Instant::now(), written());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let rate = (written() - d0) as f64 / t0.elapsed().as_secs_f64();
    assert!(rate < 256.0 * 1024.0 * 1.6, "limited to 256 KB/s, measured {:.0} KB/s", rate / 1024.0);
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
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-ct3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("dl")).unwrap();
    let cases = [("paused", Some("User"), true), ("paused", None, true), ("paused", Some("http-404"), false), ("complete", None, false)];
    let ids: Vec<String> = (0..cases.len())
        .map(|i| {
            let url = fx.url(&format!("/file?size=67108864&seed={i}&trate=100000"));
            a.engine.add(gdm_core::NewJob { url, dir: d.join("dl"), ..Default::default() }).unwrap()
        })
        .collect();
    for (id, (state, err, _)) in ids.iter().zip(cases) {
        lock(&a.engine.store).set_state(id, state, err).unwrap();
    }
    a.resume_paused().unwrap();
    for (id, (state, err, resumed)) in ids.iter().zip(cases) {
        assert_eq!(a.is_running(id), resumed, "{state} {err:?}");
    }
    a.pause_all(false).await;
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
    let jobs =
        (0..600).map(|i| gdm_core::NewJob { url: format!("https://example.com/{long}/f{i}.bin"), dir: d.join("dl"), ..Default::default() }).collect();
    a.engine.add_many(jobs, true).unwrap();
    let v = gdm_app::cli::serve(&a, "list", None, None, None, false, true, false).await;
    assert!(v.to_string().len() <= gdm_bridge::MAX_MSG as usize, "reply {} bytes", v.to_string().len());
    assert_eq!((v["ok"].as_bool(), v["more"].as_bool()), (Some(true), Some(true)));
    let n = v["jobs"].as_array().unwrap().len();
    assert!(n > 100 && n < 600, "{n} rows");
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}
