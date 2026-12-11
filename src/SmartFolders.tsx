// SPDX-License-Identifier: RPL-1.5
// Smart Folders (docs/v2/contract.md §5, design/mockups/v2/smart-folders.png): the categories model, shown as one card
// per folder in the main window's content area. A type lives in one folder: adding it elsewhere moves it (Undo).
import { useEffect, useRef, useState, type KeyboardEvent as RKE } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { api, errText, type Category, type Settings } from "./api";
import { useStore } from "./store";
import { catName } from "./App";
import { rememberDir } from "./Dialogs";
import { catIcon, catTone, ErrLine, Icon, Menu, Modal, Tabs, type MenuGroup } from "./ui";

/** the icons a smart folder can have (src-tauri app.rs ICONS) */
const ICONS = ["folder", "file-zip", "file-doc", "file-audio", "app-window", "file-video", "file-image", "hash", "globe", "link", "download-simple"];
const CHIPS = 10;

export const catPath = (s: Settings, c: Category) => c.dir || s.download_dir + (c.sub ? "\\" + c.sub : "");

/** "mkv", ".MKV", "mkv, mp4 youtube.com" -> types and site patterns; anything else is refused */
export function parseTokens(text: string) {
  const out = { exts: [] as string[], sites: [] as string[], bad: [] as string[] };
  for (const raw of text.split(/[\s,;]+/).filter(Boolean)) {
    const x = raw.toLowerCase();
    const e = x.replace(/^\.+/, "");
    if (/^[a-z0-9]{1,16}$/.test(e)) out.exts.push(e);
    else if (/^(\*\.)?[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(x) && x.length <= 253) out.sites.push(x);
    else out.bad.push(raw);
  }
  return out;
}

export type Moved = { x: string; from: string };

/** put types/sites in one folder, taking them out of any other (a type lives in one folder only) */
export function moveTo(cats: Category[], id: string, exts: string[], sites: string[] = []) {
  const moved: Moved[] = [];
  const next = cats.map((c) => {
    if (c.id === id) return { ...c, exts: [...c.exts, ...exts.filter((e) => !c.exts.includes(e))], sites: [...c.sites, ...sites.filter((s) => !c.sites.includes(s))] };
    const lostE = c.exts.filter((e) => exts.includes(e));
    const lostS = c.sites.filter((s) => sites.includes(s));
    for (const e of lostE) moved.push({ x: "." + e, from: c.id });
    for (const s of lostS) moved.push({ x: s, from: c.id });
    return lostE.length || lostS.length ? { ...c, exts: c.exts.filter((e) => !exts.includes(e)), sites: c.sites.filter((s) => !sites.includes(s)) } : c;
  });
  return { cats: next, moved };
}

type Note = { at: string; text: string; prev: Category[] };
type Change = { cats: Category[]; note?: Omit<Note, "prev"> };
// changes run one after another, each on the list the previous one saved ("flac, opus" typed fast keeps both)
let chain: Promise<unknown> = Promise.resolve();

export function SmartFolders() {
  const { t, i18n } = useTranslation();
  const s = useStore((x) => x.settings)!;
  const sfNew = useStore((x) => x.sfNew);
  const [note, setNote] = useState<Note | null>(null);
  const [err, setErr] = useState("");
  const [known, setKnown] = useState<Record<string, string[]>>({});
  const [view, setView] = useState<{ name: string; exts: string[] } | null>(null);
  useEffect(() => void api.knownTypes().then(setKnown, () => {}), []);
  const listed = new Set(s.categories.flatMap((c) => c.exts));
  const lang = i18n.language;
  const nameOf = (id: string) => catName(lang, s.categories.find((c) => c.id === id) ?? { id, name_km: id, name_en: id });
  /** every change is one settings_set of the whole list; the note offers Undo of exactly that change */
  const save = (mk: (cats: Category[]) => Change) => {
    const run = chain.then(async () => {
      const prev = useStore.getState().settings!.categories;
      const { cats, note: n } = mk(prev);
      try {
        await useStore.getState().saveSettings({ categories: cats });
        setErr("");
        setNote(n ? { ...n, prev } : null);
        return true;
      } catch (e) {
        setErr(t(`sf.e.${errText(e)}`, { defaultValue: t("sf.e.bad-id") }));
        return false;
      }
    });
    chain = run;
    return run;
  };
  const moved = (id: string, r: { cats: Category[]; moved: Moved[] }): Change => ({ cats: r.cats, note: r.moved.length ? { at: id, text: movedText(r.moved) } : undefined });
  const undo = () => note && void save(() => ({ cats: note.prev }));
  const movedText = (m: Moved[]) => t("sf.moved", { x: m.map((x) => x.x).join(", "), from: [...new Set(m.map((x) => nameOf(x.from)))].join(", ") });
  const other = s.categories[0];
  return (
    <main className="main sfm" aria-labelledby="sf-h">
      <div className="sfscroll">
        <div className="sfhead">
          <div className="pcol">
            <h1 id="sf-h">{t("sf.title")}</h1>
            <p className="meta">{t("sf.sub")}</p>
          </div>
          {!sfNew && (
            <button type="button" className="fx btn btn-p fx-strong" onClick={() => useStore.setState({ sfNew: true })}>
              <Icon n="plus" />
              {t("sf.new")}
            </button>
          )}
        </div>
        <ErrLine msg={err} />
        {note?.at === "top" && <NoteLine text={note.text} onUndo={undo} />}
        {sfNew && (
          <NewFolder
            onDone={async (c, pick) => {
              if (!(await save((all) => moved(c.id, moveTo([...all, { ...c, exts: [], sites: [] }], c.id, c.exts, c.sites))))) return;
              useStore.setState({ sfNew: false });
              if (pick) await rememberDir(c.id, false);
            }}
          />
        )}
        {s.categories.slice(1).map((c) => (
          <FolderCard
            key={c.id}
            c={c}
            more={(known[c.id] ?? []).filter((e) => !listed.has(e))}
            onView={(exts) => setView({ name: catName(lang, c), exts })}
            note={note?.at === c.id ? note.text : null}
            onUndo={undo}
            onAdd={(exts, sites) => void save((all) => moved(c.id, moveTo(all, c.id, exts, sites)))}
            onRemove={(x) => void save((all) => ({ cats: all.map((y) => (y.id === c.id ? { ...y, exts: y.exts.filter((e) => "." + e !== x), sites: y.sites.filter((v) => v !== x) } : y)) }))}
            onRename={(name) => save((all) => ({ cats: all.map((y) => (y.id === c.id ? { ...y, name_km: name, name_en: name } : y)) }))}
            onDelete={() => void save((all) => ({ cats: all.filter((y) => y.id !== c.id), note: { at: "top", text: t("sf.deleted", { name: catName(lang, c) }) } }))}
          />
        ))}
        <section className="sfcard" aria-label={t("sf.other")}>
          <div className="prow">
            <div className={"sftile ft " + catTone(other)} aria-hidden="true">
              <Icon n="folder" />
            </div>
            <div className="pcol">
              <h2 className="sfname">{t("sf.other")}</h2>
              <div className="meta clip1" data-tip-overflow data-tip={catPath(s, other)}>
                {t("sf.otherS")} · {catPath(s, other)}
              </div>
            </div>
            <DirButtons c={other} />
          </div>
        </section>
      </div>
      {view && createPortal(<KnownTypes {...view} onClose={() => setView(null)} />, document.body)}
    </main>
  );
}

/** the built-in types a folder takes when no folder lists them: read-only, searchable (thousands do not fit as chips).
 * Shown outside #shell, which the modal makes inert */
function KnownTypes({ name, exts, onClose }: { name: string; exts: string[]; onClose: () => void }) {
  const { t } = useTranslation();
  const [q, setQ] = useState("");
  const k = q.trim().toLowerCase().replace(/^\.+/, "");
  const hits = k ? exts.filter((e) => e.includes(k)) : exts;
  return (
    <Modal label={t("sf.knownTitle", { name })} onClose={onClose} wide tall>
      <h2>{t("sf.knownTitle", { name })}</h2>
      <p className="meta">{t("sf.knownS")}</p>
      <label className="fld">
        <span>{t("sf.knownFind")}</span>
        <span className="in">
          <input autoFocus className="mono" value={q} placeholder=".jp2" onChange={(e) => setQ(e.target.value)} />
        </span>
      </label>
      <div className="sfchips sfknownlist" role="list" aria-label={t("sf.knownTitle", { name })}>
        {hits.map((e) => (
          <span key={e} className="sfchip ro" role="listitem">
            {e}
          </span>
        ))}
        {!hits.length && <span className="meta">{t("sf.knownNone")}</span>}
      </div>
      <div className="mfoot">
        <span className="sp" />
        <button type="button" className="fx btn btn-s" onClick={onClose}>
          {t("sf.knownClose")}
        </button>
      </div>
    </Modal>
  );
}

function NoteLine({ text, onUndo }: { text: string; onUndo: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="sfnote" role="status">
      <Icon n="info" />
      <span>{text}</span>
      <button type="button" className="fx act" onClick={onUndo}>
        {t("sf.undo")}
      </button>
    </div>
  );
}

function DirButtons({ c }: { c: Category }) {
  const { t } = useTranslation();
  return (
    <>
      {c.dir && (
        <button type="button" className="fx btn btn-g sm" data-tip={t("sf.resetS")} onClick={() => void rememberDir(c.id, true)}>
          {t("sf.reset")}
        </button>
      )}
      <button type="button" className="fx btn btn-s sm" onClick={() => void rememberDir(c.id, false)}>
        <Icon n="folder-open" />
        {t("sf.change")}
      </button>
    </>
  );
}

function FolderCard({ c, more, onView, note, onUndo, onAdd, onRemove, onRename, onDelete }: {
  c: Category; more: string[]; onView: (exts: string[]) => void; note: string | null; onUndo: () => void; onAdd: (exts: string[], sites: string[]) => void; onRemove: (x: string) => void;
  onRename: (name: string) => Promise<boolean>; onDelete: () => void;
}) {
  const { t, i18n } = useTranslation();
  const s = useStore((x) => x.settings)!;
  const [all, setAll] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const name = catName(i18n.language, c);
  const custom = !["compressed", "documents", "music", "programs", "video", "images"].includes(c.id);
  const items = [...c.sites, ...c.exts.map((e) => "." + e)];
  const shown = all ? items : items.slice(0, CHIPS);
  return (
    <section className="sfcard" aria-label={name}>
      <div className="prow">
        <div className={"sftile ft " + catTone(c)} aria-hidden="true">
          <Icon n={catIcon(c)} />
        </div>
        <div className="pcol">
          {renaming ? <RenameInput name={name} onDone={(v) => (v == null || v === name ? setRenaming(false) : void onRename(v).then((ok) => ok && setRenaming(false)))} /> : <h2 className="sfname">{name}</h2>}
          <div className="meta mono clip1" data-tip-overflow data-tip={catPath(s, c)}>
            {catPath(s, c)}
          </div>
        </div>
        <DirButtons c={c} />
        <button
          type="button"
          className="fx btn btn-g sm sfdots"
          aria-label={t("sf.menu") + ": " + name}
          data-tip={t("sf.menu")}
          aria-haspopup="menu"
          onClick={(e) => {
            const b = e.currentTarget.getBoundingClientRect();
            setMenu({
              x: b.right - 200,
              y: b.bottom + 4,
              label: t("sf.menu"),
              groups: [{ items: [{ label: t("sf.rename"), onClick: () => setRenaming(true) }, ...(custom ? [{ label: t("sf.delete"), onClick: onDelete }] : [])] }],
            });
          }}
        >
          <Icon n="dots-three" />
        </button>
      </div>
      <div className="sfchips">
        {shown.map((x) => (
          <span key={x} className={"sfchip" + (x.startsWith(".") ? "" : " site")}>
            {x.startsWith(".") ? x.slice(1) : x}
            <button type="button" className="fx" aria-label={t("sf.remove", { x })} data-tip={t("sf.remove", { x })} onClick={() => onRemove(x)}>
              <Icon n="x" />
            </button>
          </span>
        ))}
        {items.length > CHIPS && !all && (
          <button type="button" className="fx sfchip more" onClick={() => setAll(true)}>
            {t("sf.moreN", { n: items.length - CHIPS })}
          </button>
        )}
        <AddInput label={c.sites.length ? t("sf.addTypeSite") : t("sf.addType")} folder={name} onAdd={onAdd} />
      </div>
      {more.length > 0 && (
        <div className="sfknown meta">
          <span>{t("sf.known", { n: more.length.toLocaleString("en-US") })}</span>
          <button type="button" className="fx act" onClick={() => onView(more)}>
            {t("sf.knownView")}
          </button>
        </div>
      )}
      {note && <NoteLine text={note} onUndo={onUndo} />}
      {menu && <Menu {...menu} onClose={() => setMenu(null)} />}
    </section>
  );
}

function RenameInput({ name, onDone }: { name: string; onDone: (v: string | null) => void }) {
  const { t } = useTranslation();
  const [v, setV] = useState(name);
  const bad = !v.trim() || [...v.trim()].length > 40;
  return (
    <span className="in sfrename">
      <input
        autoFocus
        value={v}
        maxLength={40}
        aria-label={t("sf.name")}
        aria-invalid={bad}
        onChange={(e) => setV(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !bad) onDone(v.trim());
          else if (e.key === "Escape") {
            e.stopPropagation();
            onDone(null);
          }
        }}
        onBlur={() => onDone(bad ? null : v.trim())}
      />
    </span>
  );
}

/** "+ Add type": a button that becomes a field; Enter, comma or space add what was typed */
function AddInput({ label, folder, onAdd }: { label: string; folder: string; onAdd: (exts: string[], sites: string[]) => void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [v, setV] = useState("");
  const [bad, setBad] = useState("");
  const commit = (text: string) => {
    const p = parseTokens(text);
    if (p.exts.length || p.sites.length) onAdd(p.exts, p.sites);
    setBad(p.bad.length ? t("sf.bad", { x: p.bad[0] }) : "");
    return p.bad.join(" ");
  };
  if (!open)
    return (
      <button type="button" className="fx sfadd" onClick={() => setOpen(true)}>
        <Icon n="plus" />
        {label}
      </button>
    );
  const onKey = (e: RKE<HTMLInputElement>) => {
    if (e.key === "Enter") setV(commit(v));
    else if (e.key === "Escape") {
      e.stopPropagation();
      setOpen(false);
      setV("");
      setBad("");
    } else return;
    e.preventDefault();
  };
  return (
    <>
      <span className="sfaddin">
        <input
          autoFocus
          className="mono"
          value={v}
          placeholder=".mkv"
          aria-label={label + ": " + folder}
          aria-invalid={!!bad}
          onKeyDown={onKey}
          onChange={(e) => {
            const x = e.target.value;
            // a comma or space ends a type: it is added at once, the rest stays in the field
            const cut = Math.max(x.lastIndexOf(","), x.lastIndexOf(" "));
            setV(cut >= 0 ? commit(x.slice(0, cut)) + x.slice(cut + 1) : x);
          }}
          onBlur={() => {
            if (v.trim()) commit(v);
            setV("");
            setOpen(false);
          }}
        />
        <span className="meta">{t("sf.enterAdd")}</span>
      </span>
      {bad && (
        <span className="err-s sfbad" role="alert">
          {bad}
        </span>
      )}
    </>
  );
}

function NewFolder({ onDone }: { onDone: (c: Category, pick: boolean) => Promise<void> }) {
  const { t } = useTranslation();
  const s = useStore((x) => x.settings)!;
  const [name, setName] = useState("");
  const [icon, setIcon] = useState("folder");
  const [where, setWhere] = useState<"dl" | "pick">("dl");
  const [types, setTypes] = useState("");
  const [err, setErr] = useState("");
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => ref.current?.focus(), []);
  const close = () => useStore.setState({ sfNew: false });
  const create = () => {
    const n = name.trim();
    if (!n || [...n].length > 40) return setErr(t("sf.e.bad-name"));
    const p = parseTokens(types);
    if (p.bad.length) return setErr(t("sf.bad", { x: p.bad[0] }));
    let k = 1;
    while (s.categories.some((c) => c.id === `f-${k}`)) k++;
    void onDone({ id: `f-${k}`, name_km: n, name_en: n, sub: "", dir: "", icon, exts: p.exts, sites: p.sites }, where === "pick");
  };
  const sub = name.trim().replace(/[\\/:*?"<>|]/g, " ").trim();
  return (
    <section className="sfcard sfnew" aria-label={t("sf.new")} onKeyDown={(e) => e.key === "Escape" && (e.stopPropagation(), close())}>
      <h2 className="sfname">{t("sf.new")}</h2>
      <div className="sfform">
        <label className="fld">
          <span>{t("sf.name")}</span>
          <span className="in">
            <input ref={ref} value={name} maxLength={40} onChange={(e) => (setName(e.target.value), setErr(""))} onKeyDown={(e) => e.key === "Enter" && create()} />
          </span>
        </label>
        <div className="fld" role="radiogroup" aria-label={t("sf.icon")}>
          <span>{t("sf.icon")}</span>
          <div className="sficons">
            {ICONS.map((ic) => (
              <button key={ic} type="button" role="radio" aria-checked={icon === ic} aria-label={ic} className={"fx sficon ft " + catTone({ id: "", icon: ic })} onClick={() => setIcon(ic)}>
                <Icon n={ic} />
              </button>
            ))}
          </div>
        </div>
        <div className="fld">
          <span>{t("sf.folder")}</span>
          <div className="prow">
            <Tabs value={where} label={t("sf.folder")} items={[["dl", t("sf.inDownloads")], ["pick", t("sf.pick")]]} onChange={setWhere} />
            <span className="meta mono clip1 grow" data-tip-overflow data-tip={where === "dl" ? s.download_dir + "\\" + sub : t("sf.pickAfter")}>
              {where === "dl" ? s.download_dir + "\\" + sub : t("sf.pickAfter")}
            </span>
          </div>
        </div>
        <label className="fld">
          <span>{t("sf.types")}</span>
          <span className="in">
            <input className="mono" value={types} placeholder={t("sf.typesHint")} onChange={(e) => (setTypes(e.target.value), setErr(""))} onKeyDown={(e) => e.key === "Enter" && create()} />
          </span>
        </label>
      </div>
      <ErrLine msg={err} />
      <div className="mfoot">
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={close}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-p fx-strong" onClick={create}>
          {t("sf.create")}
        </button>
      </div>
    </section>
  );
}
