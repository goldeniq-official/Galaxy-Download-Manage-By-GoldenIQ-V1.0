// SPDX-License-Identifier: RPL-1.5
//! The app's side of a 1M-row list (docs/v2/scale.md): start to first page, tick, counts. Ignored; needs the
//! database the gdm-core scale test made: `GDM_SCALE_DIR=D:/gdm-scale cargo test --release -p galaxy-download-manager
//! --test scale_app -- --ignored --nocapture`
use gdm_app::app::{App, Sel};
use gdm_core::store::ListQ;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn med(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[ignore]
fn scale_app_1m() {
    let root = PathBuf::from(std::env::var("GDM_SCALE_DIR").unwrap_or_else(|_| "D:/gdm-scale".into()));
    let data = root.join("app");
    std::fs::create_dir_all(&data).unwrap();
    if !data.join("gdm.db").exists() {
        std::fs::copy(root.join("work-v6").join("gdm.db"), data.join("gdm.db")).expect("run gdm-core scale_1m first");
    }
    // the first open moves rows to the app's own smart folders (its defaults differ from the core test's table):
    // let that finish before timing starts
    {
        let app = App::open(&data).unwrap();
        while app.fill_cats(usize::MAX).is_err() {
            std::thread::sleep(Duration::from_millis(500));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let mut start = vec![];
    for _ in 0..5 {
        let t = Instant::now();
        let app = App::open(&data).unwrap();
        let lq = ListQ { view: "all".into(), ..Default::default() };
        let rows = app.with_ui(|s| s.page(&lq, 0, 200)).unwrap();
        let n = app.count(&lq).unwrap();
        let v = app.view_rows(rows);
        start.push(t.elapsed());
        assert_eq!(v.len(), 200);
        assert!(n > 900_000);
        drop(app);
    }
    println!("App::open + first page (200 rows) + count: median {:?}", med(start));
    let app = App::open(&data).unwrap();
    // the five apps above each started their own background fill (one app runs one at a time); wait them out
    while app.fill_cats(usize::MAX).is_err() {
        std::thread::sleep(Duration::from_millis(500));
    }
    let ids: Vec<String> = app.with_ui(|s| s.page(&ListQ::default(), 0, 4)).unwrap().into_iter().map(|r| r.id).collect();
    let tick = med((0..20)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box((app.live(), app.rows_by_id(&ids).unwrap()));
            t.elapsed()
        })
        .collect());
    println!("tick work (live + 4 pending rows): {tick:?}");
    let counts = med((0..5)
        .map(|_| {
            app.bump();
            let t = Instant::now();
            app.counts().unwrap();
            t.elapsed()
        })
        .collect());
    println!("sidebar counts after a change: {counts:?}");
    let t = Instant::now();
    let all = app.sel_ids(&Sel::All { lq: ListQ { view: "done".into(), ..Default::default() }, except: vec![] }).unwrap().len();
    println!("Ctrl+A on Finished resolves {all} ids in {:?}", t.elapsed());
    assert!(tick < Duration::from_millis(5), "tick {tick:?}");
}
