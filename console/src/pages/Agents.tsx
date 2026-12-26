import { Check, FileCode2, ShieldCheck, X } from "lucide-react";
import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  api,
  type AgentRegistration,
  type AgentRoleCard,
  type PromptVersionRow,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { ChatPanel } from "../components/ChatPanel";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";

export function Agents() {
  const { connected } = useApp();
  const [tab, setTab] = useState<"roles" | "prompts">("roles");
  const [roles, setRoles] = useState<AgentRoleCard[]>([]);
  const [registered, setRegistered] = useState<AgentRegistration[]>([]);
  const [chatTarget, setChatTarget] = useState<AgentRoleCard | null>(null);

  const [versions, setVersions] = useState<PromptVersionRow[]>([]);
  const [activeMap, setActiveMap] = useState<Record<string, string>>({});
  const [subject, setSubject] = useState("constitution");
  const [proposedBy, setProposedBy] = useState("operator");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState("");

  const loadPrompts = useCallback(async () => {
    if (!connected) {
      setVersions([]);
      setActiveMap({});
      return;
    }
    try {
      const [vRes, aRes] = await Promise.all([api.listPromptVersions(), api.activePrompts()]);
      setVersions(vRes.versions);
      setActiveMap(aRes.active);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load prompt versions");
    }
  }, [connected]);

  useEffect(() => {
    if (!connected) {
      setRoles([]);
      setRegistered([]);
      return;
    }
    api
      .listAgents()
      .then((res) => {
        setRoles(res.roles);
        setRegistered(res.registered);
      })
      .catch(() => {
        setRoles([]);
      });
    void loadPrompts();
  }, [connected, loadPrompts]);

  const regByRole = new Map(registered.map((r) => [r.role, r]));

  async function handlePropose(e: FormEvent) {
    e.preventDefault();
    if (!body.trim()) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.proposePrompt({
        subject,
        body,
        proposed_by: proposedBy.trim() || "operator",
      });
      setBody("");
      await loadPrompts();
      setToast(
        `Proposal ${res.id.slice(0, 8)} created (lint=${res.lint.passed ? "pass" : "fail"}, eval=${
          res.eval.passed ? "pass" : "fail"
        }).`
      );
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Proposal submission failed");
    } finally {
      setBusy(false);
    }
  }

  async function handleDecision(id: string, action: "approve" | "reject") {
    setBusy(true);
    setToast("");
    try {
      if (action === "approve") {
        await api.approvePrompt(id, "console-operator");
        setToast("Prompt version approved and activated.");
      } else {
        await api.rejectPrompt(id, "console-operator");
        setToast("Prompt proposal rejected.");
      }
      await loadPrompts();
    } catch (err) {
      setToast(err instanceof Error ? err.message : `Failed to ${action} proposal`);
    } finally {
      setBusy(false);
    }
  }

  const activeOverridesCount = Object.keys(activeMap).length;

  return (
    <>
      <h1>{t("agents.title")}</h1>

      <div className="tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "roles"}
          className={`tab-btn ${tab === "roles" ? "active" : ""}`}
          onClick={() => setTab("roles")}
        >
          Agent Roles ({roles.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "prompts"}
          className={`tab-btn ${tab === "prompts" ? "active" : ""}`}
          onClick={() => setTab("prompts")}
        >
          Prompt Governance ({versions.length})
        </button>
      </div>

      {toast && <Notice message={toast} />}

      {tab === "roles" && (
        <>
          {roles.length === 0 ? (
            <Empty />
          ) : (
            <div className="table-wrap card">
              <table>
                <thead>
                  <tr>
                    <th scope="col">{t("agents.name")}</th>
                    <th scope="col">{t("agents.role")}</th>
                    <th scope="col">{t("agents.tier")}</th>
                    <th scope="col">Task kinds</th>
                    <th scope="col">{t("agents.status")}</th>
                    <th scope="col">{t("agents.actions")}</th>
                  </tr>
                </thead>
                <tbody>
                  {roles.map((r) => {
                    const reg = regByRole.get(r.role);
                    const status = reg?.status ?? "available";
                    return (
                      <tr key={r.role}>
                        <td>
                          <strong>{r.title}</strong>
                          <div className="muted">{r.summary}</div>
                        </td>
                        <td className="mono">{r.role}</td>
                        <td>
                          <Badge tone="neutral">{r.model_tier}</Badge>
                        </td>
                        <td className="mono">{r.task_kinds.join(", ") || "—"}</td>
                        <td>
                          <Badge tone={reg ? "ok" : "neutral"}>{status}</Badge>
                        </td>
                        <td className="actions">
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => setChatTarget(r)}
                          >
                            {t("agents.chat")}
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}

      {tab === "prompts" && (
        <div className="stack">
          <section className="card stack" aria-labelledby="propose-h">
            <div className="row-between">
              <h2 id="propose-h" className="row" style={{ alignItems: "center", margin: 0 }}>
                <FileCode2 size={18} />
                Propose Versioned Prompt Override
              </h2>
              <Badge tone="neutral">{activeOverridesCount} active override(s)</Badge>
            </div>
            <p className="muted" style={{ margin: 0 }}>
              Proposals are statically checked against known template placeholders and structural markers
              before approval is permitted.
            </p>
            <form onSubmit={(e) => void handlePropose(e)} className="stack">
              <div className="row">
                <label className="field">
                  <span>Subject</span>
                  <select value={subject} onChange={(e) => setSubject(e.target.value)}>
                    <option value="constitution">constitution (global rules)</option>
                    {roles.map((r) => (
                      <option key={r.role} value={r.role}>
                        {r.role} — {r.title}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="field">
                  <span>Proposed by</span>
                  <input
                    type="text"
                    value={proposedBy}
                    onChange={(e) => setProposedBy(e.target.value)}
                  />
                </label>
              </div>
              <label className="field">
                <span>Prompt template Markdown</span>
                <textarea
                  rows={6}
                  className="mono"
                  value={body}
                  onChange={(e) => setBody(e.target.value)}
                  placeholder={
                    subject === "constitution"
                      ? "C1 ... EVIDENCE ... C13 ..."
                      : "ROLE: ...\n\nPROCEDURE\n1. ...\n\nDONE WHEN\n- ..."
                  }
                  required
                />
              </label>
              <div>
                <button type="submit" className="btn btn-primary" disabled={!connected || busy}>
                  Submit &amp; Run Lint/Eval
                </button>
              </div>
            </form>
          </section>

          <section className="card stack" aria-labelledby="hist-h">
            <h2 id="hist-h" className="row" style={{ alignItems: "center", margin: 0 }}>
              <ShieldCheck size={18} />
              Prompt Version History
            </h2>
            {versions.length === 0 ? (
              <Empty />
            ) : (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>Subject</th>
                      <th>Ver</th>
                      <th>Status</th>
                      <th>Lint</th>
                      <th>Eval</th>
                      <th>Author / Decision</th>
                      <th>Actions</th>
                    </tr>
                  </thead>
                  <tbody>
                    {versions.map((v) => {
                      const lintOk = Boolean(v.lint_report?.passed);
                      const evalOk = Boolean(v.eval_report?.passed);
                      const canApprove = v.status === "proposed" && lintOk && evalOk;
                      return (
                        <tr key={v.id}>
                          <td className="mono">
                            <strong>{v.subject}</strong>
                          </td>
                          <td className="tabular mono">v{v.version}</td>
                          <td>
                            <Badge
                              tone={
                                v.status === "approved"
                                  ? "ok"
                                  : v.status === "rejected"
                                    ? "bad"
                                    : "warn"
                              }
                            >
                              {v.status}
                            </Badge>
                          </td>
                          <td>
                            <Badge tone={lintOk ? "ok" : "bad"}>{lintOk ? "pass" : "fail"}</Badge>
                          </td>
                          <td>
                            <Badge tone={evalOk ? "ok" : "bad"}>{evalOk ? "pass" : "fail"}</Badge>
                          </td>
                          <td className="muted">
                            {v.proposed_by}
                            {v.decided_by ? ` → ${v.decided_by}` : ""}
                          </td>
                          <td className="actions">
                            {v.status === "proposed" && (
                              <>
                                <button
                                  type="button"
                                  className="btn btn-sm btn-primary"
                                  disabled={busy || !canApprove}
                                  onClick={() => void handleDecision(v.id, "approve")}
                                >
                                  <Check size={12} />
                                  Approve
                                </button>
                                <button
                                  type="button"
                                  className="btn btn-sm"
                                  disabled={busy}
                                  onClick={() => void handleDecision(v.id, "reject")}
                                >
                                  <X size={12} />
                                  Reject
                                </button>
                              </>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </div>
      )}

      {chatTarget && (
        <ChatPanel
          key={chatTarget.role}
          agent={chatTarget.role}
          title={chatTarget.title}
          onClose={() => setChatTarget(null)}
        />
      )}
    </>
  );
}
