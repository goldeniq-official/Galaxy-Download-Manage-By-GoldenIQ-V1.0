// SPDX-License-Identifier: RPL-1.5
//! v2 audit fixes on the job list: duplicate links, Download Info on a finished job.
use gdm_app::app::{lock, App};

/// the same unfinished link is one job (a second click made a second copy); Download Info on a finished job
/// keeps its file instead of downloading it again; a link added but not started leaves no empty folder
#[tokio::test(flavor = "multi_thread")]
async fn one_job_per_unfinished_link_and_a_finished_job_keeps_its_file() {
    let d = std::env::temp_dir().join(format!("gdm-app-dup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let app = App::open(&d.join("data")).unwrap();
    let dl = d.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    lock(&app.settings).download_dir = dl.display().to_string();
    let url = "http://127.0.0.1:9/setup.zip";
    let a = app.add_and_start(url, None, None, vec![], true, false).unwrap();
    assert!(!dl.join("Compressed").exists(), "the category folder waits for the download to start");
    assert_eq!(app.add_and_start(url, None, None, vec![], true, false).unwrap(), a, "no second job");
    lock(&app.engine.store).conn.execute("UPDATE jobs SET state = 'complete' WHERE id = ?1", [&a]).unwrap();
    let got = app.info_confirm(&a, Some("other.zip".into()), None, false, None).await.unwrap();
    assert_eq!((got.as_str(), app.engine.job(&a).unwrap().name.as_str()), (a.as_str(), "setup.zip"), "finished: kept as it is");
    assert_eq!(app.rows(None).unwrap().len(), 1);
    let b = app.add_and_start(url, None, None, vec![], true, false).unwrap();
    assert_ne!(b, a, "a finished link may be downloaded again");
    let c = app.info_confirm(&b, Some("renamed.zip".into()), None, true, None).await.unwrap();
    assert!(c != b && app.engine.job(&b).is_err() && app.engine.job(&c).unwrap().name == "renamed.zip", "unfinished: renamed");
    assert_eq!(app.rows(None).unwrap().len(), 2);
    drop(app);
    let _ = std::fs::remove_dir_all(&d);
}
