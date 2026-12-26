import { useCallback, useEffect, useMemo, useState } from "react";
import { api, type ClaimRow, type CompiledTestRow, type FindingRow, type SurfaceRow } from "../api";
import { useApp } from "../AppContext";
import { Badge, type Tone } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";

function sevTone(sev: string): Tone {
  switch (sev.toLowerCase()) {
    case "critical":
    case "high":
      return "bad";
    case "medium":
      return "warn";
    default:
      return "neutral";
  }
}

function verdictTone(v: string): Tone {
  switch (v) {
    case "verified":
      return "ok";
    case "violated":
      return "bad";
    case "untestable":
      return "warn";
    default:
      return "neutral";
  }
}

export function Findings() {
  const { connected, projectId } = useApp();
  const [tab, setTab] = useState<"findings" | "claims" | "tests">("findings");
  const [findings, setFindings] = useState<FindingRow[]>([]);
  const [claims, setClaims] = useState<ClaimRow[]>([]);
  const [rollup, setRollup] = useState<Record<string, number>>({});
  const [tests, setTests] = useState<CompiledTestRow[]>([]);
  const [surfaces, setSurfaces] = useState<SurfaceRow[]>([]);
  const [statusFilter, setStatusFilter] = useState("");
  const [surfaceFilter, setSurfaceFilter] = useState("");
  const [severityFilter, setSeverityFilter] = useState("");
  const [waiveTargetId, setWaiveTargetId] = useState<string | null>(null);
  const [waiveReason, setWaiveReason] = useState("");
  const [sabotagingId, setSabotagingId] = useState<string | null>(null);
  const [toast, setToast] = useState("");

  const surfaceNames = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of surfaces) map.set(s.id, s.name);
    return map;
  }, [surfaces]);

  const loadAll = useCallback(async () => {
    if (!connected || !projectId) {
      setFindings([]);
      setClaims([]);
      setTests([]);
      setSurfaces([]);
      return;
    }
    try {
      const [fRes, cRes, tRes, sRes] = await Promise.all([
        api.listFindings(projectId, {
          status: statusFilter || undefined,
          surface_id: surfaceFilter || undefined,
          severity: severityFilter || undefined,
        }),
        api.listClaims(projectId, { surface_id: surfaceFilter || undefined }),
        api.listTests(projectId),
        api.listSurfaces(projectId),
      ]);
      setFindings(fRes.findings);
      setClaims(cRes.claims);
      setRollup(cRes.rollup.by_verdict);
      setTests(tRes.tests);
      setSurfaces(sRes.surfaces);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load findings & claims");
    }
  }, [connected, projectId, statusFilter, surfaceFilter, severityFilter]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  async function setFindingStatus(id: string, status: string) {
    try {
      await api.updateFinding(id, { status });
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to update finding");
    }
  }

  async function submitWaiver(id: string) {
    if (waiveReason.trim().length < 4) {
      setToast("Waiver justification must be at least 4 characters.");
      return;
    }
    try {
      await api.waiveFinding(id, { reason: waiveReason.trim(), waived_by: "console-operator" });
      setWaiveTargetId(null);
      setWaiveReason("");
      setToast("Finding waived with audit rationale.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to waive finding");
    }
  }

  async function runSabotage(testId: string) {
    if (!projectId) return;
    setSabotagingId(testId);
    setToast("");
    try {
      const rep = await api.sabotageTest(testId, { project_id: projectId });
      setToast(rep.summary);
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Sabotage check failed");
    } finally {
      setSabotagingId(null);
    }
  }

  async function setClaimVerdict(id: string, verdict: string) {
    try {
      await api.updateClaim(id, verdict);
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to update claim verdict");
    }
  }

  return (
    <>
      <h1>{t("findings.title")}</h1>

      <div className="tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "findings"}
          className={`tab-btn ${tab === "findings" ? "active" : ""}`}
          onClick={() => setTab("findings")}
        >
          {t("findings.tabFindings")} ({findings.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "claims"}
          className={`tab-btn ${tab === "claims" ? "active" : ""}`}
          onClick={() => setTab("claims")}
        >
          {t("findings.tabClaims")} ({claims.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "tests"}
          className={`tab-btn ${tab === "tests" ? "active" : ""}`}
          onClick={() => setTab("tests")}
        >
          {t("findings.tabTests")} ({tests.length})
        </button>
      </div>

      {toast && <Notice message={toast} />}

      {tab === "findings" && (
        <>
          <div className="row" style={{ marginBottom: "1rem" }}>
            <label className="field">
              <span>Status filter</span>
              <select value={statusFilter} onChange={(e) => setStatusFilter(e.target.value)}>
                <option value="">All statuses</option>
                <option value="candidate">Candidate</option>
                <option value="reproduced">Reproduced</option>
                <option value="confirmed">Confirmed</option>
                <option value="flaky">Flaky</option>
                <option value="fixed">Fixed</option>
                <option value="rejected">Rejected</option>
                <option value="waived">Waived</option>
              </select>
            </label>
            <label className="field">
              <span>Surface filter</span>
              <select value={surfaceFilter} onChange={(e) => setSurfaceFilter(e.target.value)}>
                <option value="">All surfaces</option>
                {surfaces.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="field">
              <span>Severity filter</span>
              <select value={severityFilter} onChange={(e) => setSeverityFilter(e.target.value)}>
                <option value="">All severities</option>
                <option value="critical">Critical</option>
                <option value="high">High</option>
                <option value="medium">Medium</option>
                <option value="low">Low</option>
              </select>
            </label>
          </div>
          {findings.length === 0 ? (
            <Empty />
          ) : (
            <ul className="plain list-cards">
              {findings.map((f) => (
                <li key={f.id} className="card stack">
                  <div className="row-between">
                    <div className="row" style={{ alignItems: "center" }}>
                      <Badge tone={sevTone(f.severity)}>{f.severity}</Badge>
                      <Badge tone="neutral">{f.status}</Badge>
                      <strong>{f.title}</strong>
                    </div>
                    <span className="muted mono">
                      {f.surface ? `surface: ${surfaceNames.get(f.surface) ?? f.surface} · ` : ""}
                      {t("findings.surface")}: {f.source}
                    </span>
                  </div>
                  {f.description && <p className="muted">{f.description}</p>}
                  <div className="actions">
                    <button type="button" className="btn btn-sm" onClick={() => void setFindingStatus(f.id, "reproduced")}>
                      Reproduced
                    </button>
                    <button type="button" className="btn btn-sm" onClick={() => void setFindingStatus(f.id, "confirmed")}>
                      Confirm
                    </button>
                    <button type="button" className="btn btn-sm" onClick={() => void setFindingStatus(f.id, "fixed")}>
                      Mark Fixed
                    </button>
                    <button type="button" className="btn btn-sm" onClick={() => void setFindingStatus(f.id, "rejected")}>
                      Reject
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => {
                        setWaiveTargetId(waiveTargetId === f.id ? null : f.id);
                        setWaiveReason("");
                      }}
                    >
                      Waive
                    </button>
                  </div>
                  {waiveTargetId === f.id && (
                    <div className="row" style={{ marginTop: "0.5rem" }}>
                      <input
                        type="text"
                        className="grow"
                        value={waiveReason}
                        onChange={(e) => setWaiveReason(e.target.value)}
                        placeholder="Waiver rationale (min 4 chars)..."
                      />
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        onClick={() => void submitWaiver(f.id)}
                      >
                        Confirm Waiver
                      </button>
                    </div>
                  )}
                </li>
              ))}
            </ul>
          )}
        </>
      )}

      {tab === "claims" && (
        <>
          <div className="card row-between">
            <span>
              Verified: <strong>{rollup.verified ?? 0}</strong> | Violated: <strong>{rollup.violated ?? 0}</strong> | Untestable:{" "}
              <strong>{rollup.untestable ?? 0}</strong> | Not yet tested: <strong>{rollup.not_yet_tested ?? 0}</strong>
            </span>
            <label className="row" style={{ alignItems: "center" }}>
              <span className="muted">Surface</span>
              <select value={surfaceFilter} onChange={(e) => setSurfaceFilter(e.target.value)}>
                <option value="">All surfaces</option>
                {surfaces.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {claims.length === 0 ? (
            <Empty />
          ) : (
            <div className="table-wrap card">
              <table>
                <thead>
                  <tr>
                    <th>Claim</th>
                    <th>Section</th>
                    <th>Verdict</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {claims.map((c) => (
                    <tr key={c.id}>
                      <td>{c.text}</td>
                      <td className="mono">{c.module ?? "—"}</td>
                      <td>
                        <Badge tone={verdictTone(c.verdict)}>{c.verdict}</Badge>
                      </td>
                      <td className="actions">
                        <button type="button" className="btn btn-sm" onClick={() => void setClaimVerdict(c.id, "verified")}>
                          Verify
                        </button>
                        <button type="button" className="btn btn-sm" onClick={() => void setClaimVerdict(c.id, "violated")}>
                          Violate
                        </button>
                        <button type="button" className="btn btn-sm" onClick={() => void setClaimVerdict(c.id, "untestable")}>
                          Untestable
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}

      {tab === "tests" && (
        <>
          {tests.length === 0 ? (
            <Empty />
          ) : (
            <div className="table-wrap card">
              <table>
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Emitter</th>
                    <th>Path</th>
                    <th>Sabotage gate</th>
                    <th>Verify</th>
                  </tr>
                </thead>
                <tbody>
                  {tests.map((tst) => (
                    <tr key={tst.id}>
                      <td>{tst.name}</td>
                      <td className="mono">{tst.emitter}</td>
                      <td className="mono">{tst.rel_path || tst.repo_path || "—"}</td>
                      <td>
                        <Badge tone={tst.sabotage_passed ? "ok" : "warn"}>
                          {tst.sabotage_passed ? "Killed mutant" : "Pending"}
                        </Badge>
                      </td>
                      <td>
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={sabotagingId === tst.id}
                          onClick={() => void runSabotage(tst.id)}
                        >
                          {sabotagingId === tst.id ? "Testing..." : "Run Sabotage"}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </>
  );
}
