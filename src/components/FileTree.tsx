import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronRight, ChevronDown, FileText, Folder, FolderOpen, Image as ImageIcon, FilePlus, FolderPlus, Upload,
  BookOpen, FileCode, Star, Pencil, Trash2, RefreshCw, MoreVertical,
} from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { api, errMsg, type FileNode } from "../api";
import { useStore } from "../store";
import { HSplitter, Menu, type MenuItem } from "./ui";
import { parseOutline, type OutlineItem } from "../editor/latex";
import { currentText, docs, flushDoc, onDocLoaded, onDocReplaced } from "../docs";
import { getActiveView, gotoLine } from "../editor/commands";
import { trash } from "../platform";
import { t, tn } from "../i18n";

function iconFor(n: FileNode, open: boolean) {
  if (n.isDir) return open ? <FolderOpen size={15} color="var(--warn)" /> : <Folder size={15} color="var(--warn)" />;
  const ext = n.name.split(".").pop()?.toLowerCase() ?? "";
  if (["png", "jpg", "jpeg", "gif", "svg", "eps", "bmp", "tif", "tiff"].includes(ext)) return <ImageIcon size={15} color="var(--info)" />;
  if (ext === "pdf") return <FileText size={15} color="var(--danger)" />;
  if (ext === "bib") return <BookOpen size={15} color="var(--accent)" />;
  if (["sty", "cls", "bst", "def", "cfg"].includes(ext)) return <FileCode size={15} color="var(--muted)" />;
  return <FileText size={15} color="var(--muted)" />;
}

export function FilesPanel() {
  const outlineFrac = useStore((s) => s.settings.layout.outlineHeight);
  const [frac, setFrac] = useState(outlineFrac);
  const fracRef = useRef(frac);
  fracRef.current = frac;
  const ref = useRef<HTMLDivElement>(null);
  return (
    <div ref={ref} style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <div style={{ flex: `${1 - frac} 1 0`, minHeight: 80, display: "flex", flexDirection: "column" }}><FileTree /></div>
      <HSplitter
        onDrag={(dy) => setFrac((f) => {
          const next = Math.max(0.1, Math.min(0.85, f - dy / Math.max(120, ref.current?.clientHeight ?? 600)));
          fracRef.current = next;
          return next;
        })}
        onDone={() => useStore.getState().setSettings({ layout: { outlineHeight: Number(fracRef.current.toFixed(3)) } })}
      />
      <div style={{ flex: `${frac} 1 0`, minHeight: 60, display: "flex", flexDirection: "column", borderTop: "1px solid var(--border)" }}><Outline /></div>
    </div>
  );
}

export function FileTree() {
  const { project, tree, activeFile, openFile, refreshTree, toast, setDialog } = useStore();
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [renaming, setRenaming] = useState<string | null>(null);
  const [creating, setCreatingRaw] = useState<{ dir: string; kind: "file" | "folder" } | null>(null);
  // The inline "new file/folder" row is drawn inside its folder, so open that folder (and its parents).
  const setCreating = (c: { dir: string; kind: "file" | "folder" } | null) => {
    setCreatingRaw(c);
    if (c?.dir) {
      setExpanded((e) => {
        const next = { ...e };
        for (let d = c.dir; d; d = d.includes("/") ? d.slice(0, d.lastIndexOf("/")) : "") next[d] = true;
        return next;
      });
    }
  };
  const [menu, setMenu] = useState<{ anchor: DOMRect; node: FileNode } | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const [selectedDir, setSelectedDir] = useState("");

  useEffect(() => {
    const fn = () => setCreating({ dir: selectedDir, kind: "file" });
    window.addEventListener("vt-new-file", fn);
    return () => window.removeEventListener("vt-new-file", fn);
  }, [selectedDir]);

  if (!project) return null;
  const P = project.path;
  const main = project.meta.mainFile;

  /** Save open documents at or below `p` before the path is renamed, moved or deleted, so a later
   *  save can never recreate the file at its old path. */
  const flushUnder = async (p: string) => {
    for (const f of [...docs.keys()]) if (f === p || f.startsWith(p + "/")) await flushDoc(P, f);
  };

  const renameSubmitted = useRef(false);

  const performRenameOrMove = async (from: string, to: string) => {
    const st = useStore.getState();
    const affected = st.openFiles.filter((f) => f === from || f.startsWith(from + "/"));
    const wasActive = st.activeFile && (st.activeFile === from || st.activeFile.startsWith(from + "/"))
      ? st.activeFile
      : null;
    // Save and close affected tabs BEFORE renaming on disk so no keystroke or autosave can recreate `from`.
    await flushUnder(from);
    for (const f of affected) await st.closeFile(f);
    try {
      await api.renamePath(P, from, to);
    } catch (e) {
      for (const f of affected) await useStore.getState().openFile(f).catch(() => {});
      if (wasActive) await useStore.getState().openFile(wasActive).catch(() => {});
      throw e;
    }
    if (main === from || main.startsWith(from + "/")) {
      await useStore.getState().updateMeta({ mainFile: to + main.slice(from.length) });
    }
    await refreshTree();
    // Reopen every remapped tab (not just the active one), ending with the previously active tab.
    for (const f of affected) await useStore.getState().openFile(to + f.slice(from.length));
    if (wasActive) await useStore.getState().openFile(to + wasActive.slice(from.length));
  };

  const doRename = async (from: string, name: string) => {
    if (renameSubmitted.current) return;
    renameSubmitted.current = true;
    setRenaming(null);
    const dir = from.includes("/") ? from.slice(0, from.lastIndexOf("/") + 1) : "";
    const to = dir + name.trim();
    if (!name.trim() || to === from) return;
    try {
      await performRenameOrMove(from, to);
    } catch (e) { toast(errMsg(e), "error"); }
  };

  const doCreate = async (name: string) => {
    const c = creating;
    setCreating(null);
    const trimmed = name.trim();
    if (!c || !trimmed) return;
    const finalName = c.kind === "folder" || trimmed.includes(".") ? trimmed : `${trimmed}.tex`;
    const path = (c.dir ? c.dir + "/" : "") + finalName;
    try {
      if (c.kind === "folder") await api.createFolder(P, path);
      else {
        const content = /\.tex$/i.test(finalName) ? `% ${finalName}\n\n` : "";
        await api.createFile(P, path, content);
      }
      if (c.dir) setExpanded((e) => ({ ...e, [c.dir]: true }));
      await refreshTree();
      if (c.kind === "file") openFile(path);
    } catch (e) { toast(errMsg(e), "error"); }
  };

  const move = async (from: string, toDir: string) => {
    const name = from.split("/").pop()!;
    const to = (toDir ? toDir + "/" : "") + name;
    if (to === from || to.startsWith(from + "/")) return;
    try {
      await performRenameOrMove(from, to);
    } catch (e) { toast(errMsg(e), "error"); }
  };

  const uploadDropped = async (dir: string, files: FileList) => {
    for (const f of Array.from(files)) {
      const buf = new Uint8Array(await f.arrayBuffer());
      const path = (dir ? dir + "/" : "") + f.name;
      try { await api.writeBinary(P, path, Array.from(buf)); } catch (e) { toast(errMsg(e), "error"); }
    }
    await refreshTree();
    toast(tn("Added {n} file.", "Added {n} files.", files.length), "success");
  };

  const nodeMenu = (n: FileNode): MenuItem[] => [
    ...(!n.isDir ? [{ label: t("Open"), onClick: () => openFile(n.path) }] : []),
    ...(!n.isDir && /\.tex$/i.test(n.name) ? [{ label: t("Set as main document"), icon: <Star size={14} />, onClick: () => useStore.getState().updateMeta({ mainFile: n.path }).then(() => toast(t("{file} is now the main document.", { file: n.path }), "success")) }] : []),
    ...(n.isDir ? [
      { label: t("New file here"), icon: <FilePlus size={14} />, onClick: () => setCreating({ dir: n.path, kind: "file" }) },
      { label: t("New folder here"), icon: <FolderPlus size={14} />, onClick: () => setCreating({ dir: n.path, kind: "folder" }) },
    ] : []),
    { label: t("Rename"), icon: <Pencil size={14} />, onClick: () => { renameSubmitted.current = false; setRenaming(n.path); } },
    { divider: true },
    { label: t("Delete"), icon: <Trash2 size={14} />, onClick: () => setDialog({
      kind: "confirm", title: n.isDir ? t("Delete the folder?") : t("Delete the file?"), danger: true, okText: t("Move to {trash}", { trash: trash() }),
      message: t("{path} will be moved to the {trash}.", { path: n.path, trash: trash() }),
      onOk: async () => {
        try {
          // Save and close open tabs first: the latest text goes to the Recycle Bin/Trash with the file,
          // and no pending save can recreate it afterwards.
          await flushUnder(n.path);
          const st = useStore.getState();
          for (const f of st.openFiles) if (f === n.path || f.startsWith(n.path + "/")) await st.closeFile(f);
          await api.deletePath(P, n.path);
          await refreshTree();
        } catch (e) { toast(errMsg(e), "error"); }
      },
    }) },
  ];

  const renderNodes = (nodes: FileNode[], depth: number): React.ReactNode =>
    nodes.map((n) => {
      const isOpen = expanded[n.path] ?? false;
      return (
        <div key={n.path}>
          <div
            className={`tree-row ${activeFile === n.path ? "active" : ""} ${dropTarget === n.path ? "drop" : ""}`}
            style={{ paddingLeft: 6 + depth * 14 }}
            draggable={renaming !== n.path}
            onDragStart={(e) => e.dataTransfer.setData("text/vt-path", n.path)}
            onDragOver={(e) => { if (n.isDir) { e.preventDefault(); setDropTarget(n.path); } }}
            onDragLeave={() => setDropTarget(null)}
            onDrop={(e) => {
              e.preventDefault(); e.stopPropagation(); setDropTarget(null);
              if (!n.isDir) return;
              const from = e.dataTransfer.getData("text/vt-path");
              if (from) move(from, n.path);
              else if (e.dataTransfer.files.length) uploadDropped(n.path, e.dataTransfer.files);
            }}
            onClick={() => {
              if (n.isDir) { setExpanded((x) => ({ ...x, [n.path]: !isOpen })); setSelectedDir(n.path); }
              else { openFile(n.path); setSelectedDir(n.path.includes("/") ? n.path.slice(0, n.path.lastIndexOf("/")) : ""); }
            }}
            onContextMenu={(e) => { e.preventDefault(); setMenu({ anchor: new DOMRect(e.clientX, e.clientY, 0, 0), node: n }); }}
            title={n.path}
          >
            {n.isDir ? (isOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />) : <span style={{ width: 14 }} />}
            {iconFor(n, isOpen)}
            {renaming === n.path ? (
              <input
                className="input"
                autoFocus
                defaultValue={n.name}
                onClick={(e) => e.stopPropagation()}
                onBlur={(e) => doRename(n.path, e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") { e.preventDefault(); doRename(n.path, (e.target as HTMLInputElement).value); }
                  if (e.key === "Escape") { renameSubmitted.current = true; setRenaming(null); }
                }}
              />
            ) : (
              <span className="name">{n.name}</span>
            )}
            {n.path === main && <Star size={12} color="var(--warn)" fill="var(--warn)" />}
            <span className="row-actions">
              <button className="btn ghost icon small" style={{ width: 20, height: 20 }} onClick={(e) => { e.stopPropagation(); setMenu({ anchor: (e.currentTarget as HTMLElement).getBoundingClientRect(), node: n }); }}><MoreVertical size={13} /></button>
            </span>
          </div>
          {n.isDir && isOpen && (
            <>
              {creating && creating.dir === n.path && <CreateRow depth={depth + 1} kind={creating.kind} onDone={doCreate} />}
              {renderNodes(n.children, depth + 1)}
            </>
          )}
        </div>
      );
    });

  return (
    <>
      <div className="panel-head">
        <h3>{t("Files")}</h3>
        <button className="btn ghost icon small" title={t("New file")} onClick={() => setCreating({ dir: selectedDir, kind: "file" })}><FilePlus size={15} /></button>
        <button className="btn ghost icon small" title={t("New folder")} onClick={() => setCreating({ dir: selectedDir, kind: "folder" })}><FolderPlus size={15} /></button>
        <button className="btn ghost icon small" title={t("Upload files")} onClick={async () => {
          const files = await openDialog({ multiple: true, title: t("Add files to the project") });
          if (!files) return;
          try { await api.importPaths(P, selectedDir, (Array.isArray(files) ? files : [files]) as string[]); await refreshTree(); } catch (e) { toast(errMsg(e), "error"); }
        }}><Upload size={15} /></button>
        <button className="btn ghost icon small" title={t("Refresh")} onClick={() => refreshTree()}><RefreshCw size={14} /></button>
      </div>
      <div
        className="panel-body tree"
        onDragOver={(e) => e.preventDefault()}
        onDrop={(e) => {
          e.preventDefault();
          const from = e.dataTransfer.getData("text/vt-path");
          if (from) move(from, "");
          else if (e.dataTransfer.files.length) uploadDropped("", e.dataTransfer.files);
        }}
      >
        {creating && creating.dir === "" && <CreateRow depth={0} kind={creating.kind} onDone={doCreate} />}
        {tree ? renderNodes(tree.children, 0) : <div className="empty"><span className="spinner" /></div>}
      </div>
      {menu && <Menu items={nodeMenu(menu.node)} anchor={menu.anchor} onClose={() => setMenu(null)} />}
    </>
  );
}

function CreateRow({ depth, kind, onDone }: { depth: number; kind: "file" | "folder"; onDone: (name: string) => void }) {
  const submitted = useRef(false);
  const finish = (val: string) => {
    if (submitted.current) return;
    submitted.current = true;
    onDone(val);
  };
  return (
    <div className="tree-row" style={{ paddingLeft: 20 + depth * 14 }}>
      {kind === "folder" ? <Folder size={15} /> : <FileText size={15} />}
      <input
        className="input"
        autoFocus
        placeholder={kind === "folder" ? t("folder name") : t("file name (e.g. chapter2.tex)")}
        onBlur={(e) => finish(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); finish((e.target as HTMLInputElement).value); }
          if (e.key === "Escape") finish("");
        }}
      />
    </div>
  );
}

export function Outline() {
  const activeFile = useStore((s) => s.activeFile);
  const tick = useStore((s) => s.dirtyTick);
  const [docTick, setDocTick] = useState(0);
  const [cursorLine, setCursorLine] = useState(1);
  const [items, setItems] = useState<OutlineItem[]>([]);

  useEffect(() => {
    const bump = (f: string) => {
      if (f === useStore.getState().activeFile) setDocTick((n) => n + 1);
    };
    const u1 = onDocLoaded(bump);
    const u2 = onDocReplaced(bump);
    return () => { u1(); u2(); };
  }, []);

  useEffect(() => {
    const t = window.setTimeout(() => {
      if (!activeFile) return setItems([]);
      const text = currentText(activeFile);
      setItems(text ? parseOutline(text) : []);
    }, 250);
    return () => window.clearTimeout(t);
  }, [activeFile, tick, docTick]);

  useEffect(() => {
    const fn = (e: Event) => setCursorLine((e as CustomEvent<number>).detail);
    window.addEventListener("vt-cursor-line", fn);
    return () => window.removeEventListener("vt-cursor-line", fn);
  }, []);

  const current = useMemo(() => {
    let c = -1;
    items.forEach((it, i) => { if (it.line <= cursorLine) c = i; });
    return c;
  }, [items, cursorLine]);

  const minLevel = items.reduce((m, i) => Math.min(m, i.level), 9);
  return (
    <>
      <div className="panel-head"><h3>{t("File outline")}</h3></div>
      <div className="panel-body" style={{ paddingTop: 4 }}>
        {items.length === 0 ? (
          <div className="empty small">{t("No sections in this file.")}</div>
        ) : items.map((it, i) => (
          <div
            key={i}
            className={`outline-row ${i === current ? "current" : ""}`}
            style={{ paddingLeft: 10 + (it.level - minLevel) * 14 }}
            onClick={() => { const v = getActiveView(); if (v) gotoLine(v, it.line); }}
            title={t("{kind} — line {line}", { kind: it.kind, line: it.line })}
          >
            {it.title}
          </div>
        ))}
      </div>
    </>
  );
}
