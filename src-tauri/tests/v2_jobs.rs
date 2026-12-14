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
    assert_eq!(lock(&app.engine.store).list(None, 100).unwrap().len(), 1);
    let b = app.add_and_start(url, None, None, vec![], true, false).unwrap();
    assert_ne!(b, a, "a finished link may be downloaded again");
    let c = app.info_confirm(&b, Some("renamed.zip".into()), None, true, None).await.unwrap();
    assert!(c != b && app.engine.job(&b).is_err() && app.engine.job(&c).unwrap().name == "renamed.zip", "unfinished: renamed");
    assert_eq!(lock(&app.engine.store).list(None, 100).unwrap().len(), 2);
    drop(app);
    let _ = std::fs::remove_dir_all(&d);
}

/// Smart Folders (contract §5): the capture's default is the auto pick (site first), confirming it keeps the job;
/// "Always put .x in <folder>" saves the move first, and the job still goes to that folder
#[tokio::test(flavor = "multi_thread")]
async fn smart_folder_default_and_learned_type() {
    let d = std::env::temp_dir().join(format!("gdm-app-sf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let app = App::open(&d.join("data")).unwrap();
    let dl = d.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    lock(&app.settings).download_dir = dl.display().to_string();
    let mut cats = lock(&app.settings).categories.clone();
    cats.iter_mut().find(|c| c.id == "video").unwrap().sites = vec!["127.0.0.1".into()];
    *lock(&app.settings) = app.merge_settings(serde_json::json!({ "categories": cats })).unwrap();
    let a = app.add_and_start("http://127.0.0.1:9/notes.zip", None, None, vec![], true, false).unwrap();
    let row = |id: &str| app.view_rows(lock(&app.engine.store).list(None, 100).unwrap()).into_iter().find(|r| r.row.id == id).unwrap();
    assert_eq!(row(&a).category, "video", "the site decides first, and the list says so");
    assert_eq!(app.info_confirm(&a, None, Some("video".into()), true, None).await.unwrap(), a, "the auto pick: same job");
    // learn: .pdf moves to Music, then the capture is confirmed with Music
    let b = app.add_and_start("http://localhost:9/book.pdf", None, None, vec![], true, false).unwrap();
    assert_eq!(row(&b).category, "documents");
    let mut cats = lock(&app.settings).categories.clone();
    cats.iter_mut().find(|c| c.id == "documents").unwrap().exts.retain(|e| e != "pdf");
    cats.iter_mut().find(|c| c.id == "music").unwrap().exts.push("pdf".into());
    *lock(&app.settings) = app.merge_settings(serde_json::json!({ "categories": cats })).unwrap();
    let c = app.info_confirm(&b, None, Some("music".into()), true, None).await.unwrap();
    assert_ne!(c, b, "the job moved even though its type now belongs to Music");
    // the engine keeps the real path (fsx: macOS /var/folders is /private/var/folders), as g9_grabber compares
    let dir = app.engine.job(&c).unwrap().dir;
    assert_eq!(
        (std::fs::canonicalize(dir.parent().unwrap()).unwrap(), dir.file_name().unwrap()),
        (std::fs::canonicalize(&dl).unwrap(), "Music".as_ref())
    );
    drop(app);
    let _ = std::fs::remove_dir_all(&d);
}
