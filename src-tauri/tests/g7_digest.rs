// SPDX-License-Identifier: RPL-1.5
//! G7 Auth row: a site login on a server that wants Digest (RFC 7616). Basic first gets 401; GDM reads the
//! challenge, switches the job to Digest and finishes; every request carries its own nonce count.
use gdm_app::app::{lock, App};
use std::time::Duration;

/// every test saves the login "l-1" in the one credential store
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread")]
async fn digest_site_login_after_401() {
    let _one = ONE.lock().await;
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-dig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let l = a.login_set(&fx.url("/"), "alice", "wonderland").unwrap();
    let size = 6u64 << 20;
    let id = a.add_and_start(&fx.url(&format!("/digest?size={size}&seed=91&trate=4000000")), Some("d.bin".into()), None, vec![], true, true).unwrap();
    for _ in 0..300 {
        if a.engine.job(&id).unwrap().state == "complete" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let j = a.engine.job(&id).unwrap();
    assert_eq!(j.state, "complete", "{:?}", j.error_code);
    assert_eq!(j.sha256.as_deref(), Some(gdm_fixture::expected_sha256(91, size).as_str()));
    let auths: Vec<String> = fx.log().iter().filter_map(|r| r.headers.iter().find(|(k, _)| k == "authorization").map(|(_, v)| v.clone())).collect();
    assert!(auths.iter().any(|v| v.starts_with("Basic ")), "Basic tried first");
    let ncs: Vec<&str> =
        auths.iter().filter(|v| v.starts_with("Digest ")).filter_map(|v| v.split("nc=").nth(1)).map(|s| s.split(',').next().unwrap_or("")).collect();
    assert!(ncs.len() >= 2, "Digest requests: {ncs:?}");
    let mut uniq = ncs.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), ncs.len(), "every request has its own nonce count: {ncs:?}");
    gdm_app::creds::delete(&l.id);
    let _ = std::fs::remove_dir_all(d);
}

/// the login is signed for one address: a server that sends /get on to /digest gets it signed anew
#[tokio::test(flavor = "multi_thread")]
async fn digest_login_after_a_redirect_inside_the_site() {
    let _one = ONE.lock().await;
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-dig3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let l = a.login_set(&fx.url("/"), "alice", "wonderland").unwrap();
    let id = a.add_and_start(&fx.url("/redirect?to=%2Fdigest%3Fsize%3D3000000%26seed%3D94"), Some("r.bin".into()), None, vec![], true, true).unwrap();
    assert!(ends(&a, &id, "complete").await, "{:?}", a.engine.job(&id).unwrap().error_code);
    assert_eq!(a.engine.job(&id).unwrap().sha256.as_deref(), Some(gdm_fixture::expected_sha256(94, 3_000_000).as_str()));
    gdm_app::creds::delete(&l.id);
    let _ = std::fs::remove_dir_all(d);
}

async fn ends(a: &std::sync::Arc<App>, id: &str, state: &str) -> bool {
    for _ in 0..300 {
        if a.engine.job(id).unwrap().state == state && !a.is_running(id) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// a server whose nonce stops being good in mid-download: every new 401 after more progress gets a new answer
#[tokio::test(flavor = "multi_thread")]
async fn digest_goes_on_when_the_nonce_expires() {
    let _one = ONE.lock().await;
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-dig2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let l = a.login_set(&fx.url("/"), "alice", "wonderland").unwrap();
    let size = 24u64 << 20;
    let id = a
        .add_and_start(&fx.url(&format!("/digest?size={size}&seed=92&trate=8000000&life=5")), Some("n.bin".into()), None, vec![], true, true)
        .unwrap();
    let ok = ends(&a, &id, "complete").await;
    gdm_app::creds::delete(&l.id);
    let j = a.engine.job(&id).unwrap();
    assert!(ok, "{} {:?} at {}", j.state, j.error_code, j.done);
    assert_eq!(j.sha256.as_deref(), Some(gdm_fixture::expected_sha256(92, size).as_str()));
    let _ = std::fs::remove_dir_all(d);
}

/// a wrong login is said (also where the server has no Digest), and the corrected one works without a restart
#[tokio::test(flavor = "multi_thread")]
async fn a_corrected_login_is_used_at_the_next_start() {
    let _one = ONE.lock().await;
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let d = std::env::temp_dir().join(format!("gdm-dig3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    let l = a.login_set(&fx.url("/"), "bob", "wrong").unwrap();
    let toasts = |id: &str| a.toasts_after(0).iter().filter(|t| t.id == id && t.kind == "error").count();
    let basic = a.add_and_start(&fx.url("/status?code=401"), Some("b.bin".into()), None, vec![], true, true).unwrap();
    let dig = a.add_and_start(&fx.url("/digest?size=1000000&seed=93"), Some("c.bin".into()), None, vec![], true, true).unwrap();
    for _ in 0..100 {
        if toasts(&basic) > 0 && toasts(&dig) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let said = (toasts(&basic), toasts(&dig));
    let l2 = a.login_set(&fx.url("/"), "alice", "wonderland").unwrap();
    a.start(&dig, gdm_core::Unverified::Ask);
    let ok = ends(&a, &dig, "complete").await;
    gdm_app::creds::delete(&l.id);
    gdm_app::creds::delete(&l2.id);
    assert_eq!(said, (1, 1), "each stopped download is said once");
    assert!(ok, "{:?}", a.engine.job(&dig).unwrap().error_code);
    let _ = std::fs::remove_dir_all(d);
}
