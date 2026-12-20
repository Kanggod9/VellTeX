// Live collaboration (src-tauri/src/collab): the editor's side.
//
// The Rust backend owns the shared document (a Yjs-compatible CRDT), the member list, the network
// and the disk. The window keeps a mirror Y.Doc of the open project: CodeMirror edits go into it
// (y-codemirror), its updates go to Rust (`collab_push`), and updates from collaborators arrive as
// `collab-update` events. Text files of a shared project are written by Rust, never saved by the
// window. Cursors and "who has which file open" travel as Yjs awareness, relayed by Rust.
import * as Y from "yjs";
import { Awareness, applyAwarenessUpdate, encodeAwarenessUpdate, removeAwarenessStates } from "y-protocols/awareness";
import { yCollab, yUndoManagerKeymap, ySyncAnnotation } from "y-codemirror.next";
import { EditorState, Prec, Transaction, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { t } from "./i18n";

export type RelayChoice = "public" | "off" | { custom: string };
export type SyncMode = "mesh" | "coHosts" | "hostOnly";
export type MemberRole = "host" | "coHost" | "editor" | "viewer";
export interface CoHostPerms { invite: boolean; remove: boolean; roles: boolean }
export interface ViewerPerms { activity: boolean; members: boolean }
export interface MemberStatus { id: string; shortId: string; name: string; role: MemberRole; perms: CoHostPerms; online: boolean; added: number }
export type Link =
  | { state: "online" }          // connected to at least one member (or hosting)
  | { state: "connecting" }
  | { state: "offline"; detail: string }
  | { state: "removed"; detail: string };  // refused / removed: no retry
export interface CollabStatus {
  root: string; shareId: string; projectName: string;
  myName: string; myId: string; myRole: MemberRole;
  /** Effective permissions (host: all true; editors/viewers: all false). */
  myPerms: CoHostPerms;
  hostId: string; hostName: string;
  mode: SyncMode; relay: RelayChoice; link: Link;
  /** Members currently connected to this computer. */
  peersOnline: number;
  /** null when hidden from a read-only member. */
  members: MemberStatus[] | null;
  viewerPerms: ViewerPerms;
  canSeeActivity: boolean;
  /** Files deleted on this computer while VellTeX was closed, awaiting a decision. */
  pendingDeletions: string[];
  /** e.g. "X25519MLKEM768" */
  keyExchange: string;
  keyEpoch: number; rosterVersion: number;
  /** UDP port of this project on this computer (the same after every restart). */
  port: number | null;
}
export interface ActivityEntry {
  actor: string; seq: number; ts: number; until: number; name: string;
  action: string; path: string | null; subject: string | null; subjectName: string | null; detail: string | null;
}

export const collabApi = {
  defaultName: () => invoke<string>("collab_default_name"),
  status: (path: string) => invoke<CollabStatus | null>("collab_status", { path }),
  resume: (path: string) => invoke<CollabStatus | null>("collab_resume", { path }),
  share: (path: string, name: string, relay: RelayChoice, mode: SyncMode) => invoke<CollabStatus>("collab_share", { path, name, relay, mode }),
  join: (ticket: string, name: string) => invoke<string>("collab_join", { ticket, name }),
  stop: (path: string, forget: boolean) => invoke<void>("collab_stop", { path, forget }),
  state: (path: string) => invoke<string>("collab_state", { path }),
  push: (path: string, update: string) => invoke<void>("collab_push", { path, update }),
  flush: (path: string) => invoke<void>("collab_flush", { path }),
  awareness: (path: string, update: string) => invoke<void>("collab_awareness", { path, update }),
  invite: (path: string, role: "editor" | "viewer") => invoke<string>("collab_invite", { path, role }),
  renewInvites: (path: string) => invoke<CollabStatus>("collab_renew_invites", { path }),
  /** `deleteCopy` (host only): the removed member's app also deletes its copy of the project. */
  removeMember: (path: string, id: string, deleteCopy = false) => invoke<CollabStatus>("collab_remove_member", { path, id, deleteCopy }),
  setRole: (path: string, id: string, role: Exclude<MemberRole, "host">) => invoke<CollabStatus>("collab_set_role", { path, id, role }),
  setCoHostPerms: (path: string, id: string, perms: CoHostPerms) => invoke<CollabStatus>("collab_set_cohost_perms", { path, id, perms }),
  setViewerPerms: (path: string, perms: ViewerPerms) => invoke<CollabStatus>("collab_set_viewer_perms", { path, perms }),
  setMode: (path: string, mode: SyncMode) => invoke<CollabStatus>("collab_set_mode", { path, mode }),
  resolveDeletion: (path: string, file: string, action: "restore" | "delete") => invoke<CollabStatus>("collab_resolve_deletion", { path, file, action }),
  activity: (path: string) => invoke<ActivityEntry[]>("collab_activity", { path }),
};

/** A collaborator seen through awareness: which member, and the file they have open. */
export interface PeerPresence { id: string; name: string; file: string | null; color: string }

/** Status, activity and presence of the open project's session, for the UI. */
export const useCollab = create<{ status: CollabStatus | null; activity: ActivityEntry[]; peers: PeerPresence[] }>(
  () => ({ status: null, activity: [], peers: [] }),
);

function toB64(u: Uint8Array): string {
  let s = "";
  for (let i = 0; i < u.length; i += 0x8000) s += String.fromCharCode(...u.subarray(i, i + 0x8000));
  return btoa(s);
}

function fromB64(b: string): Uint8Array {
  const s = atob(b);
  const u = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) u[i] = s.charCodeAt(i);
  return u;
}

/** The same folder or file, however its path is spelled (slashes, letter case). */
export const samePath = (a: string, b: string) => a.replace(/\\/g, "/").toLowerCase() === b.replace(/\\/g, "/").toLowerCase();

/** Of the files deleted here while VellTeX was closed that still await a decision (`pending`),
 *  the one a file name from the LaTeX log refers to, if any (including extensionless `\includegraphics`). */
export function heldFile(file: string, pending: readonly string[]): string | null {
  const norm = (p: string) => p.replace(/\\/g, "/").replace(/^(\.\/)+/, "").normalize("NFC").toLowerCase();
  const f = norm(file);
  const exact = pending.find((p) => norm(p) === f);
  if (exact) return exact;
  if (!/\.[^/]+$/.test(f)) {
    return pending.find((p) => norm(p).replace(/\.(tex|ltx|sty|cls|bib|png|jpe?g|pdf|eps|svg|webp|gif|bmp|tiff?)$/, "") === f) ?? null;
  }
  return null;
}

const FROM_RUST = "velltex-rust";
/** Origin of awareness updates from collaborators: never sent back. */
const REMOTE = "remote";

/** Cursor colors that read on both the light and the dark theme. */
const CURSOR_COLORS = ["#e5484d", "#f76b15", "#2f9e44", "#0b84e3", "#8e4ec6", "#d6409f", "#12a594", "#b08800"];

/** A stable cursor color for a member id. */
export function memberColor(id: string): { color: string; colorLight: string } {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) >>> 0;
  const color = CURSOR_COLORS[h % CURSOR_COLORS.length];
  return { color, colorLight: `${color}33` };
}

/** Collaborators in awareness states (not this window), one per member, with the file they have open. */
export function peersFromStates(states: Map<number, Record<string, unknown>>, selfClient: number, selfId?: string): PeerPresence[] {
  const byId = new Map<string, PeerPresence>();
  for (const [client, st] of states) {
    if (client === selfClient) continue;
    const user = st.user as { id?: unknown; name?: unknown; color?: unknown } | undefined;
    if (!user || typeof user.id !== "string" || user.id === selfId) continue;
    const file = typeof st.file === "string" ? st.file : null;
    const prev = byId.get(user.id);
    // A member may briefly have two windows' states (e.g. after a reconnect): prefer one with a file.
    if (prev && (prev.file || !file)) continue;
    byId.set(user.id, { id: user.id, name: typeof user.name === "string" ? user.name : "", file, color: typeof user.color === "string" ? user.color : memberColor(user.id).color });
  }
  return [...byId.values()];
}

/** The file each online collaborator has open, by member id (from awareness). */
export function usePeerFiles(): Map<string, string | null> {
  const peers = useCollab((c) => c.peers);
  return new Map(peers.map((p) => [p.id, p.file]));
}

interface Live {
  root: string;
  doc: Y.Doc;
  files: Y.Map<unknown>;
  undo: Map<string, Y.UndoManager>;
  queue: Promise<void>;
  awareness: Awareness;
  /** Sends our awareness changes to Rust. */
  sendAwareness: (changes: { added: number[]; updated: number[]; removed: number[] }, origin: unknown) => void;
}

let live: Live | null = null;
let listenPromise: Promise<void> | null = null;
let attachSeq = 0;
/** The file open in the editor, announced to collaborators. */
let currentFile: string | null = null;

export interface CollabHooks {
  /** Collaborators changed files on disk. */
  filesWritten: (paths: string[]) => void;
  /** The shared document changed remotely. */
  remoteEdit: () => void;
  /** A file was newly ingested into the shared Y.Doc (e.g. created or renamed on disk). */
  fileShared?: (file: string) => void;
  /** This member became read-only, or could edit again. */
  readOnlyChanged: (readOnly: boolean) => void;
  /** The host removed this member and had this copy deleted: close the project without saving
   *  (nothing may be written to its folder any more). `detail` says who removed it. */
  wiped: (detail: string) => void;
  /** Files here not shared: the project has the same name in another spelling (letter case or
   *  accents), which is one file on Windows and macOS. */
  notShared: (files: { file: string; shared: string }[]) => void;
}
let hooks: CollabHooks | null = null;

const isViewer = (st: CollabStatus | null) => st?.myRole === "viewer";

/** Whether the open project is shared with this member read-only. */
export function collabReadOnly(): boolean {
  return !!live && isViewer(useCollab.getState().status);
}

function mergeActivity(cur: ActivityEntry[], add: ActivityEntry[]): ActivityEntry[] {
  const m = new Map(cur.map((x) => [`${x.actor}:${x.seq}`, x]));
  for (const x of add) m.set(`${x.actor}:${x.seq}`, x);
  return [...m.values()].sort((a, b) => a.ts - b.ts || a.seq - b.seq);
}

function ensureListeners(): Promise<void> {
  if (listenPromise) return listenPromise;
  listenPromise = (async () => {
    await listen<{ root: string; update: string }>("collab-update", (e) => {
      if (live && samePath(e.payload.root, live.root)) {
        Y.applyUpdate(live.doc, fromB64(e.payload.update), FROM_RUST);
        hooks?.remoteEdit();
      }
    });
    await listen<{ root: string }>("collab-changed", (e) => {
      if (live && samePath(e.payload.root, live.root)) refreshStatus().catch(() => {});
    });
    await listen<{ root: string; entries: ActivityEntry[] }>("collab-activity", (e) => {
      if (!live || !samePath(e.payload.root, live.root)) return;
      useCollab.setState({ activity: mergeActivity(useCollab.getState().activity, e.payload.entries) });
    });
    await listen<{ root: string; paths: string[] }>("collab-files", (e) => {
      if (live && samePath(e.payload.root, live.root)) hooks?.filesWritten(e.payload.paths);
    });
    await listen<{ root: string; files: { file: string; shared: string }[] }>("collab-not-shared", (e) => {
      if (live && samePath(e.payload.root, live.root)) hooks?.notShared(e.payload.files);
    });
    await listen<{ root: string; detail: string; done: boolean }>("collab-wiped", (e) => {
      // Deleted: the projects page lists it no more.
      if (e.payload.done) window.dispatchEvent(new Event("vt-projects-changed"));
      if (e.payload.done || !live || !samePath(e.payload.root, live.root)) return;
      const h = hooks;
      detachCollab();
      h?.wiped(e.payload.detail);
    });
    await listen<{ root: string; update: string }>("collab-awareness", (e) => {
      if (live && samePath(e.payload.root, live.root)) {
        try {
          applyAwarenessUpdate(live.awareness, fromB64(e.payload.update), REMOTE);
        } catch (err) {
          console.error("collab awareness update rejected", err);
        }
      }
    });
  })().catch((e) => {
    listenPromise = null;
    throw e;
  });
  return listenPromise;
}

/** Re-fetch the session status (after `collab-changed`, or after an action of ours). */
export async function refreshStatus() {
  if (!live) return;
  const l = live;
  const st = await collabApi.status(l.root);
  if (live === l) setStatus(st);
}

/** Show a new status, and react to what changed for this member (read-only, name). */
export function setStatus(st: CollabStatus | null) {
  const before = useCollab.getState().status;
  useCollab.setState({ status: st });
  const l = live;
  if (!l || !st) return;
  const user = l.awareness.getLocalState()?.user as { name?: string; id?: string } | undefined;
  if (user && (user.name !== st.myName || user.id !== st.myId)) l.awareness.setLocalStateField("user", { name: st.myName, id: st.myId, ...memberColor(st.myId) });
  if (before && isViewer(before) !== isViewer(st)) hooks?.readOnlyChanged(isViewer(st));
  // Activity may have become visible (or hidden) for a read-only member.
  if (before && before.canSeeActivity !== st.canSeeActivity) {
    if (!st.canSeeActivity) useCollab.setState({ activity: [] });
    else collabApi.activity(l.root).then((a) => { if (live === l) useCollab.setState({ activity: mergeActivity([], a) }); }).catch(() => {});
  }
  // When the host hides the member list from read-only members, clear remote cursors immediately.
  if (st.members === null) {
    const remoteClients = [...l.awareness.getStates().keys()].filter((id) => id !== l.doc.clientID);
    if (remoteClients.length) removeAwarenessStates(l.awareness, remoteClients, REMOTE);
    useCollab.setState({ peers: [] });
  }
}

/**
 * Bind the open project to its collaboration session (resuming a saved one). Returns whether
 * the project is shared.
 */
export async function attachCollab(root: string, h: CollabHooks): Promise<boolean> {
  const seq = ++attachSeq;
  await ensureListeners();
  if (seq !== attachSeq) return false;
  detachCollab(false);
  const st = await collabApi.resume(root);
  if (seq !== attachSeq || !st) return false;
  const doc = new Y.Doc();
  const awareness = new Awareness(doc);
  const sendAwareness = ({ added, updated, removed }: { added: number[]; updated: number[]; removed: number[] }, origin: unknown) => {
    // Only our own state goes out; collaborators' states (and their timeouts) are theirs to send.
    if (origin === REMOTE || origin === "timeout") return;
    const changed = added.concat(updated, removed);
    if (!changed.length) return;
    collabApi.awareness(root, toB64(encodeAwarenessUpdate(awareness, changed))).catch(() => {});
  };
  const l: Live = { root, doc, files: doc.getMap("files"), undo: new Map(), queue: Promise.resolve(), awareness, sendAwareness };
  live = l;
  hooks = h;
  try {
    const stateB64 = await collabApi.state(root);
    if (seq !== attachSeq || live !== l) {
      awareness.destroy();
      doc.destroy();
      return false;
    }
    Y.applyUpdate(doc, fromB64(stateB64), FROM_RUST);
  } catch (e) {
    if (live === l) detachCollab();
    else {
      awareness.destroy();
      doc.destroy();
    }
    throw e;
  }
  l.files.observe((ev) => {
    if (live !== l) return;
    for (const [k, change] of ev.changes.keys) {
      if (change.action === "add" && l.files.get(k) instanceof Y.Text) {
        hooks?.fileShared?.(k);
      }
    }
  });
  doc.on("update", (update: Uint8Array, origin: unknown) => {
    if (origin === FROM_RUST) return;
    // Read-only members never send edits (Rust would refuse them anyway).
    if (isViewer(useCollab.getState().status)) return;
    // Keep the order of updates: each push waits for the previous one.
    l.queue = l.queue.then(() => collabApi.push(root, toB64(update))).catch((err) => console.error("collab push failed", err));
  });
  awareness.on("update", sendAwareness);
  awareness.on("change", () => {
    if (live !== l) return;
    const me = useCollab.getState().status?.myId;
    useCollab.setState({ peers: peersFromStates(awareness.getStates(), doc.clientID, me) });
  });
  useCollab.setState({ status: st, peers: peersFromStates(awareness.getStates(), doc.clientID, st.myId) });
  awareness.setLocalState({ user: { name: st.myName, id: st.myId, ...memberColor(st.myId) }, file: currentFile });
  const activity = st.canSeeActivity ? await collabApi.activity(root).catch(() => []) : [];
  if (seq === attachSeq && live === l) useCollab.setState({ activity: mergeActivity([], activity) });
  return true;
}

export function detachCollab(bumpSeq = true) {
  if (bumpSeq) ++attachSeq;
  const l = live;
  if (l) {
    // Tell collaborators right away that our cursor is gone (rather than after their 30 s timeout).
    removeAwarenessStates(l.awareness, [l.doc.clientID], "local");
    l.awareness.off("update", l.sendAwareness);
    l.awareness.destroy();
    for (const u of l.undo.values()) u.destroy();
    l.doc.destroy();
  }
  live = null;
  hooks = null;
  if (bumpSeq) currentFile = null;
  useCollab.setState({ status: null, activity: [], peers: [] });
}

/** Announce the file open in the editor (null: none) to collaborators. */
export function setAwarenessFile(file: string | null) {
  currentFile = file;
  const a = live?.awareness;
  if (!a || !a.getLocalState()) return;
  if (a.getLocalState()?.file === file) return;
  // The cursor belonged to the previous file's text.
  a.setLocalState({ ...a.getLocalState(), file, cursor: null });
}

/** Wait until the window's edits have reached Rust, and Rust has written them to disk. */
export async function flushCollab(): Promise<void> {
  if (!live) return;
  const l = live;
  await l.queue;
  await collabApi.flush(l.root);
}

export function isCollabActive(root: string): boolean {
  return !!live && samePath(live.root, root);
}

/** The shared text of a file of the open project, if it is shared. */
export function collabText(root: string, file: string): Y.Text | null {
  if (!live || !samePath(live.root, root)) return null;
  const exact = live.files.get(file);
  if (exact instanceof Y.Text) return exact;
  for (const [k, v] of live.files.entries()) {
    if (v instanceof Y.Text && samePath(k, file)) return v;
  }
  return null;
}

export function isCollabFile(root: string, file: string): boolean {
  return collabText(root, file) !== null;
}

function undoManager(file: string, text: Y.Text): Y.UndoManager {
  const l = live!;
  let u = l.undo.get(file);
  if (u && !u.scope.includes(text)) {
    u.destroy();
    u = undefined;
  }
  if (!u) {
    u = new Y.UndoManager(text);
    l.undo.set(file, u);
  }
  return u;
}

/** For read-only members: the text can be selected and copied, never changed, except by
 *  collaborators' edits arriving through the shared document. */
export const readOnlyExtension: Extension = [
  EditorState.readOnly.of(true),
  EditorView.editable.of(false),
  // Also blocks programmatic edits (toolbar buttons, snippets, agent tools).
  EditorState.changeFilter.of((tr) => tr.annotation(ySyncAnnotation) !== undefined),
];

/** CodeMirror extensions binding an editor state to a shared file (undo only undoes your own
 *  edits; collaborators' cursors and selections are shown). */
export function collabExtension(file: string, text: Y.Text): Extension {
  return [
    // Keep remote collaborator edits out of CodeMirror's local history (used by Vim `u`/`Ctrl-r`).
    EditorState.transactionExtender.of((tr) => (tr.annotation(ySyncAnnotation) !== undefined ? { annotations: Transaction.addToHistory.of(false) } : null)),
    yCollab(text, live?.awareness ?? null, { undoManager: undoManager(file, text) }),
    Prec.highest(keymap.of(yUndoManagerKeymap)),
  ];
}

/**
 * Apply text changes (offsets into the shared text, in any order) to a shared file directly, for
 * edits that do not come through its editor (AI agents, files open in a background tab). They
 * reach collaborators like typed edits and can be undone like them. Returns false if not shared.
 */
export function editShared(root: string, file: string, changes: readonly { from: number; to: number; insert: string }[]): boolean {
  const t = collabText(root, file);
  if (!t) return false;
  if (collabReadOnly()) throw new Error(readOnlyMessage());
  undoManager(file, t); // track these edits for undo even if the file was never open
  const sorted = [...changes].sort((a, b) => b.from - a.from);
  t.doc!.transact(() => {
    for (const c of sorted) {
      if (c.to > c.from) t.delete(c.from, c.to - c.from);
      if (c.insert) t.insert(c.from, c.insert);
    }
  });
  return true;
}

/** Undo (or redo) up to `steps` of this computer's edits to a shared file. Returns how many were
 *  undone, or null if the file is not shared. */
export function undoShared(root: string, file: string, redo: boolean, steps: number): number | null {
  const t = collabText(root, file);
  if (!t) return null;
  if (collabReadOnly()) throw new Error(readOnlyMessage());
  const u = undoManager(file, t);
  let n = 0;
  while (n < steps && (redo ? u.redoStack.length : u.undoStack.length) > 0) {
    if (redo) u.redo();
    else u.undo();
    n++;
  }
  return n;
}

/** Why a read-only member's change is refused. */
export function readOnlyMessage(): string {
  return "This project is shared with you read-only: you can read, search and compile it, but not change it. Ask the host to make you an editor.";
}

/** Undo/redo for the toolbar buttons: own edits only, in shared files. Returns false if not shared. */
export function collabUndo(root: string, file: string, redo = false): boolean {
  const t = collabText(root, file);
  if (!t) return false;
  if (collabReadOnly()) return true;
  const u = undoManager(file, t);
  if (redo) u.redo();
  else u.undo();
  return true;
}

export function relayLabel(r: RelayChoice): string {
  if (r === "public") return t("Public relay (n0)");
  if (r === "off") return t("Direct only (no relay)");
  return t("Own relay: {url}", { url: r.custom });
}

export function roleLabel(r: MemberRole | string): string {
  switch (r) {
    case "host": return t("host");
    case "coHost": return t("co-host");
    case "editor": return t("editor");
    case "viewer": return t("read-only");
    default: return r;
  }
}

/** Long description of a sync mode, for the select. */
export function modeLabel(m: SyncMode | string): string {
  switch (m) {
    case "mesh": return t("Everyone syncs with everyone (works while the host is offline)");
    case "coHosts": return t("Through the host and co-hosts");
    case "hostOnly": return t("Through the host only");
    default: return m;
  }
}

/** Short description of a sync mode, for sentences. */
export function modeText(m: SyncMode | string): string {
  switch (m) {
    case "mesh": return t("everyone syncs with everyone");
    case "coHosts": return t("through host and co-hosts");
    case "hostOnly": return t("through the host only");
    default: return m;
  }
}

const listText = (detail: string | null, names: Record<string, string>) => {
  const parts = (detail ?? "").split(",").map((x) => x.trim()).filter((x) => x && x !== "none");
  return parts.length ? parts.map((x) => names[x] ?? x).join(", ") : t("none");
};

/** What an activity entry's actor did (the actor's name goes before it). */
export function activityText(e: ActivityEntry): string {
  const file = e.path ?? "";
  const who = e.subjectName || (e.subject ? e.subject.slice(0, 8) : t("a member"));
  switch (e.action) {
    case "shared": return t("started sharing the project");
    case "stopped-sharing": return t("stopped sharing");
    case "online": return t("came online");
    case "offline": return t("went offline");
    case "left": return t("left the project");
    case "admitted":
      if (!e.detail) return t("admitted {who}", { who });
      return t("admitted {who} as {role}", { who, role: e.detail === "viewer" ? t("read-only member") : roleLabel(e.detail) });
    case "removed": return e.detail === "copy-deleted" ? t("removed {who} and had their copy deleted", { who }) : t("removed {who}", { who });
    case "role": return t("changed {who} to {role}", { who, role: roleLabel(e.detail ?? "") });
    case "cohost-perms":
      return t("changed {who}'s co-host permissions ({list})", { who, list: listText(e.detail, { invite: t("invite"), remove: t("remove"), roles: t("manage read-only") }) });
    case "viewer-perms":
      return t("changed what read-only members see ({list})", { list: listText(e.detail, { activity: t("activity record"), members: t("member list") }) });
    case "mode": return t("switched sync mode to {mode}", { mode: modeText(e.detail ?? "") });
    case "invites-renewed": return t("renewed the invite links");
    case "edited": return t("edited {file}", { file });
    case "added": return t("added {file}", { file });
    case "deleted": return t("deleted {file}", { file });
    case "restored": return t("restored {file} (it had been deleted on their computer while VellTeX was closed)", { file });
    case "deleted-offline": return t("deleted {file} for everyone (deleted while VellTeX was closed)", { file });
    default: return e.path ? `${e.action} ${e.path}` : e.action;
  }
}

/** A whole sentence for an activity entry, e.g. "Ann edited main.tex". */
export function activitySentence(e: ActivityEntry): string {
  return `${e.name} ${activityText(e)}`;
}
