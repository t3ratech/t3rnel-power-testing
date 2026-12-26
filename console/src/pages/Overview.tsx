import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api, surfaceKindLabel, type InboxItem, type RunGateResponse, type SurfaceRow } from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";

export function Overview() {
  const { connected, projects, projectId, selectProject, runs, activeRunId, selectRun, createProject, refreshRuns } =
    useApp();

  const [surfaces, setSurfaces] = useState<SurfaceRow[]>([]);
  const [gate, setGate] = useState<RunGateResponse | null>(null);
  const [inbox, setInbox] = useState<InboxItem[]>([]);
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [toast, setToast] = useState("");
  const [busy, setBusy] = useState(false);

  const [showNewProj, setShowNewProj] = useState(false);
  const [projName, setProjName] = useState("");
  const [projDesc, setProjDesc] = useState("");

  const [showNewSurf, setShowNewSurf] = useState(false);
  const [surfName, setSurfName] = useState("");
  const [surfKind, setSurfKind] = useState("web_consumer");
  const [surfBase, setSurfBase] = useState("http://127.0.0.1:3000");
  const [surfDriver, setSurfDriver] = useState("t3rnel");
  const [surfEnv, setSurfEnv] = useState("local");

  const loadProjectData = useCallback(async () => {
    if (!connected || !projectId) {
      setSurfaces([]);
      setInbox([]);
      return;
    }
    try {
      const [sRes, iRes] = await Promise.all([
        api.listSurfaces(projectId),
        api.listInbox(projectId, "open"),
      ]);
      setSurfaces(sRes.surfaces);
      setInbox(iRes.items);
    } catch (e) {
      setToast(e instanceof Error ? e.message : "Failed to load project details");
    }
  }, [connected, projectId]);

  useEffect(() => {
    void loadProjectData();
  }, [loadProjectData]);

  useEffect(() => {
    if (!connected || !activeRunId) {
      setGate(null);
      return;
    }
    let active = true;
    api
      .runGate(activeRunId)
      .then((g) => {
        if (active) setGate(g);
      })
      .catch(() => {
        if (active) setGate(null);
      });
    return () => {
      active = false;
    };
  }, [connected, activeRunId]);

  async function onCreateProject(e: FormEvent) {
    e.preventDefault();
    if (!projName.trim()) return;
    setBusy(true);
    setToast("");
    try {
      await createProject(projName.trim(), projDesc.trim());
      setProjName("");
      setProjDesc("");
      setShowNewProj(false);
      setToast("Project created.");
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Project creation failed");
    } finally {
      setBusy(false);
    }
  }

  async function onCreateSurface(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !surfName.trim()) return;
    setBusy(true);
    setToast("");
    try {
      await api.createSurface(projectId, {
        name: surfName.trim(),
        kind: surfKind,
        base: surfBase.trim() || undefined,
        driver: surfKind.startsWith("web") ? surfDriver : undefined,
        env: surfEnv,
      });
      setSurfName("");
      setShowNewSurf(false);
      await loadProjectData();
      setToast("Target surface added.");
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to create surface");
    } finally {
      setBusy(false);
    }
  }

  async function onStartRun() {
    if (!projectId) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.createRun(projectId, {
        name: `run-${new Date().toISOString().slice(11, 19).replaceAll(":", "")}`,
        max_cycles: 8,
        auto_start: true,
      });
      await refreshRuns(projectId);
      selectRun(res.run.id);
      setToast(
        res.launched
          ? `Run "${res.run.name}" launched.`
          : `Draft run "${res.run.name}" created (server launcher inactive).`
      );
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to launch run");
    } finally {
      setBusy(false);
    }
  }

  async function onAnswerInbox(id: string) {
    const val = (answers[id] ?? "").trim();
    if (!val) return;
    try {
      await api.answerInbox(id, val);
      await loadProjectData();
      setToast("Operator inbox response recorded.");
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to answer inbox item");
    }
  }

  const metrics = gate?.metrics;
  const pct = metrics ? Math.round(metrics.verified_ratio * 100) : null;

  return (
    <>
      <h1>{t("overview.title")}</h1>

      <div className="row">
        <label className="field">
          <span>{t("overview.project")}</span>
          <select value={projectId} onChange={(e) => selectProject(e.target.value)} disabled={!connected}>
            {projects.length === 0 && <option value="">No projects</option>}
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </label>

        {runs.length > 0 && (
          <label className="field">
            <span>Run</span>
            <select value={activeRunId} onChange={(e) => selectRun(e.target.value)}>
              {runs.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name} ({r.state})
                </option>
              ))}
            </select>
          </label>
        )}

        <button
          type="button"
          className="btn"
          disabled={!connected}
          onClick={() => setShowNewProj((v) => !v)}
        >
          {t("overview.newProject")}
        </button>

        <button
          type="button"
          className="btn"
          disabled={!connected || !projectId}
          onClick={() => setShowNewSurf((v) => !v)}
        >
          {t("overview.addSurface")}
        </button>

        <button
          type="button"
          className="btn btn-primary"
          disabled={!connected || !projectId || busy}
          onClick={() => void onStartRun()}
        >
          {t("overview.startRun")}
        </button>
      </div>

      {toast && <Notice message={toast} />}

      {showNewProj && (
        <form onSubmit={(e) => void onCreateProject(e)} className="card row">
          <label className="field">
            <span>Project name</span>
            <input
              type="text"
              value={projName}
              onChange={(e) => setProjName(e.target.value)}
              placeholder="e.g. Storefront Web & API"
              required
            />
          </label>
          <label className="field grow">
            <span>Description</span>
            <input
              type="text"
              value={projDesc}
              onChange={(e) => setProjDesc(e.target.value)}
              placeholder="Short description of target system"
            />
          </label>
          <button type="submit" className="btn btn-primary" disabled={busy}>
            Create project
          </button>
        </form>
      )}

      {showNewSurf && (
        <form onSubmit={(e) => void onCreateSurface(e)} className="card row">
          <label className="field">
            <span>Surface name</span>
            <input
              type="text"
              value={surfName}
              onChange={(e) => setSurfName(e.target.value)}
              placeholder="e.g. consumer-web"
              required
            />
          </label>
          <label className="field">
            <span>Kind</span>
            <select value={surfKind} onChange={(e) => setSurfKind(e.target.value)}>
              <option value="web_consumer">Web Consumer</option>
              <option value="web_admin">Web Admin</option>
              <option value="web_public">Web Public</option>
              <option value="api_rest">REST API</option>
              <option value="mcp">MCP Server</option>
              <option value="android_consumer">Android Consumer</option>
            </select>
          </label>
          <label className="field grow">
            <span>Base URL or Package ID</span>
            <input
              type="text"
              value={surfBase}
              onChange={(e) => setSurfBase(e.target.value)}
              placeholder="http://127.0.0.1:3000"
            />
          </label>
          {surfKind.startsWith("web") && (
            <label className="field">
              <span>Browser driver</span>
              <select value={surfDriver} onChange={(e) => setSurfDriver(e.target.value)}>
                <option value="t3rnel">T3rnel Browser (session bridge)</option>
                <option value="playwright-mcp">Playwright MCP</option>
                <option value="cdp">Chrome DevTools (CDP)</option>
                <option value="flutter-web">Flutter web</option>
              </select>
            </label>
          )}
          <label className="field">
            <span>Environment</span>
            <select value={surfEnv} onChange={(e) => setSurfEnv(e.target.value)}>
              <option value="local">Local</option>
              <option value="staging">Staging</option>
              <option value="production">Production (read-only)</option>
            </select>
          </label>
          <button type="submit" className="btn btn-primary" disabled={busy}>
            Add surface
          </button>
        </form>
      )}

      <div className="grid">
        <section className="card" aria-labelledby="rating-h">
          <h2 id="rating-h">{t("overview.rating")}</h2>
          <p className="big">
            {pct !== null ? `${pct}%` : "—"}
            <span className="muted"> claims verified</span>
          </p>
          {metrics ? (
            <dl className="scores">
              <div>
                <dt>Claims</dt>
                <dd>
                  {metrics.claims_verified}/{metrics.claims_total}
                </dd>
              </div>
              <div>
                <dt>Critical / High</dt>
                <dd>
                  {metrics.findings_critical} / {metrics.findings_high}
                </dd>
              </div>
              <div>
                <dt>Medium / Low</dt>
                <dd>
                  {metrics.findings_medium} / {metrics.findings_low}
                </dd>
              </div>
              <div>
                <dt>Flaky</dt>
                <dd>{metrics.flaky_count}</dd>
              </div>
            </dl>
          ) : (
            <p className="muted">Create a project, ingest specs or add surfaces, and start a run.</p>
          )}
        </section>

        <section className="card" aria-labelledby="gate-h">
          <h2 id="gate-h">{t("overview.gate")}</h2>
          <p>
            {gate?.latest_gate ? (
              <Badge tone={gate.latest_gate.passed ? "ok" : "bad"}>
                {gate.latest_gate.passed ? t("overview.gatePassed") : t("overview.gateBlocked")}
              </Badge>
            ) : (
              <Badge tone="neutral">{t("overview.gatePending")}</Badge>
            )}
          </p>
          {gate?.latest_gate && Array.isArray(gate.latest_gate.reasons) && (
            <ul className="plain">
              {gate.latest_gate.reasons.map((r, i) => (
                <li key={i}>{r}</li>
              ))}
            </ul>
          )}
          {!gate?.latest_gate && metrics && (
            <p className="muted">
              Live summary: {metrics.claims_not_tested} untested claims, {metrics.findings_critical} open critical findings.
            </p>
          )}
        </section>
      </div>

      <section className="card" style={{ marginTop: "1rem" }}>
        <h2>{t("overview.surfaces")}</h2>
        {surfaces.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Kind</th>
                  <th>Target</th>
                  <th>Driver</th>
                  <th>Env</th>
                </tr>
              </thead>
              <tbody>
                {surfaces.map((s) => (
                  <tr key={s.id}>
                    <td>{s.name}</td>
                    <td className="mono">{surfaceKindLabel(s.kind)}</td>
                    <td className="mono">{s.base ?? s.package ?? "—"}</td>
                    <td>{s.driver ?? "default"}</td>
                    <td>
                      <Badge tone={s.env === "production" ? "warn" : "neutral"}>{s.env}</Badge>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {inbox.length > 0 && (
        <section className="card">
          <h2>{t("overview.inbox")}</h2>
          <ul className="plain list-cards">
            {inbox.map((item) => (
              <li key={item.id} className="card">
                <div className="row-between">
                  <strong>{item.question}</strong>
                  <Badge tone={item.blocking ? "bad" : "warn"}>
                    {item.blocking ? "Blocking" : "Advisory"}
                  </Badge>
                </div>
                <div className="row" style={{ marginTop: "0.75rem" }}>
                  <input
                    type="text"
                    className="grow"
                    placeholder={
                      item.options.length > 0 ? `Options: ${item.options.join(", ")}` : "Type answer"
                    }
                    value={answers[item.id] ?? ""}
                    onChange={(e) => setAnswers((a) => ({ ...a, [item.id]: e.target.value }))}
                  />
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void onAnswerInbox(item.id)}
                  >
                    Submit answer
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}
