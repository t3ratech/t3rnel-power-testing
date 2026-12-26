import { BookOpen, CloudDownload, CloudUpload, Search, ShieldAlert, Stethoscope, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  api,
  type DoctorResponse,
  type KnowledgeRow,
  type PromoteKnowledgeResponse,
  type SyncStatusResponse,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";

function syncReady(s: SyncStatusResponse) {
  return s.vault_master_key && s.cloud_token && !!s.cloud_project_id && !s.cloud_error;
}

function syncSummary(s: SyncStatusResponse) {
  if (!s.vault_master_key) return "Vault master key missing";
  if (!s.cloud_token) return "Cloud token missing";
  if (!s.cloud_project_id) return "Not linked to a cloud project";
  return s.cloud_error ?? `Connected, ${s.cloud_items ?? 0} item(s) in the cloud`;
}

export function Knowledge() {
  const { connected, projectId } = useApp();
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<KnowledgeRow[]>([]);
  const [doctor, setDoctor] = useState<DoctorResponse | null>(null);
  const [loadingDoctor, setLoadingDoctor] = useState(false);
  const [toast, setToast] = useState("");

  const [title, setTitle] = useState("");
  const [tags, setTags] = useState("regression, invariant");
  const [body, setBody] = useState("");
  const [diff, setDiff] = useState("");
  const [writeToPack, setWriteToPack] = useState(false);
  const [promoting, setPromoting] = useState(false);
  const [decision, setDecision] = useState<PromoteKnowledgeResponse | null>(null);
  const [syncState, setSyncState] = useState<SyncStatusResponse | null>(null);
  const [syncStackTag, setSyncStackTag] = useState("");
  const [cloudProjectId, setCloudProjectId] = useState("");
  const [syncBusy, setSyncBusy] = useState(false);

  const search = useCallback(
    async (qText = query) => {
      if (!connected || !projectId) {
        setHits([]);
        return;
      }
      try {
        const res = await api.searchKnowledge(projectId, qText.trim());
        setHits(res.hits);
      } catch (err) {
        setToast(err instanceof Error ? err.message : "Knowledge search failed");
      }
    },
    [connected, projectId, query]
  );

  const loadSync = useCallback(async () => {
    if (!connected) {
      setSyncState(null);
      return;
    }
    try {
      const res = await api.syncStatus(projectId || undefined);
      setSyncState(res);
    } catch {
      /* ignore transient sync status errors */
    }
  }, [connected, projectId]);

  const loadDoctor = useCallback(async () => {
    if (!connected) {
      setDoctor(null);
      return;
    }
    setLoadingDoctor(true);
    try {
      const res = await api.doctor();
      setDoctor(res);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Doctor diagnostics failed");
    } finally {
      setLoadingDoctor(false);
    }
  }, [connected]);

  useEffect(() => {
    void search("");
    void loadDoctor();
    void loadSync();
  }, [connected, projectId, loadDoctor, loadSync, search]);

  async function handlePromote(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !title.trim() || !body.trim()) return;
    setPromoting(true);
    setToast("");
    try {
      const res = await api.promoteKnowledge({
        project_id: projectId,
        title: title.trim(),
        body: body.trim(),
        tags: tags
          .split(",")
          .map((t) => t.trim())
          .filter(Boolean),
        diff: diff.trim() || undefined,
        write_to_pack: writeToPack,
      });
      setDecision(res);
      if (res.decision.allowed) {
        setTitle("");
        setBody("");
        setDiff("");
        await search(query);
      }
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Lesson promotion error");
    } finally {
      setPromoting(false);
    }
  }

  async function handleSync(action: "push" | "pull" | "delete") {
    if (!projectId) return;
    if (action === "delete" && !window.confirm("Delete this project's findings and lessons from the cloud? Your machines keep theirs.")) return;
    setSyncBusy(true);
    setToast("");
    const project = {
      project_id: projectId,
      cloud_project_id: cloudProjectId.trim() || undefined,
      stack_tag: syncStackTag.trim() || undefined,
    };
    try {
      if (action === "push") {
        const res = await api.syncPush(project);
        setToast(
          `Stored ${res.pushed} in the cloud. ${res.unchanged} already there, ${res.skipped_invalid} left out because they failed the privacy or safety check.`
        );
      } else if (action === "pull") {
        const res = await api.syncPull(project);
        const unreadable = res.unreadable
          ? ` ${res.unreadable} could not be opened: they were sealed with another vault master key. Use the same key on every machine.`
          : "";
        setToast(`Added ${res.imported} lesson(s), ${res.skipped_duplicate} already here.${unreadable}`);
        await search(query);
      } else {
        const res = await api.syncDelete({ project_id: projectId, filter: { kind: "project" } });
        setToast(`Deleted ${res.deleted} item(s) from the cloud.`);
      }
      await loadSync();
    } catch (err) {
      setToast(err instanceof Error ? err.message : `Sync ${action} failed`);
    } finally {
      setSyncBusy(false);
    }
  }

  return (
    <>
      <h1>Knowledge Pack &amp; Host Doctor</h1>
      {toast && <Notice message={toast} />}

      <section className="card stack" aria-labelledby="doc-h">
        <div className="row-between">
          <h2 id="doc-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <Stethoscope size={18} />
            Host Readiness Doctor
          </h2>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void loadDoctor()}
            disabled={!connected || loadingDoctor}
          >
            {loadingDoctor ? "Probing..." : "Re-run doctor"}
          </button>
        </div>

        {!doctor ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Subsystem</th>
                  <th>Status</th>
                  <th>Detail</th>
                </tr>
              </thead>
              <tbody>
                {doctor.checks.map((c) => (
                  <tr key={c.name}>
                    <td className="mono">{c.name}</td>
                    <td>
                      <Badge
                        tone={
                          c.status === "pass"
                            ? "ok"
                            : c.status === "warn"
                            ? "warn"
                            : "bad"
                        }
                      >
                        {c.status}
                      </Badge>
                    </td>
                    <td className="muted">{c.detail}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="sync-h">
        <div className="row-between">
          <h2 id="sync-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <CloudUpload size={18} />
            Encrypted sync
          </h2>
          {syncState && <Badge tone={syncReady(syncState) ? "ok" : "warn"}>{syncSummary(syncState)}</Badge>}
        </div>
        <p className="muted" style={{ margin: 0 }}>
          Shares this project's findings and lessons between your machines. Addresses and secrets are removed and the
          rest is encrypted here, so the cloud cannot read it. In the customer portal at{" "}
          {syncState?.cloud_url ?? "your T3rnel account"}, copy the project ID and make an API token, then save the
          token in the vault as <code>t3rnel.cloud_token</code>. Every machine needs the same vault master key.
        </p>
        <div className="row">
          <label className="field">
            <span>Stack tag (optional)</span>
            <input
              type="text"
              value={syncStackTag}
              onChange={(e) => setSyncStackTag(e.target.value)}
              placeholder="web-provider"
            />
          </label>
          <label className="field grow">
            <span>Cloud project ID</span>
            <input
              type="text"
              value={cloudProjectId}
              onChange={(e) => setCloudProjectId(e.target.value)}
              placeholder={syncState?.cloud_project_id ?? "From the customer portal"}
            />
          </label>
          <div className="actions" style={{ alignSelf: "flex-end" }}>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={!connected || !projectId || syncBusy}
              onClick={() => void handleSync("push")}
            >
              <CloudUpload size={13} />
              Push
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!connected || !projectId || syncBusy}
              onClick={() => void handleSync("pull")}
            >
              <CloudDownload size={13} />
              Pull
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!connected || !projectId || syncBusy}
              onClick={() => void handleSync("delete")}
            >
              <Trash2 size={13} />
              Delete from cloud
            </button>
          </div>
        </div>
      </section>

      <section className="card stack" aria-labelledby="ratchet-h">
        <h2 id="ratchet-h" className="row" style={{ alignItems: "center", margin: 0 }}>
          <ShieldAlert size={18} />
          Promote Lesson (Never-Weaken Ratchet)
        </h2>
        <p className="muted" style={{ margin: 0 }}>
          New lessons and pack diffs are screened against the Never-Weaken Ratchet. Proposals that skip
          checks, suppress severity, waive all findings, or strip assertions are rejected automatically.
        </p>
        <form onSubmit={(e) => void handlePromote(e)} className="stack">
          <div className="row">
            <label className="field grow">
              <span>Lesson title</span>
              <input
                type="text"
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder="Assert strict tenant scoping on admin metrics endpoint"
                required
              />
            </label>
            <label className="field">
              <span>Tags (comma-separated)</span>
              <input
                type="text"
                value={tags}
                onChange={(e) => setTags(e.target.value)}
              />
            </label>
          </div>
          <label className="field">
            <span>Lesson markdown (&gt;= 16 chars)</span>
            <textarea
              rows={4}
              value={body}
              onChange={(e) => setBody(e.target.value)}
              placeholder="Every admin endpoint must reject unauthenticated callers with HTTP 401/403..."
              required
            />
          </label>
          <label className="field">
            <span>Optional unified diff against pack rules</span>
            <textarea
              rows={3}
              value={diff}
              onChange={(e) => setDiff(e.target.value)}
              placeholder="+ must assert HTTP 401 on unauthenticated request"
            />
          </label>
          <div className="row-between">
            <label className="row" style={{ alignItems: "center" }}>
              <input
                type="checkbox"
                checked={writeToPack}
                onChange={(e) => setWriteToPack(e.target.checked)}
              />
              <span>Persist Markdown file into knowledge/default-pack/lessons/</span>
            </label>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={!connected || !projectId || promoting}
            >
              {promoting ? "Checking ratchet..." : "Promote lesson"}
            </button>
          </div>
        </form>

        {decision && (
          <div
            className={`card stack ${
              decision.decision.allowed ? "accent-ok" : "accent-bad"
            }`}
          >
            <div className="row-between">
              <strong>Ratchet Verdict: {decision.decision.status}</strong>
              <Badge tone={decision.decision.allowed ? "ok" : "bad"}>
                {decision.decision.allowed ? "Approved" : "Rejected"}
              </Badge>
            </div>
            {decision.decision.violations.length > 0 && (
              <ul className="plain">
                {decision.decision.violations.map((v, i) => (
                  <li key={i} className="mono">
                    • {v}
                  </li>
                ))}
              </ul>
            )}
            {decision.decision.written_path && (
              <div className="mono muted">Written to: {decision.decision.written_path}</div>
            )}
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="klist-h">
        <div className="row-between">
          <h2 id="klist-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <BookOpen size={18} />
            Active Lessons &amp; Knowledge ({hits.length})
          </h2>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void search(query);
            }}
            className="row"
          >
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter lessons..."
            />
            <button type="submit" className="btn btn-sm" disabled={!connected}>
              <Search size={14} />
              Search
            </button>
          </form>
        </div>

        {hits.length === 0 ? (
          <Empty />
        ) : (
          <ul className="plain list-cards">
            {hits.map((k) => (
              <li key={k.id} className="card stack">
                <div className="row-between">
                  <div className="row" style={{ alignItems: "center" }}>
                    <Badge tone="neutral">{k.kind}</Badge>
                    <strong>{k.title}</strong>
                  </div>
                  <span className="mono muted tabular">
                    conf {(k.confidence * 100).toFixed(0)}%
                  </span>
                </div>
                <pre className="mono" style={{ whiteSpace: "pre-wrap", margin: 0 }}>
                  {k.body}
                </pre>
                {k.tags.length > 0 && (
                  <div className="mono muted">tags: {k.tags.join(", ")}</div>
                )}
              </li>
            ))}
          </ul>
        )}
      </section>
    </>
  );
}
