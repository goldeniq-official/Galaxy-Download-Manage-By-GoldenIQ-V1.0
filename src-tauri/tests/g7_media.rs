// SPDX-License-Identifier: RPL-1.5
//! G7 F07 with the REAL components (yt-dlp 2026.10.26, BtbN ffmpeg n8.1 win64-lgpl) when they are present in
//! GDM_MEDIA_BIN (default D:\gdm-media-e2e\bin); otherwise the test says SKIP. Media fixtures are made by
//! that ffmpeg and served by the hostile fixture.
//!  1. HLS page: yt-dlp -J runs through GDM's relay; yt-dlp opens no connection except to the relay (ADR-6,
//!     M-08: netstat sampled while it runs); GDM fetches the segments; ffmpeg remuxes; ffprobe sees both streams.
//!  2. separate video + audio (M-06): GDM downloads both with its engine, ffmpeg muxes local files only, the
//!     result has 1 video + 1 audio stream.
//!  3. DASH (IDM parity): a real .mpd made by ffmpeg (SegmentTemplate, separate video and audio); yt-dlp lists the
//!     fragments, GDM fetches init + segments itself, ffmpeg muxes, ffprobe sees 1 video + 1 audio.
//!  6. a live stream: separate picture and sound that began at different segments, a pause in the middle, then the
//!     user's pause = stop and save; the sound stays where it belongs.
//!  4. HLS that is not MPEG-TS: fragmented MP4 pictures and bare AAC sound (both common today).
use gdm_app::app::{lock, App};
use gdm_app::components::{self, Component, ComponentFile};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn bin() -> Option<PathBuf> {
    let b = PathBuf::from(std::env::var("GDM_MEDIA_BIN").unwrap_or_else(|_| r"D:\gdm-media-e2e\bin".into()));
    ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe"].iter().all(|f| b.join(f).is_file()).then_some(b)
}

fn sha(p: &Path) -> String {
    gdm_core::finalize::sha_handle(&std::fs::File::open(p).unwrap()).unwrap()
}

fn install(data: &Path, b: &Path) {
    for n in ["yt-dlp.exe", "ffmpeg.exe", "ffprobe.exe"] {
        let bytes = std::fs::read(b.join(n)).unwrap();
        let s = sha(&b.join(n));
        let c = Component {
            name: n.into(),
            version: "e2e".into(),
            url: format!("https://e2e/{n}"),
            sha256: s.clone(),
            size: bytes.len() as u64,
            files: vec![ComponentFile { name: n.into(), path: None, sha256: s }],
            platform: None,
        };
        components::install(data, &c, &bytes).unwrap();
    }
}

fn ffmpeg(b: &Path, cwd: &Path, args: &[&str]) {
    let st = std::process::Command::new(b.join("ffmpeg.exe"))
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .current_dir(cwd)
        .status()
        .unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

/// connections owned by yt-dlp.exe whose remote port is not the relay's (sampled every ~100 ms)
fn watch_ytdlp(stop: Arc<AtomicBool>) -> std::thread::JoinHandle<Vec<String>> {
    std::thread::spawn(move || {
        let mut seen = vec![];
        while !stop.load(Ordering::Relaxed) {
            let pids: Vec<String> = String::from_utf8_lossy(
                &std::process::Command::new("tasklist").args(["/FI", "IMAGENAME eq yt-dlp.exe", "/FO", "CSV", "/NH"]).output().unwrap().stdout,
            )
            .lines()
            .filter_map(|l| l.split(',').nth(1).map(|p| p.trim_matches('"').to_string()))
            .filter(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty())
            .collect();
            if !pids.is_empty() {
                let ns =
                    String::from_utf8_lossy(&std::process::Command::new("netstat").args(["-ano", "-p", "tcp"]).output().unwrap().stdout).to_string();
                for l in ns.lines() {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() == 5 && pids.iter().any(|p| p == f[4]) {
                        seen.push(format!("{} -> {} {}", f[1], f[2], f[3]));
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        seen
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn f07_real_components_hls_page_and_dash_pair() {
    let Some(b) = bin() else {
        eprintln!("SKIP: no yt-dlp/ffmpeg/ffprobe in GDM_MEDIA_BIN");
        return;
    };
    let d = std::env::temp_dir().join(format!("gdm-media-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let gen = d.join("gen");
    std::fs::create_dir_all(&gen).unwrap();
    // fixtures made by the real ffmpeg: HLS (muxed TS), a video-only MP4, an audio-only M4A
    ffmpeg(
        &b,
        &gen,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=d=3:s=320x240:r=25",
            "-f",
            "lavfi",
            "-i",
            "sine=d=3",
            "-c:v",
            "mpeg2video",
            "-c:a",
            "aac",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "-hls_list_size",
            "0",
            "-hls_segment_filename",
            "seg%d.ts",
            "v.m3u8",
        ],
    );
    ffmpeg(&b, &gen, &["-f", "lavfi", "-i", "testsrc=d=2:s=320x240:r=25", "-an", "-c:v", "mpeg4", "video.mp4"]);
    ffmpeg(&b, &gen, &["-f", "lavfi", "-i", "sine=d=2", "-vn", "-c:a", "aac", "audio.m4a"]);
    ffmpeg(
        &b,
        &gen,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=d=4:s=320x240:r=25",
            "-f",
            "lavfi",
            "-i",
            "sine=d=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-f",
            "dash",
            "-seg_duration",
            "1",
            "-use_template",
            "1",
            "-use_timeline",
            "0",
            "-init_seg_name",
            "dinit-$RepresentationID$.m4s",
            "-media_seg_name",
            "dseg-$RepresentationID$-$Number%05d$.m4s",
            "d.mpd",
        ],
    );
    // pictures as fragmented MP4 (CMAF), sound as bare AAC segments
    let fmp4 = "-f lavfi -i testsrc=d=3:s=320x240:r=25 -an -c:v mpeg4 -f hls -hls_time 1 -hls_list_size 0 -hls_segment_type fmp4 \
                -hls_fmp4_init_filename finit.mp4 -hls_segment_filename fseg%d.m4s f.m3u8";
    ffmpeg(&b, &gen, &fmp4.split_whitespace().collect::<Vec<_>>());
    let aac = "-f lavfi -i sine=d=3 -c:a aac -f segment -segment_time 1 -segment_format adts -segment_list a.m3u8 aseg%d.aac";
    ffmpeg(&b, &gen, &aac.split_whitespace().collect::<Vec<_>>());
    // whole files, one of each type a page may offer
    for args in [
        "-f lavfi -i testsrc=d=1:s=320x240:r=25 -f lavfi -i sine=d=1 -c:v mpeg4 -c:a aac t.mp4",
        "-f lavfi -i testsrc=d=1:s=320x240:r=25 -f lavfi -i sine=d=1 -c:v mpeg4 -c:a mp2 t.avi",
        "-f lavfi -i sine=d=1 -c:a vorbis -strict -2 -ac 2 t.ogg",
        "-f lavfi -i sine=d=1 -c:a libmp3lame t.mp3",
        "-f lavfi -i sine=d=1 t.flac",
        "-f lavfi -i sine=d=1 t.wav",
        "-f lavfi -i sine=d=1 -c:a libopus t.webm",
        "-f lavfi -i sine=d=1 -c:a aac -f adts t.aac",
    ] {
        ffmpeg(&b, &gen, &args.split_whitespace().collect::<Vec<_>>());
    }
    let fx = gdm_fixture::Fixture::start("127.0.0.1:0").await;
    for e in std::fs::read_dir(&gen).unwrap().flatten() {
        fx.add_blob(&e.file_name().to_string_lossy(), std::fs::read(e.path()).unwrap());
    }
    let a = App::open(&d.join("data")).unwrap();
    lock(&a.settings).download_dir = d.join("dl").display().to_string();
    install(&a.data, &b);

    // 0. W-02: the quality list that opened by itself for a page the browser sent gets no private exemption, so a
    // page on this (loopback) host is refused and never reached
    fx.clear_log();
    assert!(a.media_probe(&fx.url("/static/v.m3u8"), false, false).await.is_err());
    assert_eq!(fx.log().len(), 0, "an unconfirmed private page was reached");

    // 1. HLS page through yt-dlp
    let stop = Arc::new(AtomicBool::new(false));
    let w = watch_ytdlp(stop.clone());
    let page = fx.url("/static/v.m3u8");
    fx.clear_log();
    let probe = a.media_probe(&page, true, false).await;
    let fixture_requests = fx.log().len();
    let relayed = gdm_app::media::LAST_RELAY_SERVED.load(Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    let conns = w.join().unwrap();
    let probe = probe.unwrap();
    assert!(!probe.choices.is_empty(), "{probe:?}");
    let relay_ok = |c: &str| c.split(" -> ").nth(1).is_some_and(|r| r.starts_with("127.0.0.1:"));
    eprintln!("yt-dlp sockets seen: {conns:?}");
    // every yt-dlp socket goes to a loopback port; the fixture is loopback too, so also check the fixture
    // never saw yt-dlp's own User-Agent outside the relay: every request reached it through the relay socket
    assert!(conns.iter().all(|c| relay_ok(c)), "yt-dlp connected elsewhere: {conns:?}");
    // ADR-6 / M-08: every request yt-dlp made reached the site through GDM's relay (one request per relayed
    // connection; a direct request would show up at the fixture without a relay count)
    eprintln!("probe: fixture requests {fixture_requests}, relayed {relayed}");
    assert!(fixture_requests > 0 && fixture_requests == relayed, "fixture {fixture_requests} vs relay {relayed}");
    let pending = lock(&a.media).remove(&probe.token).unwrap();
    let c = pending.choices[0].clone();
    let name = a.media_job(&pending, &c, None).await.unwrap();
    let rows = a.view_rows(lock(&a.engine.store).list(None, 100).unwrap());
    let r = rows.iter().find(|r| r.row.name == name).unwrap();
    assert!(r.row.state == "complete" || r.row.state == "unprotected");
    eprintln!("HLS result: {name} ({} bytes)", r.row.size.unwrap_or(0));

    // 1b. the saved address expired (403): yt-dlp reads the row's page again and the same format id gets its
    //     new address; a format that is gone ends in "media-expired" (the parts stay until the row is removed)
    let expire = |id: &str, format: Option<&str>| {
        let parts = gdm_app::media::parts_of(&a.engine, id).unwrap();
        let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(parts.join("job.json")).unwrap()).unwrap();
        m["parts"][0]["src"] = serde_json::json!({"kind": "segs", "segs": [{"url": fx.url("/status?code=403"), "key": null}]});
        if let Some(f) = format {
            m["parts"][0]["format"] = f.into();
        }
        std::fs::write(parts.join("job.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        parts
    };
    let id = a.media_add(&pending, &c, None).unwrap();
    let parts = expire(&id, None);
    a.media_run(&id, &parts, None, Default::default()).await.unwrap();
    let j = a.engine.job(&id).unwrap();
    assert!(j.state == "complete" || j.state == "unprotected", "refreshed address: {j:?}");
    let id = a.media_add(&pending, &c, None).unwrap();
    let parts = expire(&id, Some("gone"));
    assert_eq!(a.media_run(&id, &parts, None, Default::default()).await.unwrap_err(), gdm_core::Fail::Io("media-expired".into()));
    assert!(parts.join("job.json").is_file());
    a.remove(&id, false).await.unwrap();

    // 2. separate video + audio streams (M-06): engine downloads both, ffmpeg muxes, ffprobe checks
    let json = format!(
        r#"{{"title":"Pair test","formats":[
          {{"format_id":"v1","ext":"mp4","url":"{}","protocol":"https","vcodec":"mp4v.20.9","acodec":"none","height":240,"tbr":300}},
          {{"format_id":"a1","ext":"m4a","url":"{}","protocol":"https","vcodec":"none","acodec":"mp4a.40.2","tbr":128}}]}}"#,
        fx.url("/static/video.mp4"),
        fx.url("/static/audio.m4a")
    );
    let info = gdm_media::parse_info(&json).unwrap();
    let choices = gdm_media::choices(&info);
    let pair = choices.iter().find(|c| c.video_id.is_some() && c.audio_id.is_some()).cloned().expect("a video+audio choice");
    let p = gdm_app::media::Pending { page: fx.url("/static/page.html"), info, choices, lan_ok: true, private: false };
    let name = a.media_job(&p, &pair, None).await.unwrap();
    let out = std::path::PathBuf::from(&lock(&a.settings).download_dir).join("Video").join(&name);
    let probe = std::process::Command::new(b.join("ffprobe.exe"))
        .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let streams = String::from_utf8_lossy(&probe.stdout).to_string();
    let kind = |k: &str| streams.lines().filter(|l| l.split(',').next().is_some_and(|c| c.trim() == k)).count();
    assert_eq!(kind("video"), 1, "{streams}");
    assert_eq!(kind("audio"), 1, "{streams}");
    assert!(name.starts_with("Pair test") && (name.ends_with(".mp4") || name.ends_with(".mkv")), "{name}");

    // 2s. subtitles (IDM parity): the chosen track goes into the file with the container's codec and its language;
    //      fetched first, so a bad one fails before any video is downloaded
    fx.add_blob("k.vtt", "WEBVTT\n\n00:00:00.000 --> 00:00:01.500\nសួស្តី ពិភពលោក\n".as_bytes().to_vec());
    fx.add_blob("e.srt", b"1\n00:00:00,000 --> 00:00:01,500\nHello\n".to_vec());
    fx.add_blob("bad.vtt", b"<html>not found</html>".to_vec());
    let ffprobe = |out: &std::path::Path| {
        let o = std::process::Command::new(b.join("ffprobe.exe"))
            .args(["-v", "error", "-show_entries", "stream=codec_type,codec_name:stream_tags=language", "-of", "csv=p=0"])
            .arg(out)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    let subbed = |vcodec: &str, audio: bool, subs: &str| {
        let ext = if audio { "mp4" } else { "mkv" };
        let a = if audio {
            format!(
                r#",{{"format_id":"a1","ext":"m4a","url":"{}","protocol":"https","vcodec":"none","acodec":"mp4a.40.2","tbr":128}}"#,
                fx.url("/static/audio.m4a")
            )
        } else {
            String::new()
        };
        let json = format!(
            r#"{{"title":"Sub test","formats":[{{"format_id":"v1","ext":"{ext}","url":"{}","protocol":"https","vcodec":"{vcodec}","acodec":"none","height":240,"tbr":300}}{a}],"subtitles":{subs}}}"#,
            fx.url("/static/video.mp4")
        );
        let info = gdm_media::parse_info(&json).unwrap();
        let choices = gdm_media::choices(&info);
        let c = choices.iter().find(|c| c.video_id.is_some()).cloned().unwrap();
        (gdm_app::media::Pending { page: fx.url("/static/page.html"), info, choices, lan_ok: true, private: false }, c)
    };
    let dir = std::path::PathBuf::from(&lock(&a.settings).download_dir).join("Video");
    // mp4 (H.264 label) + AAC + Khmer WebVTT => mov_text, khm
    let (p, c) = subbed("avc1.4d401e", true, &format!(r#"{{"km":[{{"ext":"vtt","url":"{}","name":"ខ្មែរ"}}]}}"#, fx.url("/static/k.vtt")));
    assert_eq!(c.container, "mp4");
    let name = a.media_job(&p, &c, Some(0)).await.unwrap();
    let s = ffprobe(&dir.join(&name));
    assert!(name.ends_with(".mp4") && s.contains("video") && s.contains("audio") && s.contains("mov_text,subtitle,khm"), "{name}: {s}");
    // a page that calls its file mkv + English SRT, and a single part without sound (the optional audio map)
    let (p, c) = subbed("mp4v.20.9", false, &format!(r#"{{"en":[{{"ext":"srt","url":"{}","name":"English"}}]}}"#, fx.url("/static/e.srt")));
    let name = a.media_job(&p, &c, Some(0)).await.unwrap();
    let s = ffprobe(&dir.join(&name));
    assert!(name.ends_with(".mkv") && s.contains("video") && !s.contains("audio") && s.contains("subrip,subtitle,eng"), "{name}: {s}");
    // an error page instead of a subtitle: refused before the video is fetched
    let (p, c) = subbed("avc1.4d401e", true, &format!(r#"{{"km":[{{"ext":"vtt","url":"{}"}}]}}"#, fx.url("/static/bad.vtt")));
    fx.clear_log();
    let e = a.media_job(&p, &c, Some(0)).await.unwrap_err();
    assert!(e.contains("subtitle-bad"), "{e}");
    assert!(!format!("{:?}", fx.log()).contains("video.mp4"), "no video fetched before the subtitle was good");
    // a subtitle index for an audio-only file is refused
    let audio = p.choices.iter().find(|c| c.video_id.is_none()).cloned().unwrap();
    assert_eq!(a.media_add(&p, &audio, Some(0)).unwrap_err(), "bad-sub");

    // 2b. a video row is a job: running() counts it (the updater waits), pause keeps its parts, resume finishes
    //     it and then the parts go; remove deletes them
    let id = a.media_add(&p, &pair, None).unwrap();
    let parts = gdm_app::media::parts_of(&a.engine, &id).unwrap();
    a.start(&id, gdm_core::Unverified::Ask);
    assert_eq!(a.running(), 1);
    a.pause(&id).await;
    assert_eq!(a.engine.job(&id).unwrap().state, "paused");
    assert!(parts.join("job.json").is_file(), "pause keeps the parts");
    a.start(&id, gdm_core::Unverified::Ask);
    let t = std::time::Instant::now();
    while a.is_running(&id) {
        assert!(t.elapsed() < std::time::Duration::from_secs(60), "video job did not finish");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let j = a.engine.job(&id).unwrap();
    assert!(j.state == "complete" || j.state == "unprotected", "{j:?}");
    assert!(!parts.exists(), "a finished video leaves no parts folder");
    let id = a.media_add(&p, &pair, None).unwrap();
    let parts = gdm_app::media::parts_of(&a.engine, &id).unwrap();
    a.remove(&id, false).await.unwrap();
    assert!(!parts.exists() && a.engine.job(&id).is_err(), "remove deletes the row and its parts");

    // 3. DASH: yt-dlp reads the .mpd (through the relay), GDM fetches the fragments, ffmpeg muxes
    let probe = a.media_probe(&fx.url("/static/d.mpd"), true, false).await.unwrap();
    let pending = lock(&a.media).remove(&probe.token).unwrap();
    let dash = pending.info.formats.iter().filter(|f| f.protocol == "http_dash_segments").collect::<Vec<_>>();
    assert!(dash.len() >= 2 && dash.iter().all(|f| f.fragments.len() >= 4), "video + audio with init + segments: {dash:?}");
    let c = pending.choices.iter().find(|c| c.video_id.is_some() && c.audio_id.is_some()).cloned().expect("a DASH video+audio choice");
    let name = a.media_job(&pending, &c, None).await.unwrap();
    let out = std::path::PathBuf::from(&lock(&a.settings).download_dir).join("Video").join(&name);
    let probe = std::process::Command::new(b.join("ffprobe.exe"))
        .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let streams = String::from_utf8_lossy(&probe.stdout).to_string();
    let kind = |k: &str| streams.lines().filter(|l| l.split(',').next().is_some_and(|c| c.trim() == k)).count();
    assert_eq!((kind("video"), kind("audio")), (1, 1), "DASH result {name}: {streams}");
    eprintln!("DASH result: {name}");

    // 4. fragmented MP4 + bare AAC over HLS: forced through the MPEG-TS reader, ffmpeg refused both
    let json = format!(
        r#"{{"title":"Cmaf test","formats":[
          {{"format_id":"v1","ext":"mp4","url":"{}","protocol":"m3u8_native","vcodec":"avc1","acodec":"none","height":240}},
          {{"format_id":"a1","ext":"mp4","url":"{}","protocol":"m3u8_native","vcodec":"none","acodec":"mp4a.40.2"}}]}}"#,
        fx.url("/static/f.m3u8"),
        fx.url("/static/a.m3u8")
    );
    let info = gdm_media::parse_info(&json).unwrap();
    let choices = gdm_media::choices(&info);
    for c in choices.clone() {
        let p =
            gdm_app::media::Pending { page: fx.url("/static/page.html"), info: info.clone(), choices: choices.clone(), lan_ok: true, private: false };
        let name = a.media_job(&p, &c, None).await.unwrap_or_else(|e| panic!("{}: {e}", c.label));
        eprintln!("HLS fMP4 / AAC result: {name}"); // media_job checked the streams with ffprobe (M-06)
    }

    // 4b. a stream picked in the extension's popup: its playlist and every segment are asked for with the page that
    //     plays it and the browser's own User-Agent, and the file is named after the page, not "v"
    let headers =
        |k: &str| -> Vec<Option<String>> { fx.log().iter().map(|q| q.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())).collect() };
    let all = |k: &str, want: &str| {
        let h = headers(k);
        assert!(!h.is_empty() && h.iter().all(|v| v.as_deref() == Some(want)), "{k}: {h:?}");
    };
    let sent = gdm_app::media::Sent {
        cookie: None,
        referrer: Some("http://site.example/watch?v=1".into()),
        title: Some("មេរៀនទី១: Loop".into()),
        ua: Some("Mozilla/5.0 Test".into()),
        private: false,
    };
    gdm_app::media::remember_page(&page, sent);
    fx.clear_log();
    let probe = a.media_probe(&page, true, false).await.unwrap();
    assert_eq!(probe.title, "មេរៀនទី១: Loop");
    let pending = lock(&a.media).remove(&probe.token).unwrap();
    let c = pending.choices[0].clone();
    let name = a.media_job(&pending, &c, None).await.unwrap();
    assert!(name.starts_with("មេរៀនទី១_ Loop."), "{name}");
    all("referer", "http://site.example/");
    all("user-agent", "Mozilla/5.0 Test");
    // later (GDM restarted: what the click sent is gone) the address expired: the row still knows its page
    let id = a.media_add(&pending, &c, None).unwrap();
    gdm_app::media::remember_page(&page, Default::default());
    expire(&id, None);
    fx.clear_log();
    let parts = gdm_app::media::parts_of(&a.engine, &id).unwrap();
    a.start(&id, gdm_core::Unverified::Ask);
    let t = std::time::Instant::now();
    while a.is_running(&id) {
        assert!(t.elapsed() < std::time::Duration::from_secs(60), "refreshed video did not finish");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!parts.exists(), "{:?}", a.engine.job(&id));
    all("referer", "http://site.example/");

    // 5. whole files of other types: each result is really what its name says (an MP4 was saved as .mkv, WebM
    //    sound as .opus, and an AVI failed after it was all downloaded)
    //    the last two: the page calls an MP4 something else, and names a type GDM does not know
    fx.add_blob("t.mkv", std::fs::read(gen.join("t.mp4")).unwrap());
    fx.add_blob("t.unknown", std::fs::read(gen.join("t.mp4")).unwrap());
    let one = |ext: &str, proto: &str, v: &str, au: &str, size: &str| {
        let url = fx.url(&format!("/static/t.{ext}"));
        format!(
            r#"{{"title":"Type {ext}","formats":[{{"format_id":"x","ext":"{ext}","url":"{url}","protocol":"{proto}","vcodec":{v},"acodec":{au}{size}}}]}}"#
        )
    };
    for (json, ext, demux) in [
        (one("mp4", "https", "null", "null", ""), "mp4", "mov"),
        (one("avi", "https", "null", "null", r#","width":320,"height":240"#), "avi", "avi"),
        (one("ogg", "https", "\"none\"", "\"vorbis\"", ""), "ogg", "ogg"),
        (one("mp3", "https", "\"none\"", "\"mp3\"", ""), "mp3", "mp3"),
        (one("flac", "https", "\"none\"", "\"flac\"", ""), "flac", "flac"),
        (one("wav", "https", "\"none\"", "\"pcm_s16le\"", ""), "wav", "wav"),
        (one("webm", "https", "\"none\"", "\"opus\"", ""), "opus", "ogg"),
        (one("aac", "https", "\"none\"", "\"aac\"", ""), "m4a", "mov"),
        (one("mkv", "https", "null", "null", ""), "mkv", "matroska"),
        (one("unknown", "https", "null", "null", ""), "mkv", "matroska"),
    ] {
        let info = gdm_media::parse_info(&json).unwrap();
        let choices = gdm_media::choices(&info);
        assert_eq!(choices.len(), 1, "{json}");
        let c = choices[0].clone();
        let p = gdm_app::media::Pending { page: fx.url("/static/page.html"), info, choices, lan_ok: true, private: false };
        let id = a.media_add(&p, &c, None).unwrap();
        let parts = gdm_app::media::parts_of(&a.engine, &id).unwrap();
        a.start(&id, gdm_core::Unverified::Ask);
        let t = std::time::Instant::now();
        while a.is_running(&id) {
            assert!(t.elapsed() < std::time::Duration::from_secs(60), "{ext}: did not finish");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let j = a.engine.job(&id).unwrap();
        assert!(!parts.exists() && j.name.ends_with(&format!(".{ext}")), "{ext}: {j:?}");
        let out = std::process::Command::new(b.join("ffprobe.exe"))
            .args(["-v", "error", "-show_entries", "format=format_name", "-of", "csv=p=0"])
            .arg(std::path::Path::new(&j.dir).join(&j.name))
            .output()
            .unwrap();
        let is = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(is.contains(demux), "{} is really {is}", j.name);
    }

    // 6. live
    let hls = ["-f", "hls", "-hls_time", "1", "-hls_list_size", "0", "-hls_segment_filename"];
    let src = ["-f", "lavfi", "-i", "testsrc=d=9:s=320x240:r=25", "-f", "lavfi", "-i", "sine=d=9"];
    let v = ["-map", "0:v", "-c:v", "mpeg2video", "-g", "25"];
    ffmpeg(&b, &gen, &[&src[..], &v, &hls, &["lv%d.ts", "lv.m3u8"]].concat());
    ffmpeg(&b, &gen, &[&src[..], &["-map", "1:a", "-c:a", "aac"], &hls, &["la%d.ts", "la.m3u8"]].concat());
    for i in 0..8 {
        for k in ["lv", "la"] {
            fx.add_blob(&format!("{k}{i}.ts"), std::fs::read(gen.join(format!("{k}{i}.ts"))).unwrap());
        }
    }
    let window = |k: &str, r: std::ops::Range<usize>| {
        let segs: String = r.clone().map(|i| format!("#EXTINF:1,\n{k}{i}.ts\n")).collect();
        let t = format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{}\n{segs}", r.start);
        fx.add_blob(&format!("live-{k}.m3u8"), t.into_bytes());
    };
    window("lv", 0..3);
    window("la", 2..3);
    let json = format!(
        r#"{{"title":"On air","is_live":true,"formats":[
          {{"format_id":"v1","ext":"mp4","url":"{}","protocol":"m3u8_native","vcodec":"mpeg2video","acodec":"none","height":240}},
          {{"format_id":"a1","ext":"mp4","url":"{}","protocol":"m3u8_native","vcodec":"none","acodec":"mp4a.40.2"}}]}}"#,
        fx.url("/static/live-lv.m3u8"),
        fx.url("/static/live-la.m3u8")
    );
    let info = gdm_media::parse_info(&json).unwrap();
    let choices = gdm_media::choices(&info);
    let c = choices.iter().find(|c| c.video_id.is_some() && c.audio_id.is_some()).cloned().unwrap();
    let p = gdm_app::media::Pending { page: fx.url("/static/page.html"), info, choices, lan_ok: true, private: false };
    let id = a.media_add(&p, &c, None).unwrap();
    let parts = gdm_app::media::parts_of(&a.engine, &id).unwrap();
    let size = |f: &str| std::fs::metadata(parts.join(f)).map_or(0, |m| m.len());
    let seg = |k: &str, r: std::ops::Range<usize>| r.map(|i| std::fs::metadata(gen.join(format!("{k}{i}.ts"))).unwrap().len()).sum::<u64>();
    let has = |v: usize| size("video.ts") == seg("lv", 0..v) && size("audio.ts") == seg("la", 2..v);
    macro_rules! wait {
        ($what:expr, $ok:expr) => {
            let t = std::time::Instant::now();
            while !$ok {
                assert!(t.elapsed() < std::time::Duration::from_secs(30), "{}: {:?}", $what, a.engine.job(&id));
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        };
    }
    a.start(&id, gdm_core::Unverified::Ask);
    wait!("first window", has(3));
    let l = a.live().into_iter().find(|l| l.id == id).unwrap();
    assert!(l.rec && l.total == 0, "{l:?}");
    a.pause(&id).await; // a queue's stop, or GDM closing
    assert!(parts.exists());
    window("lv", 1..5);
    window("la", 1..5);
    a.start(&id, gdm_core::Unverified::Ask);
    wait!("second window", has(5));
    window("lv", 4..7);
    window("la", 4..7);
    wait!("third window", has(7));
    a.pause_user(&id).await; // [Stop and save]
    wait!("saved", !a.is_running(&id));
    let j = a.engine.job(&id).unwrap();
    assert!(!parts.exists() && (j.state == "complete" || j.state == "unprotected"), "{j:?}");
    let out = std::process::Command::new(b.join("ffprobe.exe"))
        .args(["-v", "error", "-show_entries", "stream=codec_type,start_time,duration", "-of", "csv=p=0"])
        .arg(std::path::Path::new(&j.dir).join(&j.name))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&out.stdout).to_string();
    let at = |k: &str| out.lines().find(|l| l.starts_with(k)).and_then(|l| l.split(',').nth(1)?.trim().parse::<f64>().ok()).unwrap();
    assert!((at("audio") - at("video") - 2.0).abs() < 0.2, "the sound began two segments later: {out}");
    eprintln!("live result {}: {out}", j.name);
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
}

/// Tauri builds a command's future on the main thread, already deep in WebView2's message loop: an unboxed
/// yt-dlp probe (~65 KB of state) overflowed the release build's main stack on [Find video] (0xC00000FD,
/// found 2026-12-15 on the installed build). The command-facing future must stay small.
#[test]
fn media_probe_future_stays_small() {
    let d = std::env::temp_dir().join(format!("gdm-futsize-{}", std::process::id()));
    let a = Arc::new(App::open(&d).unwrap());
    let size = std::mem::size_of_val(&a.media_probe("https://example.com/", true, false));
    // the shared runner of yt-dlp/ffmpeg/ffprobe: every media future that awaits it carries its size
    let run = std::mem::size_of_val(&gdm_app::media::run_component(&d, "x", &[], &d, 1, std::time::Duration::from_secs(1)));
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
    assert!(size <= 4096, "media_probe future is {size} bytes: box the heavy part");
    assert!(run <= 4096, "run_component future is {run} bytes: keep big buffers off it");
}
