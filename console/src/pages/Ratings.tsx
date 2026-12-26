import { Bug, Grid3x3, TrendingDown, TrendingUp } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import {
  api,
  type BugZooEvalResponse,
  type RatingCubeResponse,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";

function gradeClass(grade: string): string {
  switch (grade.toUpperCase()) {
    case "A":
    case "B":
      return "grade-ok";
    case "C":
    case "N/A":
      return "grade-warn";
    default:
      return "grade-bad";
  }
}

export function Ratings() {
  const { connected, projectId, runs } = useApp();
  const [selectedRunId, setSelectedRunId] = useState("");
  const [cube, setCube] = useState<RatingCubeResponse | null>(null);
  const [bugzooRes, setBugzooRes] = useState<BugZooEvalResponse | null>(null);
  const [runningEval, setRunningEval] = useState<"defective" | "clean" | null>(null);
  const [toast, setToast] = useState("");

  const loadCube = useCallback(async () => {
    if (!connected || !projectId) {
      setCube(null);
      return;
    }
    try {
      const data = await api.projectRatings(projectId, selectedRunId || undefined);
      setCube(data);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load rating cube");
    }
  }, [connected, projectId, selectedRunId]);

  useEffect(() => {
    void loadCube();
  }, [loadCube]);

  async function runBugZoo(mode: "defective" | "clean") {
    setRunningEval(mode);
    setToast("");
    try {
      const res = await api.evalBugZoo(mode);
      setBugzooRes(res);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "BugZoo evaluation failed");
    } finally {
      setRunningEval(null);
    }
  }

  return (
    <>
      <div className="row-between" style={{ marginBottom: "1rem" }}>
        <h1 style={{ margin: 0 }}>Rating Cube &amp; Bug Zoo Calibration</h1>
        {connected && runs.length > 0 && (
          <label className="row" style={{ alignItems: "center" }}>
            <span className="muted">Scope run</span>
            <select
              value={selectedRunId}
              onChange={(e) => setSelectedRunId(e.target.value)}
            >
              <option value="">Latest active run</option>
              {runs.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name} ({r.state})
                </option>
              ))}
            </select>
          </label>
        )}
      </div>

      {toast && <Notice message={toast} />}

      {cube && (
        <>
          {cube.insufficient_data && (
            <Notice message="Insufficient verification telemetry: grade reported as N/A until observations, executable checks, or verified claims complete." />
          )}
          <div className="kpi-grid">
            <div className="kpi-card">
              <span className="kpi-label">Overall Grade</span>
              <span className="kpi-value">
                <span className={`grade-cell ${gradeClass(cube.overall_grade)}`}>
                  {cube.overall_grade}
                </span>
              </span>
            </div>
            <div className="kpi-card">
              <span className="kpi-label">Composite Score</span>
              <span className="kpi-value">
                {cube.insufficient_data || cube.overall_grade === "N/A"
                  ? "N/A"
                  : `${cube.overall_score.toFixed(1)}%`}
              </span>
            </div>
            <div className="kpi-card">
              <span className="kpi-label">Matrix Cells</span>
              <span className="kpi-value">{cube.cells.length}</span>
            </div>
            <div className="kpi-card">
              <span className="kpi-label">Blocking Defects</span>
              <span className="kpi-value">
                {cube.cells.reduce((acc, c) => acc + c.findings_blocking, 0)}
              </span>
            </div>
          </div>

          {cube.baseline_diff && (
            <section
              className={`card stack ${
                cube.baseline_diff.regressed ? "accent-bad" : "accent-ok"
              }`}
              aria-labelledby="diff-h"
            >
              <div className="row-between">
                <h2 id="diff-h" className="row" style={{ alignItems: "center", margin: 0 }}>
                  {cube.baseline_diff.regressed ? (
                    <TrendingDown size={18} />
                  ) : (
                    <TrendingUp size={18} />
                  )}
                  Baseline Regression Diff vs {cube.baseline_diff.baseline_run_name}
                </h2>
                <Badge tone={cube.baseline_diff.regressed ? "bad" : "ok"}>
                  {cube.baseline_diff.regressed ? "Regressed" : "Stable / Improved"}
                </Badge>
              </div>
              <div className="row" style={{ gap: "1.5rem" }}>
                <span className="tabular">
                  Δ Verified ratio:{" "}
                  <strong>
                    {(cube.baseline_diff.delta_verified_ratio * 100).toFixed(1)}%
                  </strong>
                </span>
                <span className="tabular">
                  Δ Critical: <strong>{cube.baseline_diff.delta_critical}</strong>
                </span>
                <span className="tabular">
                  Δ High: <strong>{cube.baseline_diff.delta_high}</strong>
                </span>
                <span className="tabular">
                  Δ Check pass rate:{" "}
                  <strong>
                    {(cube.baseline_diff.delta_check_pass_rate * 100).toFixed(1)}%
                  </strong>
                </span>
              </div>
              {cube.baseline_diff.new_blocking_titles.length > 0 && (
                <div>
                  <strong>New blocking defects:</strong>{" "}
                  <span className="muted">
                    {cube.baseline_diff.new_blocking_titles.join(" | ")}
                  </span>
                </div>
              )}
              {cube.baseline_diff.resolved_titles.length > 0 && (
                <div>
                  <strong>Resolved since baseline:</strong>{" "}
                  <span className="muted">
                    {cube.baseline_diff.resolved_titles.join(" | ")}
                  </span>
                </div>
              )}
            </section>
          )}
        </>
      )}

      <section className="card stack" aria-labelledby="cube-h">
        <h2 id="cube-h" className="row" style={{ alignItems: "center", margin: 0 }}>
          <Grid3x3 size={18} />
          3D Rating Cube (Surface × Module × CheckFamily)
        </h2>

        {!cube || cube.cells.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Surface</th>
                  <th>Module</th>
                  <th>Family</th>
                  <th>Claims</th>
                  <th>Coverage</th>
                  <th>Checks</th>
                  <th>Pass Rate</th>
                  <th>Blocking</th>
                  <th>Grade</th>
                </tr>
              </thead>
              <tbody>
                {cube.cells.map((c, idx) => (
                  <tr key={`${c.surface}-${c.module}-${c.family}-${idx}`}>
                    <td><strong>{c.surface}</strong></td>
                    <td className="mono">{c.module}</td>
                    <td className="mono">{c.family}</td>
                    <td className="tabular mono">
                      {c.claims_verified}/{c.claims_total}
                    </td>
                    <td className="tabular mono">{c.coverage_pct.toFixed(0)}%</td>
                    <td className="tabular mono">
                      {c.checks_passed}/{c.checks_passed + c.checks_failed}
                      {(c.checks_untestable ?? 0) > 0 ? ` (+${c.checks_untestable} N/A)` : ""}
                    </td>
                    <td className="tabular mono">
                      {c.grade === "N/A" ? "N/A" : `${c.pass_rate_pct.toFixed(0)}%`}
                    </td>
                    <td className="tabular">{c.findings_blocking}</td>
                    <td>
                      <span className={`grade-cell ${gradeClass(c.grade)}`}>
                        {c.grade}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="bz-h">
        <div className="row-between">
          <h2 id="bz-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <Bug size={18} />
            Bug Zoo Calibration Benchmark
          </h2>
          <div className="actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={!connected || runningEval !== null}
              onClick={() => void runBugZoo("defective")}
            >
              {runningEval === "defective"
                ? "Running Defective SUT..."
                : "Run Defective SUT (12 defects)"}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!connected || runningEval !== null}
              onClick={() => void runBugZoo("clean")}
            >
              {runningEval === "clean"
                ? "Running Clean SUT..."
                : "Run Clean SUT (FPR check)"}
            </button>
          </div>
        </div>
        <p className="muted" style={{ margin: 0 }}>
          Spawns an ephemeral 3-surface Bug Zoo target (consumer web, admin portal, and REST API), runs the
          deterministic check battery, and scores recall, precision, and false-positive rate against the 12-defect answer key.
        </p>

        {bugzooRes && (
          <div className="stack">
            <div className="kpi-grid" style={{ marginBottom: 0 }}>
              <div className="kpi-card">
                <span className="kpi-label">Recall</span>
                <span className="kpi-value">{(bugzooRes.recall * 100).toFixed(1)}%</span>
              </div>
              <div className="kpi-card">
                <span className="kpi-label">Precision</span>
                <span className="kpi-value">{(bugzooRes.precision * 100).toFixed(1)}%</span>
              </div>
              <div className="kpi-card">
                <span className="kpi-label">False Positive Rate</span>
                <span className="kpi-value">
                  {(bugzooRes.false_positive_rate * 100).toFixed(1)}%
                </span>
              </div>
              <div className="kpi-card">
                <span className="kpi-label">Checks / Latency</span>
                <span className="kpi-value">
                  {bugzooRes.checks_executed} / {bugzooRes.elapsed_ms}ms
                </span>
              </div>
            </div>
            <div className="mono muted">
              Mode: {bugzooRes.mode} | Detected ({bugzooRes.detected_check_ids.length}):{" "}
              {bugzooRes.detected_check_ids.join(", ") || "none"} | Missed:{" "}
              {bugzooRes.missed_check_ids.join(", ") || "none"} | False positives:{" "}
              {bugzooRes.false_positive_check_ids.join(", ") || "none"}
            </div>
          </div>
        )}
      </section>
    </>
  );
}
