import { useCallback, useEffect, useState, type ChangeEvent, type FormEvent } from "react";
import { api, type DocumentRow, type DocumentSpanRow } from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";

export function Documents() {
  const { connected, projectId } = useApp();
  const [docs, setDocs] = useState<DocumentRow[]>([]);
  const [title, setTitle] = useState("");
  const [docType, setDocType] = useState("spec");
  const [body, setBody] = useState("");
  const [extractClaims, setExtractClaims] = useState(true);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState("");
  const [expandedId, setExpandedId] = useState<string>("");
  const [spans, setSpans] = useState<DocumentSpanRow[]>([]);

  const loadDocs = useCallback(async () => {
    if (!connected || !projectId) {
      setDocs([]);
      return;
    }
    try {
      const res = await api.listDocuments(projectId);
      setDocs(res.documents);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to load documents");
    }
  }, [connected, projectId]);

  useEffect(() => {
    void loadDocs();
  }, [loadDocs]);

  async function onFileSelect(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    if (!title.trim()) {
      setTitle(file.name.replace(/\.[^.]+$/, ""));
    }
    setBody(text);
  }

  async function onIngest(e: FormEvent) {
    e.preventDefault();
    if (!projectId || !body.trim()) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.ingestDocument(projectId, {
        title: title.trim() || "Specification",
        doc_type: docType,
        source_uri: "console",
        body,
        extract_claims: extractClaims,
      });
      setTitle("");
      setBody("");
      await loadDocs();
      setToast(
        `Ingested document: ${res.span_count} spans parsed${res.extraction === "pending" ? "; the Archivist writes its claims in the next cycle of a run" : ""} (SHA-512 ${res.sha512.slice(0, 12)}...).`
      );
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Ingest failed");
    } finally {
      setBusy(false);
    }
  }

  async function toggleSpans(docId: string) {
    if (expandedId === docId) {
      setExpandedId("");
      setSpans([]);
      return;
    }
    setExpandedId(docId);
    try {
      const res = await api.listDocumentSpans(docId);
      setSpans(res.spans);
    } catch {
      setSpans([]);
    }
  }

  return (
    <>
      <h1>{t("documents.title")}</h1>

      <form onSubmit={(e) => void onIngest(e)} className="card stack">
        <div className="row">
          <label className="field grow">
            <span>Document title</span>
            <input
              type="text"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="e.g. Checkout Flow Specification"
            />
          </label>
          <label className="field">
            <span>Kind</span>
            <select value={docType} onChange={(e) => setDocType(e.target.value)}>
              <option value="spec">Specification</option>
              <option value="api_doc">API Reference</option>
              <option value="guide">User Guide</option>
              <option value="legal">Legal / Consent</option>
            </select>
          </label>
        </div>

        <label className="field">
          <span>{t("documents.upload")}</span>
          <input type="file" accept=".md,.markdown,.txt,.json" onChange={(e) => void onFileSelect(e)} />
        </label>

        <label className="field">
          <span>{t("documents.paste")}</span>
          <textarea
            rows={7}
            value={body}
            onChange={(e) => setBody(e.target.value)}
            placeholder="# Checkout Rules&#10;&#10;Users must be able to reset passwords via email within 15 minutes..."
            required
          />
        </label>

        <div className="row-between">
          <label className="row" style={{ alignItems: "center" }}>
            <input
              type="checkbox"
              checked={extractClaims}
              onChange={(e) => setExtractClaims(e.target.checked)}
            />
            <span>Let the Archivist write claims from it</span>
          </label>
          <button type="submit" className="btn btn-primary" disabled={!connected || !projectId || busy}>
            {busy ? "Ingesting..." : "Ingest document"}
          </button>
        </div>
        <p className="muted">{t("documents.hint")}</p>
      </form>

      {toast && <Notice message={toast} />}

      <h2>Ingested documents</h2>
      {docs.length === 0 ? (
        <Empty />
      ) : (
        <ul className="plain list-cards">
          {docs.map((d) => (
            <li key={d.id} className="card stack">
              <div className="row-between">
                <div>
                  <strong>{d.title}</strong>{" "}
                  {d.doc_type && <Badge tone="neutral">{d.doc_type}</Badge>}
                  <div className="muted mono">
                    spans: {d.span_count} | sha512: {d.sha512.slice(0, 16)}...
                  </div>
                </div>
                <button type="button" className="btn btn-sm" onClick={() => void toggleSpans(d.id)}>
                  {expandedId === d.id ? "Hide spans" : "Inspect spans"}
                </button>
              </div>
              {expandedId === d.id && (
                <div className="event-feed">
                  {spans.map((sp) => (
                    <div key={sp.id} className="event-row">
                      <Badge tone={sp.kind === "heading" ? "ok" : "neutral"}>{sp.kind}</Badge>{" "}
                      <span className="mono">{sp.span_id}</span>
                      <div>{sp.text}</div>
                    </div>
                  ))}
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
