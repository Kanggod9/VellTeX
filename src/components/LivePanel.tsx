// Live collaboration UI: share a project, join one, manage members, see who is online and what everyone did.
import { useEffect, useState } from "react";
import { Radio, Copy, RefreshCw, UserMinus, ShieldCheck, LogOut, Users, Eye, Trash2, Undo2, AlertTriangle } from "lucide-react";
import { useStore, rebindCollab } from "../store";
import { errMsg } from "../api";
import { Dialog } from "./ui";
import {
  collabApi, useCollab, usePeerFiles, detachCollab, setStatus, relayLabel, roleLabel, modeLabel, activityText,
  type RelayChoice, type SyncMode, type CollabStatus, type ActivityEntry, type MemberStatus, type MemberRole, type CoHostPerms,
} from "../collab";

const MODES: SyncMode[] = ["mesh", "coHosts", "hostOnly"];

function useDefaultName(): [string, (v: string) => void] {
  const [name, setName] = useState("");
  useEffect(() => {
    collabApi.defaultName().then((n) => setName((cur) => cur || n)).catch(() => {});
  }, []);
  return [name, setName];
}

function linkText(st: CollabStatus): { text: string; ok: boolean } {
  switch (st.link.state) {
    case "online": {
      const n = st.peersOnline;
      if (!n) return { text: st.myRole === "host" ? "Sharing · waiting for collaborators" : "Online · waiting for collaborators", ok: true };
      return { text: `Online · ${n} collaborator${n > 1 ? "s" : ""} connected to this computer`, ok: true };
    }
    case "connecting": return { text: st.mode === "mesh" ? "Connecting to your collaborators…" : `Connecting to ${st.hostName || "the host"}…`, ok: false };
    case "offline": return { text: st.link.detail, ok: false };
    case "removed": return { text: `No longer a member: ${st.link.detail}`, ok: false };
  }
}

/** Members currently online, other than you. */
function othersOnline(st: CollabStatus): number {
  return st.members ? st.members.filter((m) => m.online && m.id !== st.myId).length : st.peersOnline;
}

function fmtTime(ms: number): string {
  const d = new Date(ms);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === today.toDateString() ? time : `${d.toLocaleDateString()} ${time}`;
}

export function ActivityList({ entries }: { entries: ActivityEntry[] }) {
  const [all, setAll] = useState(false);
  const shown = [...entries].sort((a, b) => b.ts - a.ts || b.seq - a.seq).slice(0, all ? undefined : 60);
  if (!entries.length) return <div className="faint small">No activity yet.</div>;
  return (
    <div className="col" style={{ gap: 2 }}>
      <div style={{ maxHeight: 240, overflow: "auto", border: "1px solid var(--border)", borderRadius: 6 }}>
        <table className="small" style={{ width: "100%", borderCollapse: "collapse" }}>
          <tbody>
            {shown.map((e) => (
              <tr key={`${e.actor}:${e.seq}`} style={{ borderBottom: "1px solid var(--border)" }}>
                <td className="mono faint" style={{ padding: "3px 8px", whiteSpace: "nowrap", verticalAlign: "top" }}>
                  {fmtTime(e.ts)}{e.until - e.ts > 60000 ? `–${new Date(e.until).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}` : ""}
                </td>
                <td style={{ padding: "3px 8px", whiteSpace: "nowrap", verticalAlign: "top" }} title={e.actor}><b>{e.name}</b></td>
                <td style={{ padding: "3px 8px", wordBreak: "break-all" }}>{activityText(e)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {entries.length > 60 && <button className="btn ghost small" onClick={() => setAll(!all)}>{all ? "Show recent only" : `Show all ${entries.length}`}</button>}
      <div className="faint small">Edits to one file within two minutes are grouped.</div>
    </div>
  );
}

/** One row of the member list, with the controls this member may use on it. */
function MemberRow({ st, m, file, busy, act }: {
  st: CollabStatus; m: MemberStatus; file: string | null | undefined; busy: boolean;
  act: (fn: () => Promise<CollabStatus>, done?: string) => void;
}) {
  const p = useStore((s) => s.project)!;
  const [confirming, setConfirming] = useState(false);
  const [deleteCopy, setDeleteCopy] = useState(false);
  const me = st.myPerms;
  const isHost = st.myRole === "host";
  const self = m.id === st.myId;
  const target = !self && m.role !== "host";
  const roleOptions: Exclude<MemberRole, "host">[] = !target ? []
    : isHost ? ["coHost", "editor", "viewer"]
    : st.myRole === "coHost" && me.roles && m.role !== "coHost" ? ["editor", "viewer"] : [];
  const canRemove = target && (isHost || (st.myRole === "coHost" && me.remove && m.role !== "coHost"));
  const setPerm = (k: keyof CoHostPerms, v: boolean) => act(() => collabApi.setCoHostPerms(p.path, m.id, { ...m.perms, [k]: v }));
  return (
    <div className="col" style={{ gap: 4, padding: "4px 0", borderBottom: "1px solid var(--border)" }}>
      <div className="row small" style={{ gap: 8 }}>
        <span title={m.online ? "online" : "offline"} style={{ width: 8, height: 8, borderRadius: 4, flexShrink: 0, background: m.online ? "var(--success, #2a9d5b)" : "var(--border)" }} />
        <span>{m.name}{self ? " (you)" : ""}</span>
        <span className="mono faint" title={m.id}>{m.shortId}</span>
        {m.online && !self && file && <span className="faint" title="The file open in their editor">editing <span className="mono">{file}</span></span>}
        <span style={{ flex: 1 }} />
        {roleOptions.length ? (
          <select className="select" style={{ width: "auto", padding: "2px 6px" }} value={m.role} disabled={busy}
            onChange={(e) => act(() => collabApi.setRole(p.path, m.id, e.target.value as Exclude<MemberRole, "host">), `${m.name} is now ${roleLabel(e.target.value)}.`)}>
            {roleOptions.map((r) => <option key={r} value={r}>{roleLabel(r)}</option>)}
          </select>
        ) : <span className="chip">{roleLabel(m.role)}</span>}
        {canRemove && (
          <button className="btn ghost icon small" title="Remove from the project" disabled={busy} onClick={() => setConfirming(true)}><UserMinus size={13} /></button>
        )}
      </div>
      {isHost && m.role === "coHost" && (
        <div className="row small" style={{ gap: 14, paddingLeft: 16 }}>
          <label className="check"><input type="checkbox" checked={m.perms.invite} disabled={busy} onChange={(e) => setPerm("invite", e.target.checked)} /> can invite</label>
          <label className="check"><input type="checkbox" checked={m.perms.remove} disabled={busy} onChange={(e) => setPerm("remove", e.target.checked)} /> can remove</label>
          <label className="check"><input type="checkbox" checked={m.perms.roles} disabled={busy} onChange={(e) => setPerm("roles", e.target.checked)} /> can manage read-only</label>
        </div>
      )}
      {confirming && (
        <div className="col small" style={{ gap: 6, padding: 8, borderRadius: 6, background: "var(--warn-soft)" }}>
          <span><b>Remove {m.name}?</b> They are disconnected and the project key is changed. They can come back only through a new invite link, as a new member. {deleteCopy
            ? "Their copy in their Projects folder is deleted for good as soon as their VellTeX learns of the removal (a copy they saved elsewhere stays)."
            : "Their own copy of the files stays on their computer."}</span>
          {isHost && (
            <label className="check"><input type="checkbox" checked={deleteCopy} disabled={busy} onChange={(e) => setDeleteCopy(e.target.checked)} /> Also delete their copy of the project from their computer</label>
          )}
          <div className="row">
            <button className="btn danger small" disabled={busy} onClick={() => {
              setConfirming(false);
              act(() => collabApi.removeMember(p.path, m.id, isHost && deleteCopy), isHost && deleteCopy ? `${m.name} was removed; their copy will be deleted.` : `${m.name} was removed.`);
            }}>Remove {m.name}</button>
            <button className="btn ghost small" onClick={() => { setConfirming(false); setDeleteCopy(false); }}>Cancel</button>
          </div>
        </div>
      )}
    </div>
  );
}

/** The "Live collaboration" card of the Share dialog. */
export function LiveCollabCard({ onClose }: { onClose: () => void }) {
  const s = useStore();
  const p = s.project!;
  const { status, activity } = useCollab();
  const peerFiles = usePeerFiles();
  const [name, setName] = useDefaultName();
  const [relayMode, setRelayMode] = useState<"public" | "custom" | "off">("public");
  const [relayUrl, setRelayUrl] = useState("https://");
  const [mode, setMode] = useState<SyncMode>("mesh");
  const [busy, setBusy] = useState(false);
  const [inviting, setInviting] = useState<"editor" | "viewer" | null>(null);
  const [lastInvite, setLastInvite] = useState<{ role: "editor" | "viewer"; link: string } | null>(null);

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      s.toast(errMsg(e), "error");
    } finally {
      setBusy(false);
    }
  };
  /** Run a member-management command and show the status it returns. */
  const act = (fn: () => Promise<CollabStatus>, done?: string) => run(async () => {
    setStatus(await fn());
    if (done) s.toast(done, "info");
  });

  const start = () => run(async () => {
    const relay: RelayChoice = relayMode === "custom" ? { custom: relayUrl.trim() } : relayMode;
    await s.saveAll();
    await collabApi.share(p.path, name.trim() || "Host", relay, mode);
    await rebindCollab();
    s.toast("Live sharing started. Copy an invite link for your collaborators.", "success");
  });

  const invite = async (role: "editor" | "viewer") => {
    setInviting(role);
    try {
      const link = await collabApi.invite(p.path, role);
      setLastInvite({ role, link });
      await navigator.clipboard.writeText(link)
        .then(() => s.toast(`${role === "viewer" ? "Read-only" : "Editor"} invite link copied. Send it privately.`, "success"))
        .catch(() => s.toast("Could not copy: select the link below and copy it.", "info"));
    } catch (e) {
      s.toast(errMsg(e), "error");
    } finally {
      setInviting(null);
    }
  };

  const stop = () => {
    const host = status?.myRole === "host";
    s.setDialog({
      kind: "confirm",
      title: host ? "Stop sharing this project?" : "Leave this shared project?",
      okText: host ? "Stop sharing" : "Leave",
      danger: host,
      message: host
        ? "Everyone is disconnected and all invite links stop working; collaborators can no longer sync with each other either. Everyone keeps their copy of the files."
        : "You are disconnected from your collaborators and leave the member list. The folder stays on this computer as an ordinary project.",
      onOk: async () => {
        try {
          await s.saveAll();
          detachCollab();
          await collabApi.stop(p.path, true);
          await rebindCollab();
          s.toast(host ? "Sharing stopped." : "You left the shared project.", "info");
        } catch (e) {
          s.toast(errMsg(e), "error");
        }
      },
    });
  };

  if (!status) {
    return (
      <div className="env-card">
        <div className="row"><Radio size={16} /><b>Live collaboration (peer-to-peer)</b><span className="chip">preview</span></div>
        <p className="small muted">
          Edit this project together in real time, computer to computer, without a cloud account. Text edits merge as you type;
          added or deleted files (figures, data) are sent too. Everyone compiles on their own computer.
        </p>
        <div className="col" style={{ gap: 8 }}>
          <label className="small">Your name (shown to collaborators)
            <input className="input" value={name} onChange={(e) => setName(e.target.value)} />
          </label>
          <label className="small">Connection
            <select className="select" value={relayMode} onChange={(e) => setRelayMode(e.target.value as typeof relayMode)}>
              <option value="public">Direct, with n0's public relay as fallback (works on almost any network)</option>
              <option value="custom">Direct, with my own relay server as fallback</option>
              <option value="off">Direct only: same network, VPN/Tailscale or port forwarding (no third party; the project keeps its port)</option>
            </select>
          </label>
          {relayMode === "custom" && (
            <label className="small">Relay address
              <input className="input mono" value={relayUrl} onChange={(e) => setRelayUrl(e.target.value)} placeholder="https://relay.example.org" />
            </label>
          )}
          <label className="small">Sync mode
            <select className="select" value={mode} onChange={(e) => setMode(e.target.value as SyncMode)}>
              {MODES.map((m) => <option key={m} value={m}>{modeLabel(m)}</option>)}
            </select>
          </label>
          <div className="small faint row" style={{ alignItems: "flex-start" }}>
            <ShieldCheck size={14} style={{ flexShrink: 0, marginTop: 2 }} />
            <span>End-to-end encrypted: QUIC/TLS 1.3 with post-quantum key exchange (X25519MLKEM768) plus a per-project key that changes
              whenever someone is removed. A relay only forwards encrypted packets. Shell-escape is always off while a project is shared.</span>
          </div>
          <div className="row"><button className="btn primary" disabled={busy || !name.trim()} onClick={start}>{busy ? "Starting…" : "Start live sharing"}</button></div>
        </div>
      </div>
    );
  }

  const lt = linkText(status);
  const isHost = status.myRole === "host";
  const me = status.myPerms;
  const viewer = status.myRole === "viewer";
  const pending = status.pendingDeletions.length;
  return (
    <div className="env-card">
      <div className="row"><Radio size={16} style={{ color: lt.ok ? "var(--success, #2a9d5b)" : "var(--warn)" }} /><b>Live collaboration</b>
        <span className="chip">{isHost ? "you are the host" : roleLabel(status.myRole)}</span>
      </div>
      <div className="small" style={{ color: lt.ok ? undefined : "var(--warn)" }}>{lt.text}</div>
      <div className="small faint">
        Sync: {modeLabel(status.mode)} · {relayLabel(status.relay)}{status.relay === "off" && status.port ? ` (UDP port ${status.port})` : ""} · key exchange {status.keyExchange} · you are {status.myName} · {roleLabel(status.myRole)}
      </div>
      {viewer && (
        <div className="small row" style={{ marginTop: 6 }}><Eye size={14} /><span>You have read-only access: you can read, copy and compile, but not edit the shared files.</span></div>
      )}
      {pending > 0 && (
        <div className="small row" style={{ marginTop: 6, color: "var(--warn)" }}>
          <AlertTriangle size={14} /><span>{pending} file{pending > 1 ? "s were" : " was"} deleted here while VellTeX was closed.</span>
          <button className="btn small" onClick={() => s.setDialog({ kind: "collabDeletions" })}>Decide…</button>
        </div>
      )}

      {me.invite && (
        <div className="col" style={{ gap: 6, marginTop: 10 }}>
          <div className="small"><b>Invite links</b> — anyone with a link can join, so send it privately.</div>
          <div className="row" style={{ flexWrap: "wrap" }}>
            <button className="btn small" disabled={!!inviting} onClick={() => invite("editor")}>
              {inviting === "editor" ? <span className="spinner" /> : <Copy size={13} />} Copy editor invite
            </button>
            <button className="btn small" disabled={!!inviting} onClick={() => invite("viewer")}>
              {inviting === "viewer" ? <span className="spinner" /> : <Eye size={13} />} Copy read-only invite
            </button>
            <button className="btn ghost small" disabled={busy || !!inviting} title="Invite links made so far stop working; members stay members"
              onClick={() => act(() => collabApi.renewInvites(p.path), "Invite links renewed; the old ones no longer work.").then(() => setLastInvite(null))}>
              <RefreshCw size={13} /> Renew links
            </button>
          </div>
          {lastInvite && (
            <textarea className="input mono" rows={2} readOnly value={lastInvite.link} onFocus={(e) => e.target.select()} style={{ fontSize: 11 }}
              title={lastInvite.role === "viewer" ? "Read-only invite" : "Editor invite"} />
          )}
          <div className="small faint">Renew links if one may have reached the wrong person: links made so far stop working, members stay.</div>
        </div>
      )}

      <div className="col" style={{ gap: 4, marginTop: 10 }}>
        <label className="small"><b>Sync mode</b>
          {isHost ? (
            <select className="select" value={status.mode} disabled={busy}
              onChange={(e) => act(() => collabApi.setMode(p.path, e.target.value as SyncMode), "Sync mode changed.")}>
              {MODES.map((m) => <option key={m} value={m}>{modeLabel(m)}</option>)}
            </select>
          ) : <div className="muted">{modeLabel(status.mode)} (chosen by the host)</div>}
        </label>
      </div>

      <div className="col" style={{ gap: 2, marginTop: 10 }}>
        <div className="small row"><Users size={14} /><b>Members</b></div>
        {status.members === null
          ? <div className="small faint">The host has hidden the member list from read-only members.</div>
          : status.members.map((m) => <MemberRow key={m.id} st={status} m={m} file={peerFiles.get(m.id)} busy={busy} act={act} />)}
      </div>

      {me.roles && (
        <div className="col" style={{ gap: 4, marginTop: 10 }}>
          <div className="small"><b>Read-only members can see</b></div>
          <div className="row small" style={{ gap: 14 }}>
            <label className="check"><input type="checkbox" checked={status.viewerPerms.activity} disabled={busy}
              onChange={(e) => act(() => collabApi.setViewerPerms(p.path, { ...status.viewerPerms, activity: e.target.checked }))} /> activity record</label>
            <label className="check"><input type="checkbox" checked={status.viewerPerms.members} disabled={busy}
              onChange={(e) => act(() => collabApi.setViewerPerms(p.path, { ...status.viewerPerms, members: e.target.checked }))} /> member list</label>
          </div>
        </div>
      )}

      <div className="col" style={{ gap: 4, marginTop: 10 }}>
        <div className="small"><b>Activity</b></div>
        {status.canSeeActivity ? <ActivityList entries={activity} /> : <div className="small faint">The host has hidden the activity record from read-only members.</div>}
      </div>

      <div className="row" style={{ marginTop: 10 }}>
        <button className="btn small" onClick={stop}><LogOut size={13} /> {isHost ? "Stop sharing" : "Leave project"}</button>
        <span style={{ flex: 1 }} />
        <button className="btn ghost small" onClick={onClose}>Close</button>
      </div>
    </div>
  );
}

/** Files deleted on this computer while VellTeX was closed: restore them, or delete them for everyone. */
export function DeletionsDialog({ onClose }: { onClose: () => void }) {
  const s = useStore();
  const p = s.project;
  const status = useCollab((c) => c.status);
  const [busy, setBusy] = useState<string | null>(null);
  const files = status?.pendingDeletions ?? [];
  const viewer = status?.myRole === "viewer";

  const resolve = async (list: string[], action: "restore" | "delete") => {
    if (!p) return;
    setBusy(list.length > 1 ? "*" : list[0]);
    try {
      let st: CollabStatus | null = null;
      for (const f of list) st = await collabApi.resolveDeletion(p.path, f, action);
      if (st) setStatus(st);
      if (st && !st.pendingDeletions.length) onClose();
    } catch (e) {
      s.toast(errMsg(e), "error");
    } finally {
      setBusy(null);
    }
  };

  return (
    <Dialog title="Files deleted while VellTeX was closed" onClose={onClose} size="medium" footer={<>
      <button className="btn" onClick={onClose}>Decide later</button>
      {files.length > 1 && <button className="btn" disabled={!!busy} onClick={() => resolve(files, "restore")}>Restore all</button>}
      {files.length > 1 && !viewer && <button className="btn danger" disabled={!!busy} onClick={() => resolve(files, "delete")}>Delete all for everyone</button>}
    </>}>
      <div className="col" style={{ gap: 10 }}>
        <p className="small muted" style={{ margin: 0 }}>
          These files were deleted on this computer while VellTeX was closed, but they still exist for your collaborators.
          Restore them here, or delete them for everyone. Each decision is recorded in the project's activity record.
          {viewer ? " As a read-only member you can only restore them." : ""}
        </p>
        {files.length === 0 ? <div className="small faint">Nothing left to decide.</div> : (
          <div className="col" style={{ gap: 0, maxHeight: "50vh", overflow: "auto", border: "1px solid var(--border)", borderRadius: 6 }}>
            {files.map((f) => (
              <div key={f} className="row small" style={{ gap: 8, padding: "4px 8px", borderBottom: "1px solid var(--border)" }}>
                <span className="mono" style={{ wordBreak: "break-all" }}>{f}</span>
                <span style={{ flex: 1 }} />
                {busy === f && <span className="spinner" />}
                <button className="btn small" disabled={!!busy} onClick={() => resolve([f], "restore")}><Undo2 size={13} /> Restore</button>
                {!viewer && <button className="btn ghost small" disabled={!!busy} onClick={() => resolve([f], "delete")}><Trash2 size={13} /> Delete for everyone</button>}
              </div>
            ))}
          </div>
        )}
      </div>
    </Dialog>
  );
}

/** Join a shared project from an invite link (from the projects page). */
export function JoinDialog({ onClose }: { onClose: () => void }) {
  const s = useStore();
  const [ticket, setTicket] = useState("");
  const [name, setName] = useDefaultName();
  const [busy, setBusy] = useState(false);
  const join = async () => {
    setBusy(true);
    try {
      const root = await collabApi.join(ticket.trim(), name.trim() || "Guest");
      onClose();
      await s.openProject(root);
      if (useCollab.getState().status?.myRole === "viewer") s.toast("Joined as read-only: you can read, copy and compile the project, but not edit it.", "success");
      else s.toast("Joined. Edits now sync live with your collaborators.", "success");
    } catch (e) {
      s.toast(errMsg(e), "error");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog title="Join a shared project" onClose={onClose} size="medium" footer={<>
      <button className="btn" onClick={onClose}>Cancel</button>
      <button className="btn primary" disabled={busy || !ticket.trim().startsWith("velltex-collab:") || !name.trim()} onClick={join}>{busy ? "Joining… (waiting for the project)" : "Join"}</button>
    </>}>
      <div className="col" style={{ gap: 10 }}>
        <p className="small muted">Paste the invite link you received. The project is copied into a new folder in your projects folder and stays in sync while you and your collaborators are online. If the host ever removes you, they can have that copy deleted too.</p>
        <label className="small">Invite link
          <textarea className="input mono" rows={4} autoFocus value={ticket} onChange={(e) => setTicket(e.target.value)} placeholder="velltex-collab:…" style={{ fontSize: 11 }} />
        </label>
        <label className="small">Your name (shown to collaborators)
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <div className="small faint row" style={{ alignItems: "flex-start" }}><ShieldCheck size={14} style={{ flexShrink: 0, marginTop: 2 }} />
          <span>The connection is end-to-end encrypted with a post-quantum key exchange. Shell-escape stays off in shared projects.</span></div>
      </div>
    </Dialog>
  );
}

/** Small status chips for the editor toolbar. */
export function LiveChip() {
  const status = useCollab((c) => c.status);
  const setDialog = useStore((s) => s.setDialog);
  if (!status) return null;
  const ok = status.link.state === "online";
  const pending = status.pendingDeletions.length;
  const label = status.link.state === "removed" ? " · removed" : ok ? ` · ${othersOnline(status)} online` : status.link.state === "connecting" ? " · connecting" : " · offline";
  return (
    <>
      <button className="btn ghost small" title="Live collaboration" onClick={() => setDialog({ kind: "share" })}
        style={{ color: ok ? undefined : "var(--warn)" }}>
        <Radio size={14} /> Live{label}
      </button>
      {status.myRole === "viewer" && (
        <span className="chip" title="You have read-only access to this shared project"><Eye size={12} /> Read-only</span>
      )}
      {pending > 0 && (
        <button className="btn ghost small" style={{ color: "var(--warn)" }} title="Files deleted here while VellTeX was closed"
          onClick={() => setDialog({ kind: "collabDeletions" })}>
          <AlertTriangle size={14} /> {pending} deleted
        </button>
      )}
    </>
  );
}
