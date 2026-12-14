// SPDX-License-Identifier: RPL-1.5
// IDM's drop target (src-tauri/src/droptarget.rs): a 56 px tile that stays on top. Links dragged onto it go to the
// main window, which adds them like a drop on itself; a double-click opens GDM. The whole tile moves the window
// (data-tauri-drag-region); a link dragged in from a browser is an HTML5 drop, which the drag region does not take.
// State is shown by fill only (owner rule 8): no ring, no glow.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { api, droppedLinks } from "./api";

export default function DropTarget() {
  const { t } = useTranslation();
  const [over, setOver] = useState(false);
  document.documentElement.classList.add("droppage");
  return (
    <div
      className={over ? "droptile is-over" : "droptile"}
      data-tauri-drag-region
      role="button"
      aria-label={t("drop.tip")}
      title={t("drop.tip")}
      onDragOver={(e) => {
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        const urls = droppedLinks(e.dataTransfer.getData("text/uri-list"), e.dataTransfer.getData("text/plain"));
        if (urls.length) void api.dropLinks(urls).catch(() => {});
      }}
      onDoubleClick={() => void api.dropLinks([]).catch(() => {})}
    >
      <img src="/gdm-icon-256.png" alt="" width={32} height={32} draggable={false} data-tauri-drag-region />
    </div>
  );
}
