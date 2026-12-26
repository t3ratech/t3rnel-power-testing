import { LockKeyhole, RefreshCw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  api,
  type InterposerRequestRow,
  type InterposerRuleRow,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";

export function Interposer() {
  const { connected } = useApp();
  const [rules, setRules] = useState<InterposerRuleRow[]>([]);
  const [requests, setRequests] = useState<InterposerRequestRow[]>([]);
  const [host, setHost] = useState("");
  const [pathRegex, setPathRegex] = useState("");
  const [persona, setPersona] = useState("");
  const [headerName, setHeaderName] = useState("Authorization");
  const [headerValue, setHeaderValue] = useState("Bearer $VAULT:API_TOKEN");
  const [toast, setToast] = useState("");

  const loadAll = useCallback(async () => {
    if (!connected) {
      setRules([]);
      setRequests([]);
      return;
    }
    try {
      const [rRes, reqRes] = await Promise.all([
        api.listInterposerRules(),
        api.listInterposerRequests(100),
      ]);
      setRules(rRes.rules);
      setRequests(reqRes.requests);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load interposer state");
    }
  }, [connected]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  async function addRule(e: FormEvent) {
    e.preventDefault();
    if (!host.trim() || !headerName.trim()) return;
    try {
      await api.createInterposerRule({
        host: host.trim(),
        path_regex: pathRegex.trim() || undefined,
        persona: persona.trim() || undefined,
        headers: { [headerName.trim()]: headerValue.trim() },
      });
      setHost("");
      setPathRegex("");
      setToast("Interposer header rule added.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to create rule");
    }
  }

  async function removeRule(id: number) {
    try {
      await api.deleteInterposerRule(id);
      setToast("Rule removed.");
      await loadAll();
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to delete rule");
    }
  }

  return (
    <>
      <div className="row-between" style={{ marginBottom: "1rem" }}>
        <h1 style={{ margin: 0 }}>Interposer Proxy &amp; $VAULT Rules</h1>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void loadAll()}
          disabled={!connected}
        >
          <RefreshCw size={14} />
          Reload traffic
        </button>
      </div>

      {toast && <Notice message={toast} />}

      <section className="card stack" aria-labelledby="rules-h">
        <div className="row-between">
          <h2 id="rules-h" className="row" style={{ alignItems: "center", margin: 0 }}>
            <LockKeyhole size={18} />
            Header-Injection Rules ({rules.length})
          </h2>
          <span className="muted mono">Supports $VAULT:SECRET_NAME substitution at proxy edge</span>
        </div>

        <form onSubmit={(e) => void addRule(e)} className="row">
          <label className="field">
            <span>Host match</span>
            <input
              type="text"
              value={host}
              onChange={(e) => setHost(e.target.value)}
              placeholder="api.staging.local"
              required
            />
          </label>
          <label className="field">
            <span>Path regex (optional)</span>
            <input
              type="text"
              value={pathRegex}
              onChange={(e) => setPathRegex(e.target.value)}
              placeholder="^/api/.*"
            />
          </label>
          <label className="field">
            <span>Persona (optional)</span>
            <input
              type="text"
              value={persona}
              onChange={(e) => setPersona(e.target.value)}
              placeholder="admin"
            />
          </label>
          <label className="field">
            <span>Header name</span>
            <input
              type="text"
              value={headerName}
              onChange={(e) => setHeaderName(e.target.value)}
              required
            />
          </label>
          <label className="field grow">
            <span>Header value / $VAULT macro</span>
            <input
              type="text"
              value={headerValue}
              onChange={(e) => setHeaderValue(e.target.value)}
              required
            />
          </label>
          <button type="submit" className="btn btn-primary" disabled={!connected}>
            Add rule
          </button>
        </form>

        {rules.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Host</th>
                  <th>Path regex</th>
                  <th>Persona</th>
                  <th>Injected headers</th>
                  <th>State</th>
                  <th>Action</th>
                </tr>
              </thead>
              <tbody>
                {rules.map((r) => (
                  <tr key={r.id}>
                    <td className="mono">{r.host}</td>
                    <td className="mono">{r.path_regex ?? "*"}</td>
                    <td className="mono">{r.persona ?? "any"}</td>
                    <td className="mono">{JSON.stringify(r.headers)}</td>
                    <td>
                      <Badge tone={r.enabled ? "ok" : "neutral"}>
                        {r.enabled ? "enabled" : "disabled"}
                      </Badge>
                    </td>
                    <td>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => void removeRule(r.id)}
                      >
                        <Trash2 size={13} />
                        Remove
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card stack" aria-labelledby="req-h">
        <h2 id="req-h" style={{ margin: 0 }}>
          Captured Request Digest Log ({requests.length})
        </h2>
        {requests.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Time</th>
                  <th>Method</th>
                  <th>URL</th>
                  <th>Status</th>
                  <th>Latency</th>
                  <th>Persona</th>
                  <th>Resp SHA-512</th>
                </tr>
              </thead>
              <tbody>
                {requests.map((rq) => (
                  <tr key={rq.id}>
                    <td className="mono muted">{new Date(rq.ts).toLocaleTimeString()}</td>
                    <td className="mono"><strong>{rq.method}</strong></td>
                    <td className="mono">{rq.url}</td>
                    <td className="tabular">
                      {rq.status != null ? (
                        <Badge
                          tone={
                            rq.status < 400 ? "ok" : rq.status < 500 ? "warn" : "bad"
                          }
                        >
                          {rq.status}
                        </Badge>
                      ) : (
                        "—"
                      )}
                    </td>
                    <td className="tabular mono">
                      {rq.duration_ms != null ? `${rq.duration_ms} ms` : "—"}
                    </td>
                    <td className="mono">{rq.persona ?? "—"}</td>
                    <td className="mono muted">
                      {rq.resp_body_sha ? rq.resp_body_sha.slice(0, 12) : "—"}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </>
  );
}
