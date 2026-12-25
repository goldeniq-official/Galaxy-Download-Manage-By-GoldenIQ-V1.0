// SPDX-License-Identifier: RPL-1.5
// Site grabber (F09, IDM "Run site grabber"): the 4-step wizard (start page, save, explore, file types),
// then the found files with check boxes. The folder comes from the native picker only (X-01); the login
// is sent as Basic to the start page's own origin only (W-01). Nothing found is fetched until "Add".
import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { api, errText, type GrabConfig, type GrabFound, type GrabProgress, type GrabReport } from "./api";
import { useStore } from "./store";
import { Icon, Modal } from "./ui";
import { catName } from "./App";
import { Spinner } from "./Dialogs";
import { bytes } from "./status";

const close = () => useStore.getState().setDlg(null);

/** IDM templates: all files, images, video, audio + documents and archives */
export const TEMPLATES: Record<string, string> = {
  all: "*",
  images: "*.jpg, *.jpeg, *.png, *.gif, *.webp, *.bmp, *.svg",
  video: "*.mp4, *.mkv, *.webm, *.avi, *.mov, *.wmv, *.flv, *.m4v",
  audio: "*.mp3, *.m4a, *.aac, *.flac, *.wav, *.ogg, *.opus, *.wma",
  docs: "*.pdf, *.doc, *.docx, *.xls, *.xlsx, *.ppt, *.pptx, *.txt, *.epub",
  archives: "*.zip, *.rar, *.7z, *.tar, *.gz",
};

const DEFAULTS: GrabConfig = {
  start: "",
  avoid: "",
  depth: 3,
  other_depth: 0,
  domains: "",
  subdomains: false,
  no_parent: true,
  include: "",
  exclude: "",
  robots: true,
  js: false,
  run_js: false,
  delay_ms: 1000,
  types: "*",
  min_size: 0,
  max_size: 0,
  files_site_only: false,
  file_include: "",
  file_exclude: "",
  place: "",
  replace: false,
  offline: false,
};
const PAGES = 1000;
/** the page limit is the user's; the other two budgets grow with it, so that it is the one that counts */
const withLimits = (c: GrabConfig): GrabConfig => {
  const pages = c.limits?.pages ?? PAGES;
  return { ...c, limits: { pages, requests: Math.max(5000, pages * 4), secs: Math.max(900, Math.ceil((pages * c.delay_ms * 1.5) / 1000)) } };
};

function Check({ on, set, label, sub }: { on: boolean; set: (v: boolean) => void; label: string; sub?: string }) {
  return (
    <button type="button" className="fx check" role="checkbox" aria-checked={on} onClick={() => set(!on)}>
      <i>{on && <Icon n="check" />}</i>
      <span>
        {label}
        {sub && <small className="meta block">{sub}</small>}
      </span>
    </button>
  );
}

function Text({ label, value, set, ph, mono }: { label: string; value: string; set: (v: string) => void; ph?: string; mono?: boolean }) {
  return (
    <label className="fld">
      <span>{label}</span>
      <span className="in">
        <input className={mono ? "mono" : undefined} value={value} placeholder={ph} maxLength={4096} onChange={(e) => set(e.target.value)} />
      </span>
    </label>
  );
}

function Num({ label, value, set, min, max }: { label: string; value: number; set: (v: number) => void; min: number; max: number }) {
  return (
    <label className="fld">
      <span>{label}</span>
      <span className="in">
        <input className="mono" type="number" min={min} max={max} value={value} onChange={(e) => set(Math.max(min, Math.min(max, Math.round(Number(e.target.value) || 0))))} />
      </span>
    </label>
  );
}

/** `project` = a saved project to open (its settings and the files it found; nothing is requested) */
export function GrabberDialog({ project }: { project?: string }) {
  const { t, i18n } = useTranslation();
  const [step, setStep] = useState(1);
  const [name, setName] = useState("");
  const [pid, setPid] = useState<string | null>(null);
  const [remember, setRemember] = useState(false);
  const [c, setC] = useState<GrabConfig>(DEFAULTS);
  const [tpl, setTpl] = useState("all");
  const [user, setUser] = useState("");
  const [pass, setPass] = useState("");
  const [dir, setDir] = useState("");
  const [keep, setKeep] = useState(false);
  const [tplName, setTplName] = useState("");
  const mine = useStore((s) => s.settings!.grab_templates);
  const cats = useStore((s) => s.settings!.categories);
  const [startNow, setStartNow] = useState(false);
  const [hideDup, setHideDup] = useState(true);
  const [busy, setBusy] = useState(false);
  const [prog, setProg] = useState<GrabProgress | null>(null);
  const [rep, setRep] = useState<GrabReport | null>(null);
  const [off, setOff] = useState<Set<string>>(new Set());
  const [err, setErr] = useState("");
  // IDM "Enter login and password manually": a browser window of GDM's own after step 4 (never saved)
  const [browserLogin, setBrowserLogin] = useState(false);
  const [loginPage, setLoginPage] = useState("");
  const [waiting, setWaiting] = useState(false);
  const [taking, setTaking] = useState(false);
  /** the browser login made (its start page, the token grab_run uses it by) */
  const logged = useRef<{ start: string; token: number } | null>(null);
  /** one number per wait: an answer to a wait that was cancelled is dropped */
  const attempt = useRef(0);
  // the dialog closes: the browser login is let go (its window, its cookies)
  useEffect(() => () => void api.grabBrowserClose().catch(() => {}), []);
  const set = <K extends keyof GrabConfig>(k: K) => (v: GrabConfig[K]) => setC({ ...c, [k]: v });

  useEffect(() => {
    if (!project) return void api.grabPickDir(false).then(setDir, () => {});
    void api.grabProjectOpen(project).then(
      (p) => {
        setPid(p.id);
        setName(p.name);
        setC({ ...DEFAULTS, ...p.cfg });
        setKeep(p.keep);
        setHideDup(p.hide_dup);
        setStartNow(p.start_now);
        setOff(new Set(p.files.filter((f) => !f.on).map((f) => f.url)));
        if (p.files.length) setRep({ files: p.files, pages: 0, requests: 0, bytes: 0, stop: "saved", skipped: [] });
        void api.grabPickDir(false).then(setDir, () => {});
      },
      (e) => setErr(errText(e)),
    );
  }, [project]);
  /** a named grabber is a project: saved after each exploration and before Add (no "save?" question) */
  const persist = async (files: GrabFound[], unticked: Set<string>): Promise<string | null> => {
    if (!name.trim()) return pid;
    const id = await api.grabProjectSave(pid, name.trim(), withLimits({ ...c, start: c.start.trim() }), keep, hideDup, startNow, files.map((f) => ({ ...f, on: !unticked.has(f.url) })));
    setPid(id);
    void useStore.getState().refreshGrab();
    return id;
  };
  useEffect(() => {
    if (!busy) return;
    const h = setInterval(() => void api.grabProgress().then((p) => p && setProg(p), () => {}), 500);
    return () => clearInterval(h);
  }, [busy]);

  // the user closes the login window: back to the wizard, nothing explored
  useEffect(() => {
    if (!waiting || taking) return;
    const h = setInterval(
      () =>
        void api.grabBrowserState().then((s) => {
          if (s !== "closed") return; // "none" for a moment while Continue reads the login
          setWaiting(false);
          setErr("login-closed");
        }, () => {}),
      1000,
    );
    return () => clearInterval(h);
  }, [waiting, taking]);

  const startOk = /^https?:\/\/[^\s/]+/i.test(c.start.trim());
  const sizeBad = c.min_size > 0 && c.max_size > 0 && c.min_size > c.max_size;
  const run = async () => {
    setErr("");
    setBusy(true);
    setProg(null);
    try {
      const l = browserLogin && logged.current?.start === c.start.trim() ? logged.current.token : null;
      const r = await api.grabRun(withLimits({ ...c, start: c.start.trim() }), user.trim() || null, pass || null, remember, l);
      // exploring again: what was found before and not this time stays listed; the user's unticks stay
      const urls = new Set(r.files.map((f) => f.url));
      const files = [...r.files, ...(rep?.files ?? []).filter((f) => !urls.has(f.url))];
      const unticked = new Set([...off].filter((u) => files.some((f) => f.url === u)));
      setRep({ ...r, files });
      setOff(unticked);
      await persist(files, unticked);
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  /** Start: with a browser login not yet made for this start page, its window opens first */
  const go = async () => {
    const start = c.start.trim();
    if (!browserLogin) {
      // a browser login of an earlier exploration is not used once its box is unticked
      logged.current = null;
      await api.grabBrowserClose().catch(() => {});
      return void run();
    }
    if (logged.current?.start === start) return void run();
    setErr("");
    logged.current = null; // a new login window ends the earlier login (its token is no longer valid)
    try {
      await api.grabBrowserOpen(start, loginPage.trim());
      setWaiting(true);
    } catch (e) {
      setErr(errText(e));
    }
  };
  const proceed = async () => {
    if (taking) return;
    const mine = attempt.current;
    setErr("");
    setTaking(true);
    try {
      const token = await api.grabBrowserTake();
      if (mine !== attempt.current) return; // cancelled meanwhile
      if (token == null) return setErr("no-login");
      logged.current = { start: c.start.trim(), token };
      setWaiting(false);
      void run();
    } catch (e) {
      if (mine !== attempt.current) return;
      setWaiting(false);
      setErr(errText(e));
    } finally {
      setTaking(false);
    }
  };
  const stopWaiting = () => {
    attempt.current++;
    void api.grabBrowserClose();
    setWaiting(false);
  };
  const shown: GrabFound[] = useMemo(() => (rep ? rep.files.filter((f) => !(hideDup && f.dup)) : []), [rep, hideDup]);
  const chosen = shown.filter((f) => !off.has(f.url));
  // a second click while the first add is still running would add every file twice (add_many does not dedupe)
  const sending = useRef(false);
  // the button pressed (Run, Explore again) is gone while it explores: focus comes back to the dialog, so the
  // keyboard (Escape, Enter) keeps working there
  const addBtn = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!busy && rep) addBtn.current?.focus();
  }, [busy, rep]);
  const add = async () => {
    if (!chosen.length || sending.current) return;
    sending.current = true;
    try {
      const id = rep ? await persist(rep.files, off) : pid;
      const n = await api.grabAdd(chosen, c.start.trim(), keep, startNow, id, c.place, c.replace);
      useStore.getState().notify("grabbed", String(n));
      close();
    } catch (e) {
      setErr(errText(e));
    } finally {
      sending.current = false;
    }
  };
  const title = t("grab.title");
  const saveTpls = (l: typeof mine) => useStore.getState().saveSettings({ grab_templates: l });
  /** the wizard as it is now, without its start page, folder and login; the same name is written over */
  const keepTpl = async () => {
    const n = tplName.trim();
    if (!n) return;
    await saveTpls([...mine.filter((g) => g.name.toLowerCase() !== n.toLowerCase()), { name: n, cfg: { ...withLimits(c), start: "", replace: false }, keep, hide_dup: hideDup, start_now: startNow }]);
    setTplName("");
    setTpl("my:" + n);
  };
  const pickTpl = (k: string) => {
    setTpl(k);
    const g = k.startsWith("my:") ? mine.find((x) => x.name === k.slice(3)) : undefined;
    if (!g) return setC({ ...c, types: TEMPLATES[k] ?? "*" });
    setC({ ...DEFAULTS, ...g.cfg, start: c.start });
    setKeep(g.keep);
    setHideDup(g.hide_dup);
    setStartNow(g.start_now);
  };

  if (waiting) {
    let host = c.start.trim();
    try {
      host = new URL(loginPage.trim() || host).host;
    } catch {
      /* shown as typed */
    }
    return (
      <Modal label={title} onClose={stopWaiting} wide>
        <h2>{title}</h2>
        <p className="lab">{t("grab.loginWait", { host })}</p>
        <p className="meta">{t("grab.loginWaitS")}</p>
        <p className="err-line" role="alert">
          {err && t(`grab.e.${err}`, { defaultValue: err })}
        </p>
        <div className="mfoot">
          <span className="sp" />
          <button type="button" className="fx btn btn-g" onClick={stopWaiting}>
            {t("info.cancel")}
          </button>
          <button type="button" className="fx btn btn-p fx-strong" aria-disabled={taking} onClick={() => void proceed()}>
            {t("grab.continue")}
          </button>
        </div>
      </Modal>
    );
  }

  if (busy || rep) {
    return (
      <Modal label={title} onClose={() => (busy ? void api.grabCancel() : close())} wide>
        <h2>{title}</h2>
        {busy && (
            <>
                <Spinner text={t("grab.running", { pages: prog?.pages ?? 0, files: prog?.files ?? 0 })} />
                {prog && (
                  <div className="url clip1 meta" data-tip-overflow data-tip={prog.url}>
                    {prog.url}
                  </div>
                )}
              </>
            )}
            {rep && (
              <>
                <span className="lab">{t("grab.summary", { files: rep.files.length, pages: rep.pages, requests: rep.requests })}</span>
                <p className="meta">{rep.stop === "saved" ? t("grab.saved", { name }) : t(`grab.stop.${rep.stop}`, { defaultValue: rep.stop })}</p>
                <Check on={hideDup} set={setHideDup} label={t("grab.hideDup")} />
                <div className="row-btns">
                  <button type="button" className="fx btn btn-g" onClick={() => setOff(new Set())}>
                    {t("grab.all")}
                  </button>
                  <button type="button" className="fx btn btn-g" onClick={() => setOff(new Set(shown.map((f) => f.url)))}>
                    {t("grab.none")}
                  </button>
                </div>
                <div className="url lines grab-list" role="group" aria-label={t("grab.found")}>
                  {shown.slice(0, 2000).map((f) => (
                    <Check
                      key={f.url}
                      on={!off.has(f.url)}
                      set={(v) => {
                        const n = new Set(off);
                        if (v) n.delete(f.url);
                        else n.add(f.url);
                        setOff(n);
                      }}
                      label={f.name}
                      sub={f.size != null ? `${bytes(f.size)} · ${f.url}` : f.url}
                    />
                  ))}
                  {shown.length > 2000 && <div className="meta">{t("grab.more", { n: shown.length - 2000 })}</div>}
                  {!shown.length && <div className="meta">{t("grab.nothing")}</div>}
                </div>
              </>
            )}
            <p className="err-line" role="alert">
              {err && t(`grab.e.${err}`, { defaultValue: err })}
            </p>
            <div className="mfoot">
              <span className="sp" />
              {busy ? (
                <button type="button" className="fx btn btn-g" onClick={() => void api.grabCancel()}>
                  {t("grab.stopBtn")}
                </button>
              ) : (
                <>
                  <button type="button" className="fx btn btn-g" onClick={() => (setRep(null), setStep(4))}>
                    {t("grab.back")}
                  </button>
                  {rep?.stop === "saved" && (
                    <button type="button" className="fx btn btn-g" onClick={() => void run()}>
                      {t("grab.again")}
                    </button>
                  )}
                  <button ref={addBtn} type="button" className="fx btn btn-p fx-strong" aria-disabled={!chosen.length} onClick={() => void add()}>
                    {t("grab.add", { n: chosen.length })}
                  </button>
            </>
          )}
        </div>
      </Modal>
    );
  }

  return (
    <Modal label={title} onClose={close} wide>
      <h2>{title}</h2>
      <p className="lab">{t("grab.step", { n: i18n.language === "km" ? "១២៣៤"[step - 1] : step, name: t(`grab.s${step}`) })}</p>
      {step === 1 && (
        <>
          <Text label={t("grab.start")} value={c.start} set={set("start")} ph="https://example.com/gallery/" mono />
          <Text label={t("grab.name")} value={name} set={setName} ph={t("grab.namePh")} />
          <label className="fld">
            <span>{t("grab.template")}</span>
            <select
              className="fx sel"
              value={tpl}
              onChange={(e) => pickTpl(e.target.value)}
            >
              {Object.keys(TEMPLATES).map((k) => (
                <option key={k} value={k}>
                  {t(`grab.tpl.${k}`)}
                </option>
              ))}
              {mine.length > 0 && (
                <optgroup label={t("grab.tplMine")}>
                  {mine.map((g) => (
                    <option key={g.name} value={"my:" + g.name}>
                      {g.name}
                    </option>
                  ))}
                </optgroup>
              )}
            </select>
          </label>
          {tpl.startsWith("my:") && (
            <div className="row-btns">
              <button type="button" className="fx btn btn-g" onClick={() => void saveTpls(mine.filter((g) => "my:" + g.name !== tpl)).then(() => setTpl("all"))}>
                {t("grab.tplDel")}
              </button>
            </div>
          )}
          <div className="two even">
            <Text label={t("grab.user")} value={user} set={setUser} />
            <label className="fld">
              <span>{t("grab.pass")}</span>
              <span className="in">
                <input type="password" value={pass} maxLength={1024} onChange={(e) => setPass(e.target.value)} />
              </span>
            </label>
          </div>
          {user.trim() && <Check on={remember} set={setRemember} label={t("grab.remember")} sub={t("grab.rememberS")} />}
          <Check on={browserLogin} set={setBrowserLogin} label={t("grab.browserLogin")} sub={t("grab.browserLoginS")} />
          {browserLogin && <Text label={t("grab.loginPage")} value={loginPage} set={setLoginPage} ph={c.start.trim() || "https://example.com/login"} mono />}
          <Text label={t("grab.avoid")} value={c.avoid} set={set("avoid")} ph="*/cart/empty*, /account/close" mono />
          <p className="meta">{t("grab.avoidS")}</p>
        </>
      )}
      {step === 2 && (
        <>
          <label className="fld">
            <span>{t("grab.place")}</span>
            <select
              className="fx sel"
              value={c.place}
              onChange={(e) => {
                const place = e.target.value;
                setC({ ...c, place, offline: place ? false : c.offline });
                if (place) setKeep(false);
              }}
            >
              <option value="">{t("grab.placeDir")}</option>
              <option value="auto">{t("grab.placeAuto")}</option>
              <optgroup label={t("grab.placeOne")}>
                {cats.map((x) => (
                  <option key={x.id} value={x.id}>
                    {catName(i18n.language, x)}
                  </option>
                ))}
              </optgroup>
            </select>
          </label>
          {!c.place && (
          <>
          <label className="fld">
            <span>{t("grab.dir")}</span>
            <span className="in">
              <input className="mono" value={dir} readOnly />
              <button type="button" className="fx btn btn-g" onClick={() => void api.grabPickDir(true).then(setDir, (e) => setErr(errText(e)))}>
                {t("grab.change")}
              </button>
            </span>
          </label>
          <Check on={keep} set={(v) => { setKeep(v); if (!v) set("offline")(false); }} label={t("grab.keep")} sub={t("grab.keepS")} />
          <Check on={c.offline} set={(v) => { set("offline")(v); if (v) setKeep(true); }} label={t("grab.offline")} sub={t("grab.offlineS")} />
          </>
          )}
          <Check on={c.replace} set={set("replace")} label={t("grab.replace")} sub={t("grab.replaceS")} />
          <Check on={startNow} set={setStartNow} label={t("grab.startNow")} sub={t("grab.startNowS")} />
        </>
      )}
      {step === 3 && (
        <>
          <div className="three">
            <Num label={t("grab.depth")} value={c.depth} set={set("depth")} min={0} max={20} />
            <Num label={t("grab.otherDepth")} value={c.other_depth} set={set("other_depth")} min={0} max={5} />
            <Num label={t("grab.delay")} value={c.delay_ms / 1000} set={(v) => set("delay_ms")(v * 1000)} min={1} max={60} />
          </div>
          <Num label={t("grab.pages")} value={c.limits?.pages ?? PAGES} set={(pages) => setC(withLimits({ ...c, limits: { pages, requests: 0, secs: 0 } }))} min={1} max={5000} />
          <Text label={t("grab.domains")} value={c.domains} set={set("domains")} ph="cdn.example.com, *.example.net" mono />
          <Check on={c.subdomains} set={set("subdomains")} label={t("grab.subdomains")} />
          <Check on={c.no_parent} set={set("no_parent")} label={t("grab.noParent")} />
          <div className="two even">
            <Text label={t("grab.include")} value={c.include} set={set("include")} ph="/gallery/*" mono />
            <Text label={t("grab.exclude")} value={c.exclude} set={set("exclude")} ph="*/thumbs/*" mono />
          </div>
          <Check on={c.robots} set={set("robots")} label={t("grab.robots")} sub={t("grab.robotsS")} />
          <Check on={c.js} set={set("js")} label={t("grab.js")} sub={t("grab.jsS")} />
          <Check on={c.run_js} set={set("run_js")} label={t("grab.runJs")} sub={t("grab.runJsS")} />
        </>
      )}
      {step === 4 && (
        <>
          <Text label={t("grab.types")} value={c.types} set={set("types")} ph="*.jpg, *.png" mono />
          <Check on={hideDup} set={setHideDup} label={t("grab.hideDup")} sub={t("grab.hideDupS")} />
          <div className="three">
            <Num label={t("grab.minKb")} value={Math.round(c.min_size / 1024)} set={(v) => set("min_size")(v * 1024)} min={0} max={100_000_000} />
            <Num label={t("grab.maxMb")} value={Math.round(c.max_size / 1048576)} set={(v) => set("max_size")(v * 1048576)} min={0} max={10_000_000} />
          </div>
          {(c.min_size > 0 || c.max_size > 0) && <p className="meta">{t("grab.sizeS")}</p>}
          <div className="two even">
            <Text label={t("grab.fileInclude")} value={c.file_include} set={set("file_include")} ph="cdn.example.com/full/*" mono />
            <Text label={t("grab.fileExclude")} value={c.file_exclude} set={set("file_exclude")} ph="*/thumbs/*" mono />
          </div>
          <p className="meta">{t("grab.fileS")}</p>
          <Check on={c.files_site_only} set={set("files_site_only")} label={t("grab.siteOnly")} sub={t("grab.siteOnlyS")} />
          <p className="meta">{t("grab.limits", { n: c.limits?.pages ?? PAGES })}</p>
          <label className="fld">
            <span>{t("grab.tplSave")}</span>
            <span className="in">
              <input value={tplName} maxLength={60} placeholder={t("grab.tplPh")} onChange={(e) => setTplName(e.target.value)} />
              <button type="button" className="fx btn btn-g" disabled={!tplName.trim()} onClick={() => void keepTpl().catch((e) => setErr(errText(e)))}>
                {t("grab.tplBtn")}
              </button>
            </span>
          </label>
        </>
      )}
      <p className="err-line" role="alert">
        {err ? t(`grab.e.${err}`, { defaultValue: err }) : step === 1 && c.start && !startOk ? t("grab.e.bad-url") : step === 4 && sizeBad ? t("grab.e.size") : ""}
      </p>
      <div className="mfoot">
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={() => (step === 1 ? close() : setStep(step - 1))}>
          {step === 1 ? t("info.cancel") : t("grab.back")}
        </button>
        {step < 4 ? (
          <button type="button" className="fx btn btn-p fx-strong" aria-disabled={!startOk} onClick={() => startOk && setStep(step + 1)}>
            {t("grab.next")}
          </button>
        ) : (
          <button type="button" className="fx btn btn-p fx-strong" aria-disabled={!startOk || !c.types.trim() || sizeBad} onClick={() => startOk && c.types.trim() && !sizeBad && void go()}>
            {t("grab.run")}
          </button>
        )}
      </div>
    </Modal>
  );
}
