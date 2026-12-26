import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, type ChatMessageRow } from "../api";
import { useApp } from "../AppContext";
import { t } from "../i18n";

export function ChatPanel({
  agent,
  title,
  onClose,
}: {
  agent: string;
  title?: string;
  onClose: () => void;
}) {
  const { projectId, activeRunId } = useApp();
  const [threadId, setThreadId] = useState<string>("");
  const [messages, setMessages] = useState<ChatMessageRow[]>([]);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [err, setErr] = useState("");
  const closeRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    closeRef.current?.focus();
  }, []);

  useEffect(() => {
    let active = true;
    async function initThread() {
      setErr("");
      try {
        const list = await api.listChatThreads(projectId || undefined);
        const existing = list.threads.find((th) => th.title === `Agent: ${agent}`);
        const thread =
          existing ??
          (
            await api.createChatThread({
              project_id: projectId || undefined,
              run_id: activeRunId || undefined,
              title: `Agent: ${agent}`,
            })
          ).thread;
        if (!active) return;
        setThreadId(thread.id);
        const hist = await api.listChatMessages(thread.id);
        if (active) setMessages(hist.messages);
      } catch (e) {
        if (active) setErr(e instanceof Error ? e.message : "Chat unavailable");
      }
    }
    void initThread();
    return () => {
      active = false;
    };
  }, [agent, projectId, activeRunId]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    const trimmed = text.trim();
    if (!trimmed || !threadId || sending) return;
    setSending(true);
    setErr("");
    try {
      const res = await api.postChatMessage(threadId, {
        body: trimmed,
        role_target: agent,
        project_id: projectId || undefined,
        run_id: activeRunId || undefined,
      });
      setMessages((m) => [...m, res.user_message, res.assistant_message]);
      setText("");
    } catch (e2) {
      setErr(e2 instanceof Error ? e2.message : "Failed to send message");
    } finally {
      setSending(false);
    }
  }

  return (
    <aside className="panel" aria-label={`${t("agents.chatTitle")} ${title ?? agent}`}>
      <div className="panel-head">
        <h2>
          {t("agents.chatTitle")} {title ?? agent}
        </h2>
        <button ref={closeRef} type="button" className="btn btn-sm" onClick={onClose}>
          {t("agents.chatClose")}
        </button>
      </div>

      {err && <p className="notice">{err}</p>}

      <ul className="chat-log">
        {messages.length === 0 && (
          <li className="muted">
            Ask this role about the active project or run slash commands like <code>/help</code>,{" "}
            <code>/probes</code>, <code>/claims</code>, or <code>/findings</code>.
          </li>
        )}
        {messages.map((m) => (
          <li key={m.id}>
            <div className="muted mono">{m.role}</div>
            <p className={`msg ${m.role === "user" ? "msg-user" : "msg-bot"}`}>{m.body}</p>
          </li>
        ))}
      </ul>

      <form onSubmit={(e) => void submit(e)} className="stack">
        <label className="field">
          <span>{t("agents.chatMessage")}</span>
          <input
            type="text"
            value={text}
            onChange={(e) => setText(e.target.value)}
            disabled={!threadId || sending}
          />
        </label>
        <button type="submit" className="btn btn-primary" disabled={!threadId || sending}>
          {sending ? "Sending..." : t("agents.chatSend")}
        </button>
      </form>
    </aside>
  );
}
