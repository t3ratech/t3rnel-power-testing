import { CalendarClock, Download, Eye, OctagonX, Pin, Play, Pause, Send, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import {
  api,
  downloadRunReport,
  streamRunEvents,
  type ObservationRow,
  type ReportFormat,
  type RunEventActor,
  type RunEventRow,
  type RunTaskRow,
  type ScheduleRow,
  type SurfaceRow,
} from "../api";
import { useApp } from "../AppContext";
import { Badge, type Tone } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";

function actorLabel(actor: RunEventActor | string): string {
  if (typeof actor === "string") return actor;
  return [actor.agent, actor.persona, actor.surface].filter(Boolean).join(" · ") || "unknown";
}

function summaryText(summary: unknown): string {
  if (summary == null) return "—";
  if (typeof summary === "string") return summary;
  if (typeof summary === "object") {
    const s = summary as Record<string, unknown>;
    if (typeof s.title === "string" && s.title) return s.title;
    return JSON.stringify(summary);
  }
  return String(summary);
}

function stateTone(state: string): Tone {
  switch (state) {
    case "running":
    case "mapping":
    case "preflight":
      return "ok";
    case "paused":
    case "draft":
    case "saturating":
    case "gated":
      return "warn";
    case "failed":
      return "bad";
    default:
      return "neutral";
  }
}

export function Runs() {
  const { connected, projects, projectId, runs, activeRunId, selectRun, pinBaseline, refreshRuns } = useApp();
  const [tab, setTab] = useState<"runs" | "schedules">("runs");
  const [name, setName] = useState("");
  const [maxCycles, setMaxCycles] = useState(8);
  const [autoStart, setAutoStart] = useState(true);
  const [events, setEvents] = useState<RunEventRow[]>([]);
  const [tasks, setTasks] = useState<RunTaskRow[]>([]);
  const [observations, setObservations] = useState<ObservationRow[]>([]);
  const [surfaces, setSurfaces] = useState<SurfaceRow[]>([]);
  const [obsSurfaceFilter, setObsSurfaceFilter] = useState("");
  const [steerMessage, setSteerMessage] = useState("");
  const [steerRole, setSteerRole] = useState("");
  const [steerSurface, setSteerSurface] = useState("");
  const [schedules, setSchedules] = useState<ScheduleRow[]>([]);
  const [schedName, setSchedName] = useState("");
  const [schedMode, setSchedMode] = useState<"interval" | "cron">("interval");
  const [schedCron, setSchedCron] = useState("0 * * * *");
  const [schedInterval, setSchedInterval] = useState(3600);
  const [schedCycles, setSchedCycles] = useState(8);
  const [toast, setToast] = useState("");
  const [busy, setBusy] = useState(false);
  const refreshTimer = useRef<number | undefined>(undefined);
  const lastSeqRef = useRef<number>(0);

  const activeProject = useMemo(
    () => projects.find((p) => p.id === projectId) ?? null,
    [projects, projectId]
  );

  const scheduleRefresh = useCallback(() => {
    if (refreshTimer.current !== undefined) return;
    refreshTimer.current = window.setTimeout(() => {
      refreshTimer.current = undefined;
      void refreshRuns();
      if (activeRunId) {
        void api.runTasks(activeRunId).then((r) => setTasks(r.tasks)).catch(() => undefined);
      }
    }, 800);
  }, [refreshRuns, activeRunId]);

  useEffect(() => () => window.clearTimeout(refreshTimer.current), []);

  const loadRunInspect = useCallback(async () => {
    if (!connected || !activeRunId) {
      setEvents([]);
      setTasks([]);
      setObservations([]);
      lastSeqRef.current = 0;
      return;
    }
    try {
      const [evRes, tRes, obsRes] = await Promise.all([
        api.runEvents(activeRunId),
        api.runTasks(activeRunId),
        api.runObservations(activeRunId, obsSurfaceFilter || undefined, 50),
      ]);
      setEvents(evRes.events);
      setTasks(tRes.tasks);
      setObservations(obsRes.observations);
      lastSeqRef.current = evRes.events.reduce((max, ev) => Math.max(max, ev.seq), 0);
    } catch {
      /* ignore transient fetch failure */
    }
  }, [connected, activeRunId, obsSurfaceFilter]);

  const loadSchedules = useCallback(async () => {
    if (!connected || !projectId) {
      setSchedules([]);
      setSurfaces([]);
      return;
    }
    try {
      const [res, surfRes] = await Promise.all([
        api.listSchedules(projectId),
        api.listSurfaces(projectId),
      ]);
      setSchedules(res.schedules);
      setSurfaces(surfRes.surfaces);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load schedules");
    }
  }, [connected, projectId]);

  useEffect(() => {
    void loadRunInspect();
  }, [loadRunInspect]);

  useEffect(() => {
    void loadSchedules();
  }, [loadSchedules]);

  useEffect(() => {
    if (!connected || !activeRunId) return;
    const stopStream = streamRunEvents(
      activeRunId,
      lastSeqRef.current,
      (batch) => {
        setEvents((prev) => {
          const seen = new Set(prev.map((p) => p.seq));
          const merged = [...prev];
          for (const ev of batch) {
            if (!seen.has(ev.seq)) merged.push(ev);
            if (ev.seq > lastSeqRef.current) lastSeqRef.current = ev.seq;
          }
          return merged.slice(-250);
        });
        scheduleRefresh();
      },
      (err) => {
        setToast(err.message);
      }
    );
    return () => {
      stopStream();
    };
  }, [connected, activeRunId, scheduleRefresh]);

  async function onCreate(e: FormEvent) {
    e.preventDefault();
    if (!projectId) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.createRun(projectId, {
        name: name.trim() || `run-${new Date().toISOString().slice(11, 19).replaceAll(":", "")}`,
        max_cycles: Math.max(1, maxCycles),
        auto_start: autoStart,
      });
      setName("");
      await refreshRuns(projectId);
      selectRun(res.run.id);
      setToast(res.launched ? `Launched run "${res.run.name}".` : `Created draft run "${res.run.name}".`);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Create run failed");
    } finally {
      setBusy(false);
    }
  }

  async function control(runId: string, action: "start" | "pause" | "resume" | "stop") {
    try {
      if (action === "start") await api.startRun(runId);
      if (action === "pause") await api.pauseRun(runId);
      if (action === "resume") await api.resumeRun(runId);
      if (action === "stop") await api.stopRun(runId);
      await refreshRuns();
      await loadRunInspect();
    } catch (err) {
      setToast(err instanceof Error ? err.message : `Failed to ${action} run`);
    }
  }

  async function handleKillAll() {
    setBusy(true);
    setToast("");
    try {
      const res = await api.killAllRuns();
      setToast(`Emergency stop executed (${res.stopped_count} active run(s) stopped).`);
      await refreshRuns();
      await loadRunInspect();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Emergency stop failed");
    } finally {
      setBusy(false);
    }
  }

  async function handlePinBaseline(runId: string | null) {
    try {
      await pinBaseline(runId);
      setToast(runId ? "Baseline run pinned for regression diffs." : "Project baseline cleared.");
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to update baseline");
    }
  }

  async function handleExport(format: ReportFormat) {
    if (!activeRunId) return;
    try {
      await downloadRunReport(activeRunId, format);
    } catch (err) {
      setToast(err instanceof Error ? err.message : `Failed to export ${format.toUpperCase()} report`);
    }
  }

  async function handleSteer(e: FormEvent) {
    e.preventDefault();
    if (!activeRunId || !steerMessage.trim()) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.steerRun(activeRunId, {
        message: steerMessage.trim(),
        role: steerRole || undefined,
        surface_id: steerSurface || undefined,
        issued_by: "console-operator",
      });
      setSteerMessage("");
      setToast(`Steering instruction queued at event #${res.seq}.`);
      await loadRunInspect();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to send steer instruction");
    } finally {
      setBusy(false);
    }
  }

  async function handleCreateSchedule(e: FormEvent) {
    e.preventDefault();
    if (!projectId) return;
    setBusy(true);
    setToast("");
    try {
      await api.createSchedule(projectId, {
        name: schedName.trim() || `sched-${new Date().toISOString().slice(11, 16).replace(":", "")}`,
        cron_expr: schedMode === "cron" ? schedCron.trim() : undefined,
        interval_secs: schedMode === "interval" ? Math.max(10, schedInterval) : undefined,
        max_cycles: Math.max(1, schedCycles),
        enabled: true,
      });
      setSchedName("");
      setToast("Scheduled run created.");
      await loadSchedules();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to create schedule");
    } finally {
      setBusy(false);
    }
  }

  async function handleToggleSchedule(s: ScheduleRow) {
    try {
      await api.toggleSchedule(s.id, !s.enabled);
      await loadSchedules();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to update schedule");
    }
  }

  async function handleDeleteSchedule(id: string) {
    try {
      await api.deleteSchedule(id);
      setToast("Schedule deleted.");
      await loadSchedules();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to delete schedule");
    }
  }

  return (
    <>
      <div className="row-between" style={{ marginBottom: "1rem" }}>
        <h1 style={{ margin: 0 }}>{t("runs.title")}</h1>
        {connected && (
          <button
            type="button"
            className="btn btn-danger btn-sm"
            disabled={busy}
            onClick={() => void handleKillAll()}
          >
            <OctagonX size={14} />
            Stop all runs
          </button>
        )}
      </div>

      <div className="tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "runs"}
          className={`tab-btn ${tab === "runs" ? "active" : ""}`}
          onClick={() => setTab("runs")}
        >
          Runs &amp; Telemetry ({runs.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "schedules"}
          className={`tab-btn ${tab === "schedules" ? "active" : ""}`}
          onClick={() => setTab("schedules")}
        >
          Scheduled Runs ({schedules.length})
        </button>
      </div>

      {toast && <Notice message={toast} />}

      {tab === "runs" && (
        <>
          {connected && projectId && (
            <form onSubmit={(e) => void onCreate(e)} className="card row">
              <label className="field grow">
                <span>Run label</span>
                <input
                  type="text"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="e.g. pre-release-audit"
                />
              </label>
              <label className="field">
                <span>Max cycles</span>
                <input
                  type="number"
                  min={1}
                  max={100}
                  value={maxCycles}
                  onChange={(e) => setMaxCycles(Number(e.target.value))}
                />
              </label>
              <label className="row" style={{ alignItems: "center", paddingBottom: "0.45rem" }}>
                <input
                  type="checkbox"
                  checked={autoStart}
                  onChange={(e) => setAutoStart(e.target.checked)}
                />
                <span>Auto-start</span>
              </label>
              <button type="submit" className="btn btn-primary" disabled={busy}>
                Create run
              </button>
            </form>
          )}

          {runs.length === 0 ? (
            <Empty />
          ) : (
            <div className="table-wrap card">
              <table>
                <thead>
                  <tr>
                    <th scope="col">{t("runs.id")}</th>
                    <th scope="col">{t("runs.status")}</th>
                    <th scope="col">{t("runs.cycle")}</th>
                    <th scope="col">{t("runs.started")}</th>
                    <th scope="col">{t("runs.actions")}</th>
                  </tr>
                </thead>
                <tbody>
                  {runs.map((r) => {
                    const isBaseline = activeProject?.baseline_run_id === r.id;
                    return (
                      <tr key={r.id}>
                        <td>
                          <div className="row" style={{ alignItems: "center", gap: "0.5rem" }}>
                            <button
                              type="button"
                              className={`btn btn-sm ${r.id === activeRunId ? "btn-primary" : ""}`}
                              onClick={() => selectRun(r.id)}
                            >
                              {r.name}
                            </button>
                            {isBaseline && <Badge tone="ok">Baseline</Badge>}
                          </div>
                        </td>
                        <td>
                          <Badge tone={stateTone(r.state)}>{r.state}</Badge>
                        </td>
                        <td className="tabular">
                          {r.cycle} / {r.max_cycles}
                        </td>
                        <td className="mono">{new Date(r.started_at).toLocaleString()}</td>
                        <td className="actions">
                          {r.state === "draft" && (
                            <button type="button" className="btn btn-sm" onClick={() => void control(r.id, "start")}>
                              Start
                            </button>
                          )}
                          {(r.state === "running" || r.state === "mapping" || r.state === "preflight") && (
                            <button type="button" className="btn btn-sm" onClick={() => void control(r.id, "pause")}>
                              Pause
                            </button>
                          )}
                          {r.state === "paused" && (
                            <button type="button" className="btn btn-sm" onClick={() => void control(r.id, "resume")}>
                              Resume
                            </button>
                          )}
                          {r.state !== "stopped" && r.state !== "failed" && (
                            <button type="button" className="btn btn-sm" onClick={() => void control(r.id, "stop")}>
                              Stop
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => void handlePinBaseline(isBaseline ? null : r.id)}
                          >
                            <Pin size={12} />
                            {isBaseline ? "Unpin baseline" : "Pin baseline"}
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}

          {activeRunId && (
            <div className="stack">
              <form onSubmit={(e) => void handleSteer(e)} className="card row">
                <label className="field">
                  <span>Target role</span>
                  <select value={steerRole} onChange={(e) => setSteerRole(e.target.value)}>
                    <option value="">All roles</option>
                    <option value="actor">Actor</option>
                    <option value="cartographer">Cartographer</option>
                    <option value="composer">Composer</option>
                    <option value="protocol_inspector">Protocol Inspector</option>
                    <option value="red_team">Red Team</option>
                    <option value="judge">Judge</option>
                  </select>
                </label>
                <label className="field">
                  <span>Surface</span>
                  <select value={steerSurface} onChange={(e) => setSteerSurface(e.target.value)}>
                    <option value="">All surfaces</option>
                    {surfaces.map((sf) => (
                      <option key={sf.id} value={sf.id}>
                        {sf.name}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="field grow">
                  <span>Live mid-run steer instruction</span>
                  <input
                    type="text"
                    value={steerMessage}
                    onChange={(e) => setSteerMessage(e.target.value)}
                    placeholder="e.g. Inspect /oauth/callback CSRF validation on web-provider next"
                    required
                  />
                </label>
                <button type="submit" className="btn btn-primary" disabled={busy}>
                  <Send size={13} />
                  Steer run
                </button>
              </form>

              <div className="grid">
                <section className="card">
                  <div className="row-between">
                    <h2>{t("runs.events")}</h2>
                    <div className="actions">
                      {(["sarif", "junit", "json", "md", "html"] as ReportFormat[]).map((fmt) => (
                        <button
                          key={fmt}
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void handleExport(fmt)}
                        >
                          <Download size={12} />
                          {fmt === "md"
                            ? "Markdown"
                            : fmt === "html"
                              ? "HTML"
                              : fmt.toUpperCase()}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="event-feed">
                    {events.length === 0 ? (
                      <p className="muted">Waiting for events...</p>
                    ) : (
                      events
                        .slice()
                        .reverse()
                        .map((ev) => (
                          <div key={ev.seq} className="event-row">
                            <span className="mono">
                              #{ev.seq} [c{ev.cycle}] {ev.kind}
                            </span>{" "}
                            <Badge tone="neutral">{actorLabel(ev.actor)}</Badge>
                            <div className="muted mono">{JSON.stringify(ev.payload)}</div>
                          </div>
                        ))
                    )}
                  </div>
                </section>

                <section className="card">
                  <h2>{t("runs.tasks")}</h2>
                  {tasks.length === 0 ? (
                    <p className="muted">No A2A tasks submitted for this run yet.</p>
                  ) : (
                    <div className="table-wrap">
                      <table>
                        <thead>
                          <tr>
                            <th>Kind</th>
                            <th>Cycle</th>
                            <th>State</th>
                          </tr>
                        </thead>
                        <tbody>
                          {tasks.map((tk) => (
                            <tr key={tk.id}>
                              <td className="mono">{tk.kind}</td>
                              <td className="tabular">{tk.cycle}</td>
                              <td>
                                <Badge
                                  tone={
                                    tk.state === "completed"
                                      ? "ok"
                                      : tk.state === "failed"
                                        ? "bad"
                                        : tk.state === "working"
                                          ? "warn"
                                          : "neutral"
                                  }
                                >
                                  {tk.state}
                                </Badge>
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}
                </section>
              </div>

              <section className="card stack">
                <div className="row-between">
                  <h2 className="row" style={{ alignItems: "center", margin: 0 }}>
                    <Eye size={18} />
                    Observations ({observations.length})
                  </h2>
                  <label className="row" style={{ alignItems: "center" }}>
                    <span className="muted">Surface</span>
                    <select
                      value={obsSurfaceFilter}
                      onChange={(e) => setObsSurfaceFilter(e.target.value)}
                    >
                      <option value="">All surfaces</option>
                      {surfaces.map((sf) => (
                        <option key={sf.id} value={sf.id}>
                          {sf.name}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
                {observations.length === 0 ? (
                  <p className="muted">No observations recorded for this run filter yet.</p>
                ) : (
                  <div className="table-wrap">
                    <table>
                      <thead>
                        <tr>
                          <th>Kind</th>
                          <th>Target / URL</th>
                          <th>Status</th>
                          <th>Summary</th>
                        </tr>
                      </thead>
                      <tbody>
                        {observations.map((obs) => (
                          <tr key={obs.id}>
                            <td className="mono">{obs.kind ?? "observation"}</td>
                            <td className="mono">{obs.url ?? obs.target ?? "—"}</td>
                            <td className="tabular">{obs.status ?? "—"}</td>
                            <td className="muted">{summaryText(obs.summary)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </section>
            </div>
          )}
        </>
      )}

      {tab === "schedules" && (
        <section className="card stack" aria-labelledby="sched-h">
          <h2 id="sched-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <CalendarClock size={18} />
            Recurring Verification Schedules
          </h2>

          {connected && projectId && (
            <form onSubmit={(e) => void handleCreateSchedule(e)} className="row">
              <label className="field grow">
                <span>Schedule name</span>
                <input
                  type="text"
                  value={schedName}
                  onChange={(e) => setSchedName(e.target.value)}
                  placeholder="nightly-regression"
                  required
                />
              </label>
              <label className="field">
                <span>Cadence mode</span>
                <select
                  value={schedMode}
                  onChange={(e) => setSchedMode(e.target.value as "interval" | "cron")}
                >
                  <option value="interval">Interval (seconds)</option>
                  <option value="cron">5-field UTC Cron</option>
                </select>
              </label>
              {schedMode === "cron" ? (
                <label className="field">
                  <span>Cron (min hr dom mo dow)</span>
                  <input
                    type="text"
                    className="mono"
                    value={schedCron}
                    onChange={(e) => setSchedCron(e.target.value)}
                    placeholder="0 2 * * *"
                    required
                  />
                </label>
              ) : (
                <label className="field">
                  <span>Interval (secs &gt;= 10)</span>
                  <input
                    type="number"
                    min={10}
                    value={schedInterval}
                    onChange={(e) => setSchedInterval(Number(e.target.value))}
                    required
                  />
                </label>
              )}
              <label className="field">
                <span>Max cycles</span>
                <input
                  type="number"
                  min={1}
                  max={100}
                  value={schedCycles}
                  onChange={(e) => setSchedCycles(Number(e.target.value))}
                />
              </label>
              <button type="submit" className="btn btn-primary" disabled={busy}>
                Create schedule
              </button>
            </form>
          )}

          {schedules.length === 0 ? (
            <Empty />
          ) : (
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Cadence</th>
                    <th>Cycles</th>
                    <th>State</th>
                    <th>Next Fire (UTC)</th>
                    <th>Last Run</th>
                    <th>Controls</th>
                  </tr>
                </thead>
                <tbody>
                  {schedules.map((s) => (
                    <tr key={s.id}>
                      <td>
                        <strong>{s.name}</strong>
                      </td>
                      <td className="mono">
                        {s.cron_expr ? `cron: ${s.cron_expr}` : `every ${s.interval_secs ?? 0}s`}
                      </td>
                      <td className="tabular">{s.max_cycles}</td>
                      <td>
                        <Badge tone={s.enabled ? "ok" : "neutral"}>
                          {s.enabled ? "enabled" : "paused"}
                        </Badge>
                      </td>
                      <td className="mono">{new Date(s.next_run_at).toLocaleString()}</td>
                      <td className="mono muted">
                        {s.last_run_at ? new Date(s.last_run_at).toLocaleString() : "never"}
                      </td>
                      <td className="actions">
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void handleToggleSchedule(s)}
                        >
                          {s.enabled ? <Pause size={12} /> : <Play size={12} />}
                          {s.enabled ? "Pause" : "Enable"}
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void handleDeleteSchedule(s.id)}
                        >
                          <Trash2 size={12} />
                          Delete
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      )}
    </>
  );
}
