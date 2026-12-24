// SPDX-License-Identifier: RPL-1.5
//! A pasted / imported link is named by the server's first response (Content-Disposition, else an extension
//! from Content-Type), with N-04 counters; a name the user gave is never replaced.
mod common;
use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// answers every request with 200, `headers` and a 1000-byte body
async fn serve(headers: &'static str) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut b = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&b[..n]),
                    }
                }
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n{headers}\r\n");
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&[7u8; 1000]).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn disposition_names_the_file_with_counter() {
    let t = engine("cdname", quick());
    let base = serve(
        "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*=UTF-8''%E1%9E%AF%E1%9E%80%E1%9E%9F%E1%9E%B6%E1%9E%9A.pdf\r\n",
    )
    .await;
    std::fs::write(t.dl.join("ឯកសារ.pdf"), b"older").unwrap();
    let (_, r) = t.get(&format!("{base}/download.php?id=1")).await;
    assert_eq!(r.unwrap().name, "ឯកសារ (1).pdf");
    assert_eq!(t.files(), ["ឯកសារ (1).pdf", "ឯកសារ.pdf"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn content_type_adds_a_missing_extension_only() {
    let t = engine("mimename", quick());
    let base = serve("Content-Type: application/zip\r\n").await;
    let (_, r) = t.get(&format!("{base}/uc?id=2")).await;
    assert_eq!(r.unwrap().name, "uc.zip");
    let id = t.engine.add(gdm_core::NewJob { name: Some("mine".into()), ..t.job(&format!("{base}/uc?id=3")) }).unwrap();
    assert_eq!(t.engine.run(&id, gdm_core::Unverified::Ask, None).await.unwrap().name, "mine", "the user's name is kept");
}

/// the server names it in other letter case: that is the job's own name (its own .part is not another file),
/// so no "(1)" (aka.ms "vc_redist.x64.exe" -> Microsoft's "VC_redist.x64.exe")
#[tokio::test(flavor = "multi_thread")]
async fn a_name_in_other_case_is_the_jobs_own() {
    let t = engine("casename", quick());
    let base = serve("Content-Disposition: attachment; filename=VC_redist.x64.exe\r\n").await;
    let (_, r) = t.get(&format!("{base}/vc_redist.x64.exe")).await;
    assert_eq!(r.unwrap().name, "VC_redist.x64.exe");
    assert_eq!(t.files(), ["VC_redist.x64.exe"]);
}

/// no Content-Disposition: an address that says nothing of the file (sourceforge's ".../download") is named by
/// the address its redirects ended at, as a browser does
#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_names_a_file_the_address_did_not() {
    let t = engine("redirname", quick());
    let f = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    let to = f.url("/p/1000/3/0/7z2409-x64.exe");
    let (_, r) = t.get(&f.url(&format!("/redirect?to={}", gdm_fixture::pct_encode(&to)))).await;
    assert_eq!(r.unwrap().name, "7z2409-x64.exe");
}
