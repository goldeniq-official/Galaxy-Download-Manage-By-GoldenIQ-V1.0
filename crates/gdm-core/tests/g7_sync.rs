// SPDX-License-Identifier: RPL-1.5
//! G7 F08: sync queue conditional checks (Q-05) and queue order/claims in the store.
mod common;
use common::*;
use gdm_core::Unverified;

#[tokio::test(flavor = "multi_thread")]
async fn q05_sync_304_reads_nothing_and_changed_replaces_only_own_file() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let t = engine("sync", quick());
    let url = fx.url("/file?size=300000&seed=7");
    let (id, r) = t.get(&url).await;
    let o = r.unwrap();
    assert_eq!(o.name, "file");
    fx.clear_log();
    // unchanged: 304, the request carried If-None-Match and Range 0-0, the job stays complete
    assert!(!t.engine.sync_check(&id).await.unwrap());
    let log = fx.log();
    assert_eq!(log.len(), 1);
    let h = &log[0].headers;
    assert!(h.iter().any(|(k, v)| k == "if-none-match" && v == "\"s7-300000\""), "{h:?}");
    assert!(h.iter().any(|(k, v)| k == "range" && v == "bytes=0-0"));
    assert_eq!(t.engine.job(&id).unwrap().state, "complete");

    // the server's file changed (our recorded validator no longer matches): changed => re-download in place
    // the old file's published hash must not be checked against the new file (it would fail HashMismatch forever)
    t.engine.store.lock().unwrap().conn.execute("UPDATE jobs SET validator = '\"old\"', sha256_expected = 'old-hash' WHERE id = ?1", [&id]).unwrap();
    assert!(t.engine.sync_check(&id).await.unwrap());
    assert_eq!(t.engine.job(&id).unwrap().state, "queued");
    assert_eq!(t.engine.job(&id).unwrap().sha256_expected, None);
    let o2 = t.engine.run(&id, Unverified::Ask, None).await.unwrap();
    assert_eq!(o2.name, "file", "replaced its own published file, no counter name");
    assert_eq!(t.files(), vec!["file".to_string()]);
    assert_eq!(sha_file(&t.dl.join("file")), gdm_fixture::expected_sha256(7, 300000));

    // someone else's file took the name: a sync re-download never overwrites it (counter name instead)
    std::fs::remove_file(t.dl.join("file")).unwrap();
    std::fs::write(t.dl.join("file"), b"the user's own file").unwrap();
    t.engine.store.lock().unwrap().conn.execute("UPDATE jobs SET validator = '\"old\"' WHERE id = ?1", [&id]).unwrap();
    assert!(t.engine.sync_check(&id).await.unwrap());
    let o3 = t.engine.run(&id, Unverified::Ask, None).await.unwrap();
    assert_ne!(o3.name, "file");
    assert_eq!(std::fs::read(t.dl.join("file")).unwrap(), b"the user's own file");
}

/// the grabber's "replace files already there": the file there when it was added goes, whoever made it; a file that
/// took the name meanwhile stays
#[tokio::test(flavor = "multi_thread")]
async fn replace_takes_the_place_of_the_very_file_that_was_there() {
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let t = engine("replace", quick());
    let (_, r) = t.get(&fx.url("/file?size=300000&seed=7")).await; // GDM's own finished download holds the name
    assert_eq!(r.unwrap().name, "file");
    std::fs::write(t.dl.join("other"), b"the user's").unwrap();
    // the name cannot be given (a kept .part): the finished download keeps its hold on it
    std::fs::write(t.dl.join("file.part"), b"kept").unwrap();
    let id = t.engine.add(gdm_core::NewJob { name: Some("file".into()), replace: true, ..t.job("http://127.0.0.1:9/file") }).unwrap();
    assert_eq!(t.engine.job(&id).unwrap().name, "file (1)");
    let held =
        || t.engine.store.lock().unwrap().conn.query_row("SELECT COUNT(*) FROM names WHERE name_key = 'file'", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(held(), 1);
    std::fs::remove_file(t.dl.join("file.part")).unwrap();
    let add = |url: String, name: &str| t.engine.add(gdm_core::NewJob { name: Some(name.into()), replace: true, ..t.job(&url) }).unwrap();
    for name in ["file", "other"] {
        let id = add(fx.url("/file?size=200000&seed=9"), name);
        assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap().name, name);
        assert_eq!(sha_file(&t.dl.join(name)), gdm_fixture::expected_sha256(9, 200000));
    }
    assert!(!std::fs::read_dir(&t.dl).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".gdm-old")), "nothing is left beside");
    // the power went after the old file was taken aside: the next try uses the name and clears it
    let id = add(fx.url("/file?size=200000&seed=7"), "other");
    std::fs::rename(t.dl.join("other"), t.dl.join("other.gdm-old")).unwrap();
    assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap().name, "other");
    assert!(!t.dl.join("other.gdm-old").exists());
    // a file beside that has a second name is not taken for the one put aside
    let id = add(fx.url("/file?size=200000&seed=9"), "other");
    let old = t.dl.join("other.gdm-old");
    std::fs::rename(t.dl.join("other"), &old).unwrap();
    std::fs::hard_link(&old, t.dl.join("keep")).unwrap();
    assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap().name, "other");
    assert!(old.exists());
    std::fs::remove_file(&old).unwrap();
    std::fs::remove_file(t.dl.join("keep")).unwrap();
    // the power went when the new file had its name already: only the very file put aside goes (reconcile)
    let home = gdm_core::fsx::Dir::open(&t.dl).unwrap();
    std::fs::write(&old, b"old").unwrap();
    let id_of = |p: &std::path::Path| {
        let i = gdm_core::fsx::file_id(&std::fs::File::open(p).unwrap()).unwrap();
        format!("{:08x}:{:016x}", i.0, i.1)
    };
    gdm_core::finalize::leftover(&home, "other", &id_of(&t.dl.join("other")));
    assert!(old.exists());
    gdm_core::finalize::leftover(&home, "other", &id_of(&old));
    assert!(!old.exists() && t.dl.join("other").exists());
    // the old file is in use: it stays, the new one gets another name
    let id = add(fx.url("/file?size=200000&seed=9"), "file");
    let held = std::fs::OpenOptions::new().write(true).open(t.dl.join("file")).unwrap();
    let got = t.engine.run(&id, Unverified::Ask, None).await.unwrap().name;
    #[cfg(windows)]
    assert_eq!((got.as_str(), sha_file(&t.dl.join("file"))), ("file (1)", gdm_fixture::expected_sha256(9, 200000)));
    let _ = got;
    drop(held);
    let id = add(fx.url("/file?size=200000&seed=9"), "other");
    std::fs::remove_file(t.dl.join("other")).unwrap();
    std::fs::write(t.dl.join("other"), b"a new one of the user's").unwrap();
    assert_eq!(t.engine.run(&id, Unverified::Ask, None).await.unwrap().name, "other (1)");
    assert_eq!(std::fs::read(t.dl.join("other")).unwrap(), b"a new one of the user's");
}

#[test]
fn queue_order_retry_and_claims() {
    let t = engine("qorder", quick());
    let ids: Vec<String> = (0..3).map(|i| t.engine.add(t.job(&format!("http://127.0.0.1:9/f{i}.bin"))).unwrap()).collect();
    let mut st = t.engine.store.lock().unwrap();
    st.set_queue(&ids, Some("main")).unwrap();
    assert_eq!(st.queue_jobs("main").unwrap(), ids);
    assert_eq!(st.requeue_failed(&ids[0]).unwrap(), 1);
    assert_eq!(st.queue_jobs("main").unwrap(), vec![ids[1].clone(), ids[2].clone(), ids[0].clone()], "a failed file goes to the end");
    st.set_queue(&ids[1..2], None).unwrap();
    assert_eq!(st.queue_jobs("main").unwrap().len(), 2);
    assert!(st.claim("main", "2026-11-10").unwrap());
    assert!(!st.claim("main", "2026-11-10").unwrap(), "Q-03: one occurrence starts once");
    assert_eq!(st.last_claim("main").unwrap().as_deref(), Some("2026-11-10"));
}
