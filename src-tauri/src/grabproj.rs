// SPDX-License-Identifier: RPL-1.5
//! Grabber projects (IDM "Grabber projects"): a named grabber keeps its wizard settings, the files it found with
//! their ticks, and the downloads it made, so it can be opened again, explored again or put on a schedule. One JSON
//! file per project in the data folder (`grabber\<id>.json`, written whole then renamed). No password is kept here:
//! a login the user asked GDM to remember is an ordinary site login (Credential Manager).
use crate::app::App;
use gdm_core::grab::{Config, Found};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    #[serde(flatten)]
    pub f: Found,
    /// ticked
    pub on: bool,
    /// the download this file became (Add)
    #[serde(default)]
    pub job: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub cfg: Config,
    /// the folder from the native picker when it was saved (X-01: never a path from the WebView)
    pub dir: PathBuf,
    pub keep: bool,
    pub hide_dup: bool,
    pub start_now: bool,
    pub files: Vec<Item>,
    /// its own queue, once it has a schedule
    pub queue: Option<String>,
    /// what a round of its queue does first: "explore-add" (explore, new files become downloads), "explore-list"
    /// (explore, new files are only listed), "checked" (no exploring: the ticked files)
    pub round: String,
    pub saved: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub start: String,
    pub files: usize,
    pub on: usize,
    pub queue: Option<String>,
    pub round: String,
}

/// held from reading a project to writing it back (the wizard, Add, the schedule, a round, a removed queue): a
/// round that explored for minutes never writes its old copy over newer edits, nor brings a deleted project back
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// "g-<n>": the id names the file, so nothing else may reach the folder
fn valid(id: &str) -> bool {
    id.strip_prefix("g-").is_some_and(|n| !n.is_empty() && n.len() <= 16 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn folder(app: &App) -> PathBuf {
    app.data.join("grabber")
}

fn path(app: &App, id: &str) -> Result<PathBuf, String> {
    valid(id).then(|| folder(app).join(format!("{id}.json"))).ok_or_else(|| "bad-id".into())
}

pub fn load(app: &App, id: &str) -> Result<Project, String> {
    let b = std::fs::read(path(app, id)?).map_err(|_| "no-project".to_string())?;
    let mut p: Project = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
    p.id = id.into();
    Ok(p)
}

pub fn list(app: &App) -> Vec<Summary> {
    let mut v: Vec<Summary> = std::fs::read_dir(folder(app))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_string))
        .filter_map(|id| load(app, &id).ok())
        .map(|p| Summary {
            on: p.files.iter().filter(|i| i.on).count(),
            files: p.files.len(),
            id: p.id,
            name: p.name,
            start: p.cfg.start,
            queue: p.queue,
            round: p.round,
        })
        .collect();
    v.sort_by_key(|s| s.name.to_lowercase());
    v
}

/// writes the whole project (a new id when it has none); never a half-written file
pub fn save(app: &App, p: &mut Project) -> Result<(), String> {
    let dir = folder(app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if p.id.is_empty() {
        let n = (1..).find(|n| !dir.join(format!("g-{n}.json")).exists()).unwrap_or(1);
        p.id = format!("g-{n}");
    }
    if p.round.is_empty() {
        p.round = "explore-add".into();
    }
    p.saved = chrono::Utc::now().timestamp();
    let out = path(app, &p.id)?;
    let tmp = out.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(p).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
}

pub fn delete(app: &App, id: &str) -> Result<(), String> {
    match std::fs::remove_file(path(app, id)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// a new exploration's files merged into the project's: a file found again keeps its tick and its download; a
/// new one is ticked when `tick_new`; a file not found this time stays (its download and file are kept)
pub fn merge(p: &mut Project, found: Vec<Found>, tick_new: bool) -> Vec<usize> {
    let at: std::collections::HashMap<String, usize> = p.files.iter().enumerate().map(|(i, x)| (x.f.url.clone(), i)).collect();
    let mut new = vec![];
    for f in found {
        match at.get(&f.url) {
            Some(&i) => {
                let old = &mut p.files[i];
                old.f = Found { size: f.size.or(old.f.size), ..f };
            }
            None => {
                new.push(p.files.len());
                p.files.push(Item { f, on: tick_new, job: None });
            }
        }
    }
    new
}

/// the project whose queue this is
pub fn owner(app: &App, queue: &str) -> Option<String> {
    list(app).into_iter().find(|s| s.queue.as_deref() == Some(queue)).map(|s| s.id)
}

/// a removed queue is no project's any more: a new queue may get the same id ("q-<n>") and must not start rounds
pub fn forget_queues(app: &App, queues: &[String]) {
    let _g = lock();
    for s in list(app) {
        if s.queue.as_ref().is_some_and(|q| !queues.contains(q)) {
            if let Ok(mut p) = load(app, &s.id) {
                p.queue = None;
                let _ = save(app, &mut p);
            }
        }
    }
}

impl App {
    /// the files as downloads: in one folder, in the site's folders under it (`keep`), or by Smart Folder (`place`:
    /// "auto" = the one each file belongs to, else that one's id; one deleted meanwhile counts as "auto")
    pub fn grab_jobs(
        &self,
        files: &[Found],
        dir: &std::path::Path,
        keep: bool,
        place: &str,
        replace: bool,
        host: Option<&str>,
    ) -> Result<(Vec<gdm_core::NewJob>, Vec<gdm_core::fsx::Dir>), String> {
        let (mut jobs, held) = if place.is_empty() {
            gdm_core::grab::jobs(files, dir, keep, host).map_err(|e| e.code())?
        } else {
            let one = crate::app::lock(&self.settings).categories.iter().find(|c| c.id == place).cloned();
            let mut jobs = Vec::with_capacity(files.len());
            let mut made = std::collections::HashSet::new();
            for f in files {
                let to = self.category_dir(&one.clone().unwrap_or_else(|| self.category_for_url(&f.name, &f.url)));
                if made.insert(to.clone()) {
                    std::fs::create_dir_all(&to).map_err(|e| format!("dir: {e}"))?;
                }
                // the folder is opened (no junction, N-03) here and again by add_many
                jobs.extend(gdm_core::grab::jobs(std::slice::from_ref(f), &to, false, host).map_err(|e| e.code())?.0);
            }
            (jobs, vec![])
        };
        for j in &mut jobs {
            j.replace = replace;
        }
        Ok((jobs, held))
    }

    /// a round of a project's queue (IDM grabber schedule / synchronisation): explore the site with the saved
    /// settings and its saved site login, merge what is found (new files ticked for "explore-add", listed only for
    /// "explore-list"), then every ticked file without a download becomes one in this queue ("explore-list": none).
    /// A round that cannot explore (the grabber is busy, the site or its login fails) still downloads the ticked
    /// files and says so. The queue waits meanwhile (`preparing`); a stop or a new round ends this one's say.
    pub async fn grab_round(self: &std::sync::Arc<Self>, qid: &str, pid: &str, gen: u64) {
        let r = self.grab_round_inner(qid, pid, gen).await;
        if r.is_err() {
            self.push_toast("info", qid, "grab-round-failed");
        }
        let mut qs = crate::app::lock(&self.qstate);
        if let Some(s) = qs.get_mut(qid).filter(|s| s.gen == gen) {
            s.preparing = false;
        }
        drop(qs);
        self.bump();
    }

    /// this round still has the queue's say: not stopped, no newer start
    fn round_live(&self, qid: &str, gen: u64) -> bool {
        crate::app::lock(&self.qstate).get(qid).is_some_and(|s| s.gen == gen && s.preparing)
    }

    async fn grab_round_inner(self: &std::sync::Arc<Self>, qid: &str, pid: &str, gen: u64) -> Result<(), String> {
        let first = load(self, pid)?;
        let mut found = None;
        let mut pages = vec![];
        let mut explored = Ok(());
        if first.round != "checked" && self.round_live(qid, gen) {
            let mut cfg = first.cfg.clone();
            cfg.typed = true; // the user typed this start page when making the project
            match crate::grab_login(self, &cfg.start, None, None) {
                Ok((c, path)) => {
                    cfg.creds = c;
                    cfg.creds_path = path;
                    match crate::grab_crawl(cfg).await {
                        Ok(rep) if rep.stop == "cancel" => return Ok(()), // the queue was stopped
                        Ok(mut rep) => {
                            pages = std::mem::take(&mut rep.saved);
                            found = Some(rep.files);
                        }
                        Err(e) => explored = Err(e),
                    }
                }
                Err(e) => explored = Err(e),
            }
        }
        // what the round found goes into the project as it is now (edited, scheduled again or deleted meanwhile)
        let _g = lock();
        let Ok(mut p) = load(self, pid) else { return Ok(()) };
        if !self.round_live(qid, gen) || p.queue.as_deref() != Some(qid) {
            return Ok(());
        }
        if let Some(f) = found {
            let tick = p.round == "explore-add";
            merge(&mut p, f, tick);
        }
        if p.round != "explore-list" {
            let live = |j: &Option<String>| j.as_deref().is_some_and(|j| self.engine.job(j).is_ok());
            let todo: Vec<Found> = p.files.iter().filter(|i| i.on && !live(&i.job)).map(|i| i.f.clone()).collect();
            if !todo.is_empty() {
                let host = url::Url::parse(&p.cfg.start).ok().and_then(|u| u.host_str().map(str::to_string));
                let (jobs, held) = self.grab_jobs(&todo, &p.dir, p.keep, &p.cfg.place, p.cfg.replace, host.as_deref())?;
                let ids = self.engine.add_many(jobs, true).map_err(|e| e.code())?;
                drop(held);
                self.queue_put(&ids, Some(qid))?;
                let made: std::collections::HashMap<&str, &String> = todo.iter().map(|f| f.url.as_str()).zip(&ids).collect();
                for i in p.files.iter_mut() {
                    if let Some(j) = made.get(i.f.url.as_str()) {
                        i.job = Some((*j).clone());
                    }
                }
            }
        }
        save(self, &mut p)?;
        // the offline copy: new pages are saved again; else the new downloads join the pages already saved
        let linked: Vec<(String, String)> = p.files.iter().filter_map(|i| Some((i.f.url.clone(), i.job.clone()?))).collect();
        if pages.is_empty() {
            crate::offline::add_files(self, pid, linked);
        } else {
            let (app, pid, dir) = (self.clone(), pid.to_string(), p.dir.clone());
            let (gen, busy) = (crate::offline::ticket(), crate::offline::hold());
            std::thread::spawn(move || {
                let _b = busy;
                crate::offline::keep(&app, &pid, gen, &dir, pages, linked)
            });
        }
        explored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(u: &str) -> Found {
        Found { url: u.into(), referrer: "r".into(), name: u.rsplit('/').next().unwrap().into(), size: None, dup: false }
    }

    #[test]
    fn ids_never_name_another_file() {
        for bad in ["", "g-", "g-..", "g-1/../x", "x-1", "g-1a", "g-12345678901234567"] {
            assert!(!valid(bad), "{bad}");
        }
        assert!(valid("g-1") && valid("g-42"));
    }

    /// IDM: by category, or over the files already there
    #[tokio::test(flavor = "multi_thread")]
    async fn files_go_to_their_smart_folders_and_replace_only_when_asked() {
        let d = std::env::temp_dir().join(format!("gdm-grab-jobs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        #[cfg(unix)] // the engine keeps a folder's real path: macOS's /var is a link to /private/var
        let d = d.canonicalize().unwrap();
        let app = App::open(&d.join("data")).unwrap();
        let base = d.join("dl");
        crate::app::lock(&app.settings).download_dir = base.display().to_string();
        let one = d.join("one");
        std::fs::create_dir_all(&one).unwrap();
        let files = [found("https://e.com/x/a.mp3"), found("https://e.com/b.zip")];
        let of = |place: &str| app.grab_jobs(&files, &one, false, place, false, None).unwrap().0.into_iter().map(|j| j.dir).collect::<Vec<_>>();
        assert_eq!(of(""), [one.clone(), one.clone()]);
        let auto = of("auto");
        let want: Vec<_> = files.iter().map(|f| app.category_dir(&app.category_for_url(&f.name, &f.url))).collect();
        assert_eq!(auto, want);
        assert_ne!(auto[0], auto[1], "music and archives are two folders");
        let zip = app.category_for_url("b.zip", "https://e.com/b.zip").id;
        assert_eq!(of(&zip), [auto[1].clone(), auto[1].clone()]);

        std::fs::write(one.join("b.zip"), b"old").unwrap();
        let replaces = |replace: bool| {
            let (jobs, held) = app.grab_jobs(&files, &one, false, "", replace, None).unwrap();
            let ids = app.engine.add_many(jobs, true).unwrap();
            drop(held);
            ids.iter().map(|i| app.engine.job(i).unwrap().replaces.is_some()).collect::<Vec<_>>()
        };
        assert_eq!(replaces(false), [false, false]);
        assert_eq!(replaces(true), [false, true], "only where a file is there now");
        drop(app);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn exploring_again_keeps_ticks_and_downloads_and_adds_new_files() {
        let mut p = Project {
            files: vec![
                Item { f: found("https://e.com/a.zip"), on: false, job: None },
                Item { f: found("https://e.com/b.zip"), on: true, job: Some("j1".into()) },
            ],
            ..Default::default()
        };
        let new = merge(&mut p, vec![found("https://e.com/b.zip"), found("https://e.com/c.zip")], true);
        assert_eq!(new, [2]);
        assert_eq!(p.files.len(), 3, "a.zip, not found this time, is kept");
        assert!(!p.files[0].on, "the user's untick stays");
        assert_eq!(p.files[1].job.as_deref(), Some("j1"), "its download stays");
        assert!(p.files[2].on && p.files[2].job.is_none());
        let new = merge(&mut p, vec![found("https://e.com/d.zip")], false);
        assert!(!p.files[new[0]].on, "explore-list: a new file is listed unticked");
    }
}
