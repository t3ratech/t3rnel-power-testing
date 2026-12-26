import { Eye, Globe, Play, ShieldCheck, UserCheck } from "lucide-react";
import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  api,
  surfaceKindLabel,
  type JourneyRow,
  type JourneyRunResponse,
  type LatestSurfaceSummaryResponse,
  type PersonaRow,
  type ScopeVerifyResponse,
  type SurfaceRow,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";

export function Surfaces() {
  const { connected, projectId, activeRunId } = useApp();
  const [surfaces, setSurfaces] = useState<SurfaceRow[]>([]);
  const [personas, setPersonas] = useState<PersonaRow[]>([]);
  const [journeys, setJourneys] = useState<JourneyRow[]>([]);
  const [toast, setToast] = useState("");

  const [surfName, setSurfName] = useState("");
  const [surfKind, setSurfKind] = useState("web_consumer");
  const [surfBase, setSurfBase] = useState("");
  const [surfDriver, setSurfDriver] = useState("t3rnel");
  const [surfEnv, setSurfEnv] = useState("local");

  const [pName, setPName] = useState("");
  const [pRole, setPRole] = useState("");
  const [pCreds, setPCreds] = useState("");
  const [pLocale, setPLocale] = useState("en-US");

  const [jName, setJName] = useState("");
  const [jVariant, setJVariant] = useState("happy");
  const [jPath, setJPath] = useState("/api/health");
  const [runningJid, setRunningJid] = useState<string | null>(null);
  const [journeyTrace, setJourneyTrace] = useState<JourneyRunResponse | null>(null);

  const [scopeUrl, setScopeUrl] = useState("");
  const [scopeMode, setScopeMode] = useState<"well_known" | "attestation">("well_known");
  const [scopeToken, setScopeToken] = useState("");
  const [scopeResult, setScopeResult] = useState<ScopeVerifyResponse | null>(null);
  const [verifyingScope, setVerifyingScope] = useState(false);
  const [surfaceSummary, setSurfaceSummary] = useState<LatestSurfaceSummaryResponse | null>(null);
  const [loadingSummaryId, setLoadingSummaryId] = useState<string | null>(null);

  const loadAll = useCallback(async () => {
    if (!connected || !projectId) {
      setSurfaces([]);
      setPersonas([]);
      setJourneys([]);
      return;
    }
    try {
      const [sRes, pRes, jRes] = await Promise.all([
        api.listSurfaces(projectId),
        api.listPersonas(projectId),
        api.listJourneys(projectId),
      ]);
      setSurfaces(sRes.surfaces);
      setPersonas(pRes.personas);
      setJourneys(jRes.journeys);
      if (!scopeUrl && sRes.surfaces[0]?.base) {
        setScopeUrl(sRes.surfaces[0].base);
      }
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load surface data");
    }
  }, [connected, projectId, scopeUrl]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  async function addSurface(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !surfName.trim()) return;
    try {
      await api.createSurface(projectId, {
        name: surfName.trim(),
        kind: surfKind,
        base: surfBase.trim() || undefined,
        driver: surfDriver,
        env: surfEnv,
      });
      setSurfName("");
      setSurfBase("");
      setToast("Surface registered.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Surface creation failed");
    }
  }

  async function updateDriver(s: SurfaceRow, driver: string) {
    if (!projectId) return;
    try {
      await api.updateSurface(projectId, s.id, { driver: driver || "" });
      setToast(`Driver for "${s.name}" set to ${driver || "default"}.`);
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Driver update failed");
      await loadAll();
    }
  }

  async function addPersona(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !pName.trim()) return;
    try {
      await api.createPersona(projectId, {
        name: pName.trim(),
        role: pRole.trim() || undefined,
        credential_refs: pCreds
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        locale: pLocale.trim() || undefined,
      });
      setPName("");
      setPRole("");
      setPCreds("");
      setToast("Persona registered.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Persona creation failed");
    }
  }

  async function addQuickJourney(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !jName.trim()) return;
    const base = surfaces[0]?.base?.replace(/\/+$/, "") || "http://127.0.0.1:8080";
    const path = jPath.trim().startsWith("http")
      ? jPath.trim()
      : `${base}${jPath.trim().startsWith("/") ? jPath.trim() : `/${jPath.trim()}`}`;
    try {
      await api.createJourney(projectId, {
        name: jName.trim(),
        variant: jVariant,
        repeat: 1,
        intent: `HTTP verification against ${path}`,
        steps: [
          {
            id: "step-1",
            kind: "api",
            method: "GET",
            path,
            headers: {},
          },
        ],
      });
      setJName("");
      setToast("Journey compiled.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Journey creation failed");
    }
  }

  async function handleRunJourney(jid: string) {
    setRunningJid(jid);
    setToast("");
    try {
      const res = await api.runJourney(jid, activeRunId || undefined);
      setJourneyTrace(res);
      setToast(
        res.verified
          ? `Journey verified (${res.trace.steps.length} steps).`
          : `Journey failed: ${res.failure ?? "assertion error"}`
      );
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Journey execution failed");
    } finally {
      setRunningJid(null);
    }
  }

  async function inspectSurface(surface: SurfaceRow) {
    if (!projectId) return;
    setLoadingSummaryId(surface.id);
    setToast("");
    try {
      const res = await api.latestSurfaceSummary(projectId, surface.id);
      setSurfaceSummary(res);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load surface summary");
    } finally {
      setLoadingSummaryId(null);
    }
  }

  async function handleVerifyScope(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !scopeUrl.trim()) return;
    setVerifyingScope(true);
    setToast("");
    try {
      const res = await api.verifyScope(projectId, {
        target_url: scopeUrl.trim(),
        mode: scopeMode,
        expected_token: scopeToken.trim() || undefined,
      });
      setScopeResult(res);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Scope verification error");
    } finally {
      setVerifyingScope(false);
    }
  }

  return (
    <>
      <h1>Surfaces, Personas &amp; Journeys</h1>
      {toast && <Notice message={toast} />}

      <section className="card stack" aria-labelledby="surf-h">
        <div className="row-between">
          <h2 id="surf-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <Globe size={18} />
            Surfaces ({surfaces.length})
          </h2>
        </div>

        <form onSubmit={(e) => void addSurface(e)} className="row">
          <label className="field">
            <span>Name</span>
            <input
              type="text"
              value={surfName}
              onChange={(e) => setSurfName(e.target.value)}
              placeholder="consumer-web"
              required
            />
          </label>
          <label className="field">
            <span>Kind</span>
            <select value={surfKind} onChange={(e) => setSurfKind(e.target.value)}>
              <option value="web_consumer">web.consumer</option>
              <option value="web_provider">web.provider</option>
              <option value="web_admin">web.admin</option>
              <option value="api_rest">api.rest</option>
              <option value="mcp">mcp</option>
              <option value="android_consumer">android.consumer</option>
            </select>
          </label>
          <label className="field grow">
            <span>Base URL / Package</span>
            <input
              type="text"
              value={surfBase}
              onChange={(e) => setSurfBase(e.target.value)}
              placeholder="http://127.0.0.1:3000"
            />
          </label>
          <label className="field">
            <span>Driver</span>
            <select value={surfDriver} onChange={(e) => setSurfDriver(e.target.value)}>
              <option value="t3rnel">t3rnel</option>
              <option value="playwright-mcp">playwright-mcp</option>
              <option value="cdp">cdp</option>
              <option value="flutter-web">flutter-web</option>
            </select>
          </label>
          <label className="field">
            <span>Env</span>
            <select value={surfEnv} onChange={(e) => setSurfEnv(e.target.value)}>
              <option value="local">local</option>
              <option value="staging">staging</option>
              <option value="production">production</option>
            </select>
          </label>
          <button type="submit" className="btn btn-primary" disabled={!connected || !projectId}>
            Add surface
          </button>
        </form>

        {surfaces.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Kind</th>
                  <th>Env</th>
                  <th>Driver</th>
                  <th>Endpoint / Package</th>
                  <th>Inspect</th>
                </tr>
              </thead>
              <tbody>
                {surfaces.map((s) => (
                  <tr key={s.id}>
                    <td><strong>{s.name}</strong></td>
                    <td className="mono">{surfaceKindLabel(s.kind)}</td>
                    <td>
                      <Badge tone={s.env === "production" ? "bad" : s.env === "staging" ? "warn" : "ok"}>
                        {s.env}
                      </Badge>
                    </td>
                    <td>
                      <select
                        className="mono"
                        value={s.driver ?? ""}
                        disabled={!connected || !projectId}
                        onChange={(e) => void updateDriver(s, e.target.value)}
                      >
                        <option value="">default</option>
                        <option value="t3rnel">t3rnel</option>
                        <option value="playwright-mcp">playwright-mcp</option>
                        <option value="cdp">cdp</option>
                        <option value="flutter-web">flutter-web</option>
                      </select>
                    </td>
                    <td className="mono">{s.base ?? s.package ?? "—"}</td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        disabled={!connected || !projectId || loadingSummaryId === s.id}
                        onClick={() => void inspectSurface(s)}
                      >
                        <Eye size={13} />
                        {loadingSummaryId === s.id ? "Loading..." : "Latest output"}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {surfaceSummary && (
          <div className="card stack">
            <div className="row-between">
              <strong>
                Latest Surface Summary: {surfaceSummary.surface.name}
              </strong>
              <div className="row" style={{ gap: "0.75rem" }}>
                <Badge tone="neutral">Grade: {surfaceSummary.overall_grade}</Badge>
                <span className="mono muted">
                  obs={surfaceSummary.counts.observations} | findings={surfaceSummary.counts.findings} | claims={surfaceSummary.counts.claims}
                </span>
              </div>
            </div>
            <div className="muted mono">
              Latest run:{" "}
              {surfaceSummary.latest_run
                ? `${surfaceSummary.latest_run.name} (${surfaceSummary.latest_run.state})`
                : "none"}
            </div>
            {surfaceSummary.findings.length > 0 && (
              <ul className="plain">
                {surfaceSummary.findings.slice(0, 6).map((f) => (
                  <li key={f.id} className="mono">
                    [{f.severity}] {f.title} ({f.status})
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="pers-h">
        <h2 id="pers-h" className="row" style={{ alignItems: "center", margin: 0 }}>
          <UserCheck size={18} />
          Personas ({personas.length})
        </h2>

        <form onSubmit={(e) => void addPersona(e)} className="row">
          <label className="field">
            <span>Persona name</span>
            <input
              type="text"
              value={pName}
              onChange={(e) => setPName(e.target.value)}
              placeholder="buyer-alice"
              required
            />
          </label>
          <label className="field">
            <span>Role</span>
            <input
              type="text"
              value={pRole}
              onChange={(e) => setPRole(e.target.value)}
              placeholder="customer"
            />
          </label>
          <label className="field grow">
            <span>Credential refs ($VAULT:...)</span>
            <input
              type="text"
              value={pCreds}
              onChange={(e) => setPCreds(e.target.value)}
              placeholder="ALICE_TOKEN, ALICE_PASS"
            />
          </label>
          <label className="field">
            <span>Locale</span>
            <input
              type="text"
              value={pLocale}
              onChange={(e) => setPLocale(e.target.value)}
              placeholder="en-US"
            />
          </label>
          <button type="submit" className="btn btn-primary" disabled={!connected || !projectId}>
            Add persona
          </button>
        </form>

        {personas.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Role</th>
                  <th>Locale</th>
                  <th>Credential refs</th>
                </tr>
              </thead>
              <tbody>
                {personas.map((p) => (
                  <tr key={p.id}>
                    <td><strong>{p.name}</strong></td>
                    <td className="mono">{p.role ?? "—"}</td>
                    <td className="mono">{p.locale ?? "—"}</td>
                    <td className="mono">
                      {p.credential_refs.length > 0 ? p.credential_refs.join(", ") : "—"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="jrn-h">
        <h2 id="jrn-h" style={{ margin: 0 }}>Journeys ({journeys.length})</h2>

        <form onSubmit={(e) => void addQuickJourney(e)} className="row">
          <label className="field">
            <span>Journey name</span>
            <input
              type="text"
              value={jName}
              onChange={(e) => setJName(e.target.value)}
              placeholder="health-smoke"
              required
            />
          </label>
          <label className="field">
            <span>Variant</span>
            <select value={jVariant} onChange={(e) => setJVariant(e.target.value)}>
              <option value="happy">happy</option>
              <option value="adversarial">adversarial</option>
              <option value="edge">edge</option>
            </select>
          </label>
          <label className="field grow">
            <span>API GET path or full URL</span>
            <input
              type="text"
              value={jPath}
              onChange={(e) => setJPath(e.target.value)}
              placeholder="/api/health"
            />
          </label>
          <button type="submit" className="btn btn-primary" disabled={!connected || !projectId}>
            Create journey
          </button>
        </form>

        {journeys.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Variant</th>
                  <th>Steps</th>
                  <th>Repeat</th>
                  <th>Intent</th>
                  <th>Execute</th>
                </tr>
              </thead>
              <tbody>
                {journeys.map((j) => (
                  <tr key={j.id}>
                    <td><strong>{j.name}</strong></td>
                    <td className="mono">{j.variant}</td>
                    <td className="tabular">{j.steps.length}</td>
                    <td className="tabular">{Math.max(1, j.repeat)}</td>
                    <td className="muted">{j.intent ?? "—"}</td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        disabled={runningJid === j.id}
                        onClick={() => void handleRunJourney(j.id)}
                      >
                        <Play size={13} />
                        {runningJid === j.id ? "Running..." : "Run now"}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {journeyTrace && (
          <div className={`card stack ${journeyTrace.verified ? "accent-ok" : "accent-bad"}`}>
            <div className="row-between">
              <strong>
                Execution trace ({journeyTrace.verified ? "VERIFIED" : "FAILED"})
              </strong>
              <span className="mono muted">run={journeyTrace.run_id}</span>
            </div>
            {journeyTrace.failure && <Notice message={journeyTrace.failure} />}
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>Step</th>
                    <th>Hop</th>
                    <th>Result</th>
                    <th>Duration</th>
                    <th>Detail</th>
                  </tr>
                </thead>
                <tbody>
                  {journeyTrace.trace.steps.map((st, idx) => (
                    <tr key={`${st.step_id}-${idx}`}>
                      <td className="mono">{st.step_id}</td>
                      <td className="mono">{st.hop}</td>
                      <td>
                        <Badge tone={st.ok ? "ok" : "bad"}>{st.ok ? "pass" : "fail"}</Badge>
                      </td>
                      <td className="tabular mono">{st.duration_ms} ms</td>
                      <td className="muted">{st.detail ?? "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="scope-h">
        <h2 id="scope-h" className="row" style={{ alignItems: "center", margin: 0 }}>
          <ShieldCheck size={18} />
          Scope Ownership &amp; Signed Attestation
        </h2>
        <form onSubmit={(e) => void handleVerifyScope(e)} className="row">
          <label className="field grow">
            <span>Target URL</span>
            <input
              type="url"
              value={scopeUrl}
              onChange={(e) => setScopeUrl(e.target.value)}
              placeholder="https://staging.example.com"
              required
            />
          </label>
          <label className="field">
            <span>Verification mode</span>
            <select
              value={scopeMode}
              onChange={(e) =>
                setScopeMode(e.target.value as "well_known" | "attestation")
              }
            >
              <option value="well_known">File on the site: .well-known/t3pt-ownership</option>
              <option value="attestation">Issue Signed Scope Attestation</option>
            </select>
          </label>
          {scopeMode === "well_known" && (
            <label className="field">
              <span>Token in the file</span>
              <input
                type="text"
                value={scopeToken}
                onChange={(e) => setScopeToken(e.target.value)}
                placeholder="t3pt-verify=..."
              />
            </label>
          )}
          <button
            type="submit"
            className="btn btn-primary"
            disabled={!connected || !projectId || verifyingScope}
          >
            {verifyingScope ? "Checking..." : "Verify scope"}
          </button>
        </form>

        {scopeResult && (
          <div className={`card stack ${scopeResult.verified ? "accent-ok" : "accent-bad"}`}>
            <div className="row-between">
              <span>
                Mode: <strong className="mono">{scopeResult.mode}</strong>
              </span>
              <Badge tone={scopeResult.verified ? "ok" : "bad"}>
                {scopeResult.verified ? "Verified" : "Unverified"}
              </Badge>
            </div>
            {scopeResult.url && (
              <div className="mono muted">
                GET {scopeResult.url} (HTTP {scopeResult.status ?? 0})
              </div>
            )}
            {scopeResult.excerpt && <pre className="mono">{scopeResult.excerpt}</pre>}
            {scopeResult.error && <div className="muted">{scopeResult.error}</div>}
            {scopeResult.attestation && (
              <div className="stack">
                <div className="mono muted">
                  ID: {scopeResult.attestation.id} | Algo: {scopeResult.attestation.algo} | Expires:{" "}
                  {new Date(scopeResult.attestation.expires_at).toLocaleString()}
                </div>
                <div className="mono" style={{ wordBreak: "break-all" }}>
                  Signature: {scopeResult.attestation.signature_hex}
                </div>
              </div>
            )}
          </div>
        )}
      </section>
    </>
  );
}
