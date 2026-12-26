import { T3raTechMark } from "./brand";

export function LoadingModal({ open, caption = "Syncing workspace…" }: { open: boolean; caption?: string }) {
  return (
    <div className={`t3-loading-modal${open ? " is-open" : ""}`} role="status" aria-live="polite" aria-hidden={!open}>
      <div className="t3-loading-card">
        <div className="t3-loading-emblem">
          <T3raTechMark />
        </div>
        <p className="t3-loading-caption">{caption}</p>
        <div className="t3-loading-track">
          <div className="t3-loading-bar" />
        </div>
      </div>
    </div>
  );
}
