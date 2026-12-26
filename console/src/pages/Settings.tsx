import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import {
  api,
  type BrowserPrefs,
  type ProjectConfig,
  type ProjectRow,
  type SettingRow,
  type VaultEntryMeta,
} from "../api";
import { useApp } from "../AppContext";
import { Badge } from "../components/Badge";
import { Empty } from "../components/Empty";
import { Notice } from "../components/Notice";
import { t } from "../i18n";
import { useTheme, type ThemePref } from "../theme";

export function Settings() {
  const { connected, projectId, probes, refreshAll } = useApp();
  const [name, setName] = useState("OPENAI_API_KEY");
  const [provider, setProvider] = useState("openai");
  const [secret, setSecret] = useState("");
  const [vaultAlgo, setVaultAlgo] = useState("");
  const [entries, setEntries] = useState<VaultEntryMeta[]>([]);
  const [toast, setToast] = useState("");
  const [busy, setBusy] = useState(false);
  const [theme, setTheme] = useTheme();
  const [settings, setSettings] = useState<SettingRow[]>([]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [settingBusy, setSettingBusy] = useState<string | null>(null);
  const [project, setProject] = useState<ProjectRow | null>(null);
  const [browserCfg, setBrowserCfg] = useState<ProjectConfig>({});
  const [browserBusy, setBrowserBusy] = useState(false);

  const loadVault = useCallback(async () => {
    if (!connected) {
      setEntries([]);
      return;
    }
    try {
      const res = await api.listVault();
      setVaultAlgo(res.algo);
      setEntries(res.entries);
    } catch {
      /* ignore transient fetch failure */
    }
  }, [connected]);

  useEffect(() => {
    void loadVault();
  }, [loadVault]);

  const loadSettings = useCallback(async () => {
    if (!connected) {
      setSettings([]);
      return;
    }
    try {
      const res = await api.listSettings();
      setSettings(res.settings);
    } catch {
      /* ignore transient fetch failure */
    }
  }, [connected]);

  useEffect(() => {
    void loadSettings();
  }, [loadSettings]);

  const loadProject = useCallback(async () => {
    if (!connected || !projectId) {
      setProject(null);
      return;
    }
    try {
      const p = await api.getProject(projectId);
      setProject(p);
      setBrowserCfg(p.config ?? {});
    } catch {
      /* ignore transient fetch failure */
    }
  }, [connected, projectId]);

  useEffect(() => {
    void loadProject();
  }, [loadProject]);

  function setBrowserPref<K extends keyof BrowserPrefs>(key: K, value: BrowserPrefs[K]) {
    setBrowserCfg((prev) => ({
      ...prev,
      browser: { ...(prev.browser ?? {}), [key]: value },
    }));
  }

  async function saveBrowser(e: FormEvent) {
    e.preventDefault();
    if (!projectId) return;
    setBrowserBusy(true);
    setToast("");
    try {
      const updated = await api.updateProject(projectId, browserCfg);
      setProject(updated);
      setToast("Browser & session settings saved.");
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Save failed");
    } finally {
      setBrowserBusy(false);
    }
  }

  const settingsByGroup = useMemo(() => {
    const groups = new Map<string, SettingRow[]>();
    for (const s of settings) {
      const list = groups.get(s.group) ?? [];
      list.push(s);
      groups.set(s.group, list);
    }
    return [...groups.entries()];
  }, [settings]);

  async function saveSetting(key: string) {
    const value = drafts[key]?.trim();
    if (!value) return;
    setSettingBusy(key);
    try {
      const res = await api.putSetting(key, value);
      await loadSettings();
      setToast(
        res.restart_required
          ? `Saved "${key}" — restart required to take effect.`
          : `Saved "${key}" — applied immediately.`
      );
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Save failed");
    } finally {
      setSettingBusy(null);
    }
  }

  async function clearSetting(key: string) {
    setSettingBusy(key);
    try {
      await api.deleteSetting(key);
      await loadSettings();
      setToast(`Cleared override "${key}".`);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Clear failed");
    } finally {
      setSettingBusy(null);
    }
  }

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!name.trim() || !secret.trim()) return;
    setBusy(true);
    setToast("");
    try {
      const res = await api.upsertVault({
        name: name.trim(),
        provider,
        secret: secret.trim(),
      });
      setSecret("");
      await loadVault();
      await refreshAll();
      setToast(`Sealed "${res.entry.name}" (${res.entry.hint}) with ${res.entry.algo}.`);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Failed to save secret");
    } finally {
      setBusy(false);
    }
  }

  async function removeEntry(entryName: string) {
    try {
      await api.deleteVault(entryName);
      await loadVault();
      await refreshAll();
      setToast(`Removed "${entryName}" from vault.`);
    } catch (err) {
      setToast(err instanceof Error ? err.message : "Delete failed");
    }
  }

  return (
    <>
      <h1>{t("settings.title")}</h1>

      <section className="card" aria-labelledby="keys-h">
        <div className="row-between">
          <h2 id="keys-h">{t("settings.keys")}</h2>
          {vaultAlgo && <Badge tone="ok">{vaultAlgo}</Badge>}
        </div>

        <form onSubmit={(e) => void save(e)} className="stack">
          <div className="row">
            <label className="field">
              <span>{t("settings.keyName")}</span>
              <input type="text" value={name} onChange={(e) => setName(e.target.value)} required />
            </label>
            <label className="field">
              <span>{t("settings.provider")}</span>
              <select value={provider} onChange={(e) => setProvider(e.target.value)}>
                <option value="openai">OpenAI / Compatible</option>
                <option value="openrouter">OpenRouter</option>
                <option value="t3rnel">T3rnel Gateway</option>
                <option value="gemini">Gemini</option>
                <option value="custom">Target Credential / Custom</option>
              </select>
            </label>
          </div>

          <label className="field">
            <span>{t("settings.key")}</span>
            <input
              type="password"
              autoComplete="off"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder="sk-..."
              required
            />
          </label>

          <div className="row">
            <button type="submit" className="btn btn-primary" disabled={!connected || busy}>
              {busy ? "Sealing..." : t("settings.save")}
            </button>
          </div>
        </form>

        <p className="muted" style={{ marginTop: "0.75rem" }}>
          {t("settings.keysNote")}
        </p>
        {toast && <Notice message={toast} />}

        <h3>Sealed secrets metadata</h3>
        {entries.length === 0 ? (
          <Empty />
        ) : (
          <div className="table-wrap">
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Provider</th>
                  <th>Hint</th>
                  <th>Algorithm</th>
                  <th>Action</th>
                </tr>
              </thead>
              <tbody>
                {entries.map((e) => (
                  <tr key={e.id}>
                    <td className="mono">{e.name}</td>
                    <td>{e.provider}</td>
                    <td className="mono">{e.hint}</td>
                    <td className="mono">{e.algo}</td>
                    <td>
                      <button type="button" className="btn btn-sm" onClick={() => void removeEntry(e.name)}>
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

      <section className="card" aria-labelledby="env-h">
        <h2 id="env-h">Environment settings</h2>
        <p className="muted" style={{ marginTop: 0 }}>
          Overrides stored in the settings table and applied over process env vars.
          Runtime-scoped values take effect immediately; restart-scoped values apply on next boot.
          Credentials belong in the vault above, not here.
        </p>
        {!connected ? (
          <Empty />
        ) : settingsByGroup.length === 0 ? (
          <p className="muted">No settings catalog available.</p>
        ) : (
          settingsByGroup.map(([group, items]) => (
            <div key={group} style={{ marginBottom: "1rem" }}>
              <h3>{group}</h3>
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>Variable</th>
                      <th>Value</th>
                      <th>Source</th>
                      <th></th>
                    </tr>
                  </thead>
                  <tbody>
                    {items.map((s) => (
                      <tr key={s.key}>
                        <td>
                          <span className="mono">{s.key}</span>
                          <div className="muted" style={{ fontSize: "0.8em" }}>{s.blurb}</div>
                        </td>
                        <td>
                          {s.secret ? (
                            <Badge tone={s.set ? "ok" : "warn"}>{s.set ? "set" : "unset"}</Badge>
                          ) : (
                            <input
                              type="text"
                              className="mono"
                              style={{ minWidth: "16rem" }}
                              placeholder={s.value ?? "unset"}
                              value={drafts[s.key] ?? ""}
                              onChange={(e) =>
                                setDrafts((d) => ({ ...d, [s.key]: e.target.value }))
                              }
                            />
                          )}
                        </td>
                        <td>
                          <Badge tone={s.source === "override" ? "ok" : s.source === "env" ? "warn" : "neutral"}>
                            {s.source}
                          </Badge>
                          {s.kind === "restart" && <Badge tone="warn">restart</Badge>}
                        </td>
                        <td>
                          {!s.secret && (
                            <span className="row" style={{ gap: "0.25rem" }}>
                              <button
                                type="button"
                                className="btn btn-sm btn-primary"
                                disabled={settingBusy === s.key || !drafts[s.key]?.trim()}
                                onClick={() => void saveSetting(s.key)}
                              >
                                Save
                              </button>
                              {s.source === "override" && (
                                <button
                                  type="button"
                                  className="btn btn-sm"
                                  disabled={settingBusy === s.key}
                                  onClick={() => void clearSetting(s.key)}
                                >
                                  Clear
                                </button>
                              )}
                            </span>
                          )}
                          {s.secret && s.source === "override" && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={settingBusy === s.key}
                              onClick={() => void clearSetting(s.key)}
                            >
                              Clear
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          ))
        )}
      </section>

      <section className="card" aria-labelledby="probes-h">
        <h2 id="probes-h">{t("settings.probes")}</h2>
        {!probes ? (
          <p className="muted">Connect `t3pt-server` to inspect database DI, cryptographic primitives, and driver readiness.</p>
        ) : (
          <div className="stack">
            <div className="row-between">
              <span>Database Dependency Injection</span>
              <span className="mono">
                backend={probes.database.backend} | pooled={String(probes.database.pooled)} |{" "}
                <Badge tone={probes.database.healthy ? "ok" : "bad"}>
                  {probes.database.healthy ? "healthy" : "unhealthy"}
                </Badge>
              </span>
            </div>
            <div className="row-between">
              <span>Cryptographic Primitives</span>
              <span className="mono">
                {probes.security.vault_algo} | {probes.security.attestation_algo} | {probes.security.hash_algo}
              </span>
            </div>
            <div className="row-between">
              <span>LLM Resolution</span>
              <Badge tone={probes.llm.configured ? "ok" : "warn"}>
                {probes.llm.configured ? `active (${probes.llm.source})` : "not configured"}
              </Badge>
            </div>
            <div className="table-wrap">
              <table>
                <thead>
                  <tr>
                    <th>Driver</th>
                    <th>Status</th>
                    <th>Detail</th>
                  </tr>
                </thead>
                <tbody>
                  {probes.drivers.map((d) => (
                    <tr key={d.name}>
                      <td className="mono">{d.name}</td>
                      <td>
                        <Badge tone={d.available ? "ok" : "warn"}>
                          {d.available ? "ready" : "unavailable"}
                        </Badge>
                      </td>
                      <td className="muted">{d.detail}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </section>

      <section className="card" aria-labelledby="browser-h">
        <h2 id="browser-h">Browser &amp; session</h2>
        {!connected || !projectId ? (
          <p className="muted">Select a project to configure its browser and session defaults.</p>
        ) : (
          <form className="stack" onSubmit={(e) => void saveBrowser(e)}>
            <p className="muted">
              Applies to <strong>{project?.name ?? "this project"}</strong> on its next run.
              Per-surface driver overrides on the Surfaces page still win.
            </p>
            <div className="row">
              <label className="field">
                <span>Engine</span>
                <select
                  value={browserCfg.browser_driver ?? "t3rnel"}
                  onChange={(e) =>
                    setBrowserCfg((prev) => ({ ...prev, browser_driver: e.target.value }))
                  }
                >
                  <option value="t3rnel">T3rnel Browser (in-house, default)</option>
                  <option value="playwright-mcp">Playwright MCP</option>
                  <option value="cdp">CDP attach</option>
                  <option value="flutter-web">Flutter web</option>
                </select>
              </label>
              <label className="field">
                <span>Session mode</span>
                <select
                  value={browserCfg.browser?.session_mode ?? ""}
                  onChange={(e) =>
                    setBrowserPref(
                      "session_mode",
                      (e.target.value || null) as BrowserPrefs["session_mode"]
                    )
                  }
                >
                  <option value="">Engine default</option>
                  <option value="extension">My signed-in browser (extension)</option>
                  <option value="standalone">Isolated test browser</option>
                  <option value="auto">Auto</option>
                </select>
              </label>
              <label className="field">
                <span>Browser</span>
                <select
                  value={browserCfg.browser?.browser ?? "chrome"}
                  onChange={(e) => setBrowserPref("browser", e.target.value)}
                >
                  <option value="chrome">Chrome</option>
                  <option value="brave">Brave</option>
                  <option value="chrome-for-testing">Chrome for Testing</option>
                  <option value="chromium">Chromium</option>
                  <option value="edge">Edge</option>
                  <option value="opera">Opera</option>
                  <option value="firefox">Firefox</option>
                  <option value="safari">Safari</option>
                </select>
              </label>
            </div>
            <div className="row">
              <label className="field">
                <span>Visibility</span>
                <select
                  value={browserCfg.browser?.visibility ?? ""}
                  onChange={(e) =>
                    setBrowserPref(
                      "visibility",
                      (e.target.value || null) as BrowserPrefs["visibility"]
                    )
                  }
                >
                  <option value="">Engine default</option>
                  <option value="headed">Test visibly (headed)</option>
                  <option value="headless">Test in background (headless)</option>
                </select>
              </label>
              <label className="field">
                <span>Profile</span>
                <select
                  value={browserCfg.browser?.profile ?? ""}
                  onChange={(e) =>
                    setBrowserPref(
                      "profile",
                      (e.target.value || null) as BrowserPrefs["profile"]
                    )
                  }
                >
                  <option value="">Engine default</option>
                  <option value="signed-in">Signed-in session</option>
                  <option value="persistent">Persistent test profile</option>
                  <option value="incognito">Incognito (fresh, discarded)</option>
                </select>
              </label>
              <label className="field">
                <span>Viewport</span>
                <input
                  value={browserCfg.browser?.viewport ?? ""}
                  onChange={(e) => setBrowserPref("viewport", e.target.value || null)}
                  placeholder="1280x800"
                />
              </label>
            </div>
            {(browserCfg.browser?.session_mode === "extension" ||
              browserCfg.browser?.profile === "signed-in" ||
              (browserCfg.browser_driver ?? "t3rnel") === "t3rnel") && (
              <p className="muted">
                The T3rnel Browser engine works best with the T3rnel Browser extension and
                mcp-session-bridge installed — that is what gives you signed-in sessions and
                full testing support in your real browser. Without them it falls back to an
                isolated browser with no logins.
              </p>
            )}
            <div>
              <button type="submit" className="btn btn-primary" disabled={browserBusy}>
                {browserBusy ? "Saving…" : "Save browser settings"}
              </button>
            </div>
          </form>
        )}
      </section>

      <section className="card" aria-labelledby="connectors-h">
        <h2 id="connectors-h">Connectors</h2>
        <p className="muted">
          Browser drivers and external record connectors for exporting findings.
        </p>
        <div className="list">
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <div>
              <strong>T3rnel Browser</strong> <Badge tone="ok">Recommended</Badge>
              <p className="muted">
                Signed-in session bridge with live DOM, network, console and screenshot inspection.
                Supports Chromium-based browsers (does not support Firefox or WebKit).
              </p>
            </div>
          </div>
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <div>
              <strong>Playwright MCP</strong>
              <p className="muted">
                Cross-engine browser automation. Supports Firefox and WebKit (which T3rnel Browser
                does not), but lacks the signed-in T3rnel session bridge.
              </p>
            </div>
          </div>
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <div>
              <strong>T3rnel Connectors (t3c)</strong>
              <p className="muted">
                Idempotent export to Zoho Projects, Zoho Books, Zoho CRM, and any bring-your-own MCP server.
              </p>
            </div>
            <a
              className="btn btn-primary"
              href="https://marketplace.t3ratech.co.zw/package?slug=t3rnel-connectors"
              target="_blank"
              rel="noreferrer"
            >
              Get it
            </a>
          </div>
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <div>
              <strong>Slack notices</strong> <Badge tone="neutral">Optional extra</Badge>
              <p className="muted">
                Every finding, and every step that follows, posted in a Slack channel within a minute.
                Needs T3rnel Connectors on the Basic plan or higher. Connect it with{" "}
                <code>t3c connect slack</code>.
              </p>
            </div>
          </div>
          <div className="row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <div>
              <strong>WhatsApp notices</strong> <Badge tone="neutral">Optional extra</Badge>
              <p className="muted">
                One message to your phone for each new finding, through your WhatsApp Business account.
                Needs T3rnel Connectors on the Basic plan or higher. Connect it with{" "}
                <code>t3c connect whatsapp</code>.
              </p>
            </div>
          </div>
        </div>
      </section>

      <section className="card" aria-labelledby="look-h">
        <h2 id="look-h">{t("settings.theme")}</h2>
        <div className="row">
          <label className="field">
            <span>{t("settings.theme")}</span>
            <select value={theme} onChange={(e) => setTheme(e.target.value as ThemePref)}>
              <option value="auto">{t("settings.themeSystem")}</option>
              <option value="light">{t("settings.themeLight")}</option>
              <option value="dark">{t("settings.themeDark")}</option>
            </select>
          </label>
          <label className="field">
            <span>{t("settings.language")}</span>
            <select defaultValue="en">
              <option value="en">{t("settings.langEn")}</option>
            </select>
          </label>
        </div>
      </section>
    </>
  );
}
