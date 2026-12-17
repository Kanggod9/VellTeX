// Small shared UI primitives: dropdown menus, dialogs, splitters.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { kbd } from "../platform";
import { currentLocale, t } from "../i18n";

export interface MenuItem {
  label?: string;
  icon?: ReactNode;
  keys?: string;
  onClick?: () => void;
  disabled?: boolean;
  checked?: boolean;
  divider?: boolean;
  heading?: string;
}

export function Menu({ items, anchor, onClose, align = "left", triggerRef }: { items: MenuItem[]; anchor: DOMRect; onClose: () => void; align?: "left" | "right"; triggerRef?: React.RefObject<HTMLElement | null> }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: anchor.left, top: anchor.bottom + 4 });
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const w = el.offsetWidth, h = el.offsetHeight;
    let left = align === "right" ? anchor.right - w : anchor.left;
    left = Math.max(4, Math.min(left, window.innerWidth - w - 4));
    let top = anchor.bottom + 4;
    if (top + h > window.innerHeight - 4) top = Math.max(4, anchor.top - h - 4);
    setPos({ left, top });
  }, [anchor, align]);
  useEffect(() => {
    const down = (e: MouseEvent) => {
      const t = e.target as Node;
      if (ref.current?.contains(t) || triggerRef?.current?.contains(t)) return;
      onClose();
    };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("mousedown", down, true);
    window.addEventListener("keydown", key, true);
    return () => { window.removeEventListener("mousedown", down, true); window.removeEventListener("keydown", key, true); };
  }, [onClose, triggerRef]);
  // Portal to <body> so the menu never inherits styles (e.g. the white text of the green Recompile button).
  return createPortal(
    <div className="menu" ref={ref} style={{ left: pos.left, top: pos.top }} role="menu">
      {items.map((it, i) =>
        it.divider ? <div key={i} className="divider" /> :
        it.heading ? <div key={i} className="label">{it.heading}</div> : (
          <div
            key={i}
            role="menuitem"
            className={`item ${it.disabled ? "disabled" : ""}`}
            onClick={() => { if (it.disabled) return; onClose(); it.onClick?.(); }}
          >
            {it.checked !== undefined ? <span className="check-mark">{it.checked ? "✓" : ""}</span> : it.icon ? <span style={{ display: "flex", width: 16 }}>{it.icon}</span> : null}
            <span>{it.label}</span>
            {it.keys && <span className="key">{kbd(it.keys)}</span>}
          </div>
        ),
      )}
    </div>,
    document.body,
  );
}

/** Button that opens a dropdown menu. */
export function MenuButton({ label, items, className = "menu-btn", align, title }: { label: ReactNode; items: MenuItem[] | (() => MenuItem[]); className?: string; align?: "left" | "right"; title?: string }) {
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={btnRef} className={`${className} ${anchor ? "open" : ""}`} title={title} onClick={(e) => setAnchor(anchor ? null : (e.currentTarget as HTMLElement).getBoundingClientRect())}>
        {label}
      </button>
      {anchor && <Menu items={typeof items === "function" ? items() : items} anchor={anchor} align={align} triggerRef={btnRef} onClose={() => setAnchor(null)} />}
    </>
  );
}

export function Dialog({ title, onClose, children, footer, size }: { title: ReactNode; onClose: () => void; children: ReactNode; footer?: ReactNode; size?: "wide" | "medium" }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  return (
    <div className="overlay" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className={`dialog ${size ?? ""}`} role="dialog" aria-modal="true">
        <div className="dialog-head">
          <h2>{title}</h2>
          <button className="btn ghost icon" onClick={onClose} aria-label={t("Close")}><X size={16} /></button>
        </div>
        <div className="dialog-body">{children}</div>
        {footer && <div className="dialog-foot">{footer}</div>}
      </div>
    </div>
  );
}

/** Vertical splitter: reports a new size in px while dragging. */
export function Splitter({ onDrag, onDone }: { onDrag: (dx: number) => void; onDone?: () => void }) {
  const [drag, setDrag] = useState(false);
  const stopRef = useRef<(() => void) | null>(null);
  useEffect(() => () => { stopRef.current?.(); }, []);
  return (
    <div
      className={`splitter ${drag ? "dragging" : ""}`}
      onMouseDown={(e) => {
        e.preventDefault();
        stopRef.current?.();
        setDrag(true);
        let last = e.clientX;
        document.body.style.cursor = "col-resize";
        const move = (ev: MouseEvent) => { onDrag(ev.clientX - last); last = ev.clientX; };
        const up = () => {
          stopRef.current = null;
          setDrag(false);
          document.body.style.cursor = "";
          window.removeEventListener("mousemove", move);
          window.removeEventListener("mouseup", up);
          window.removeEventListener("blur", up);
          onDone?.();
        };
        stopRef.current = up;
        window.addEventListener("mousemove", move);
        window.addEventListener("mouseup", up);
        window.addEventListener("blur", up);
      }}
    />
  );
}

export function HSplitter({ onDrag, onDone }: { onDrag: (dy: number) => void; onDone?: () => void }) {
  const [drag, setDrag] = useState(false);
  const stopRef = useRef<(() => void) | null>(null);
  useEffect(() => () => { stopRef.current?.(); }, []);
  return (
    <div
      className={`hsplitter ${drag ? "dragging" : ""}`}
      onMouseDown={(e) => {
        e.preventDefault();
        stopRef.current?.();
        setDrag(true);
        let last = e.clientY;
        document.body.style.cursor = "row-resize";
        const move = (ev: MouseEvent) => { onDrag(ev.clientY - last); last = ev.clientY; };
        const up = () => {
          stopRef.current = null;
          setDrag(false);
          document.body.style.cursor = "";
          window.removeEventListener("mousemove", move);
          window.removeEventListener("mouseup", up);
          window.removeEventListener("blur", up);
          onDone?.();
        };
        stopRef.current = up;
        window.addEventListener("mousemove", move);
        window.addEventListener("mouseup", up);
        window.addEventListener("blur", up);
      }}
    />
  );
}

/** A size in bytes, kB, MB or GB, written the interface language's way. */
export function fmtBytes(n: number): string {
  const [v, unit] = n < 1024 ? [n, "byte"] : n < 1024 ** 2 ? [n / 1024, "kilobyte"] : n < 1024 ** 3 ? [n / 1024 ** 2, "megabyte"] : [n / 1024 ** 3, "gigabyte"];
  return new Intl.NumberFormat(currentLocale(), { style: "unit", unit, unitDisplay: "short", maximumFractionDigits: unit === "byte" ? 0 : 1 }).format(v);
}

/** "just now", "5 minutes ago", "3 hours ago", or the date, in the interface language. */
export function fmtTime(ms: number): string {
  if (!ms) return "";
  const diff = Date.now() - ms;
  const rel = new Intl.RelativeTimeFormat(currentLocale(), { numeric: "auto", style: "short" });
  if (diff < 60_000) return rel.format(0, "second");
  if (diff < 3_600_000) return rel.format(-Math.floor(diff / 60_000), "minute");
  if (diff < 86_400_000) return rel.format(-Math.floor(diff / 3_600_000), "hour");
  return new Date(ms).toLocaleDateString(currentLocale(), { year: "numeric", month: "short", day: "numeric" });
}
