import { useEffect, useState, type FormEvent } from "react";
import {
  Activity,
  BookOpen,
  Bot,
  ChevronsLeft,
  ChevronsRight,
  FileText,
  Globe,
  Grid3x3,
  KeyRound,
  LayoutDashboard,
  LockKeyhole,
  Menu,
  Moon,
  RefreshCw,
  Settings as SettingsIcon,
  ShieldAlert,
  Sun,
  SunMoon,
  X,
} from "lucide-react";
import { NavLink, Outlet, useLocation } from "react-router-dom";
import { useApp } from "../AppContext";
import { Badge } from "./Badge";
import { Notice } from "./Notice";
import { LoadingModal } from "./LoadingModal";
import { PowerTestingMark } from "./brand";
import { t, type MessageKey } from "../i18n";
import { useTheme, type ThemePref } from "../theme";

const links: { to: string; label: MessageKey; icon: typeof LayoutDashboard }[] = [
  { to: "/", label: "nav.overview", icon: LayoutDashboard },
  { to: "/runs", label: "nav.runs", icon: Activity },
  { to: "/surfaces", label: "nav.surfaces", icon: Globe },
  { to: "/agents", label: "nav.agents", icon: Bot },
  { to: "/findings", label: "nav.findings", icon: ShieldAlert },
  { to: "/ratings", label: "nav.ratings", icon: Grid3x3 },
  { to: "/documents", label: "nav.documents", icon: FileText },
  { to: "/knowledge", label: "nav.knowledge", icon: BookOpen },
  { to: "/interposer", label: "nav.interposer", icon: LockKeyhole },
  { to: "/settings", label: "nav.settings", icon: SettingsIcon },
];

const THEME_ORDER: ThemePref[] = ["auto", "light", "dark"];
const THEME_ICONS: Record<ThemePref, typeof Sun> = { auto: SunMoon, light: Sun, dark: Moon };

function useRailCollapsed(): [boolean, () => void] {
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return document.documentElement.classList.contains("t3-rail-collapsed");
    } catch {
      return false;
    }
  });
  const toggle = () => {
    setCollapsed((prev) => {
      const next = !prev;
      document.documentElement.classList.toggle("t3-rail-collapsed", next);
      try {
        if (next) localStorage.setItem("t3-rail", "collapsed");
        else localStorage.removeItem("t3-rail");
      } catch {
        /* storage unavailable */
      }
      return next;
    });
  };
  return [collapsed, toggle];
}

export function Layout() {
  const {
    connected,
    serverReachable,
    authRequired,
    hasToken,
    loading,
    health,
    projects,
    projectId,
    selectProject,
    setAuthToken,
    clearAuthToken,
    refreshAll,
  } = useApp();
  const [theme, setTheme] = useTheme();
  const [railCollapsed, toggleRail] = useRailCollapsed();
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [modalOpen, setModalOpen] = useState(false);
  const [tokenPanelOpen, setTokenPanelOpen] = useState(false);
  const [tokenDraft, setTokenDraft] = useState("");
  const location = useLocation();

  useEffect(() => {
    setDrawerOpen(false);
  }, [location.pathname]);

  useEffect(() => {
    if (loading) {
      setModalOpen(true);
      return;
    }
    const id = setTimeout(() => setModalOpen(false), 380);
    return () => clearTimeout(id);
  }, [loading]);

  const activeLink = links.find((l) => (l.to === "/" ? location.pathname === "/" : location.pathname.startsWith(l.to)));
  const ThemeIcon = THEME_ICONS[theme];
  const projectName = projects.find((p) => p.id === projectId)?.name ?? "";

  const cycleTheme = () => {
    const next = THEME_ORDER[(THEME_ORDER.indexOf(theme) + 1) % THEME_ORDER.length];
    setTheme(next);
  };

  function submitToken(e: FormEvent) {
    e.preventDefault();
    const cleaned = tokenDraft.trim();
    if (!cleaned) return;
    setAuthToken(cleaned);
    setTokenDraft("");
    setTokenPanelOpen(false);
  }

  return (
    <div className="t3-page">
      <header className="g3-header">
        <div className="g-wide g3-header-inner">
          <div className="t3-brand-zone">
            <button
              type="button"
              className="t3-menu-toggle"
              aria-label={t("nav.menu")}
              onClick={() => setDrawerOpen((v) => !v)}
            >
              {drawerOpen ? <X size={17} /> : <Menu size={17} />}
            </button>
            <a className="g-logo" href="/" aria-label={t("app.title")}>
              <PowerTestingMark size={24} />
              <span>{t("app.title")}</span>
            </a>
            <span className="t3-brand-divider" />
            <span className="t3-brand-ctx">{projectName || t("app.subtitle")}</span>
          </div>

          <div className="g-header-actions">
            <button
              type="button"
              className="t3-theme-btn"
              onClick={() => setTokenPanelOpen((v) => !v)}
              aria-label="Operator bearer token"
              title="Set or clear in-memory bearer token"
            >
              <KeyRound size={14} />
              <span className="t3-theme-code">{hasToken ? "Token" : "Auth"}</span>
            </button>
            <button
              type="button"
              className="t3-theme-btn"
              onClick={cycleTheme}
              aria-label={`Theme: ${theme}`}
              title="Switch theme (Auto / Light / Dark)"
            >
              <ThemeIcon size={14} />
              <span className="t3-theme-code">{theme.toUpperCase()}</span>
            </button>
            <Badge tone={connected ? "ok" : authRequired ? "warn" : "bad"}>
              {connected ? "API" : authRequired ? "Locked" : "Offline"}
            </Badge>
            <button
              type="button"
              className="g-btn g-btn-secondary g-btn-sm t3-hide-mobile"
              onClick={() => void refreshAll()}
              disabled={loading}
            >
              <RefreshCw size={13} />
              {t("common.refresh")}
            </button>
          </div>
        </div>
      </header>

      <div className="g-wide t3-shell">
        <aside className={`t3-sidebar${drawerOpen ? " open" : ""}`} aria-label={t("nav.label")}>
          <div className="t3-sidebar-card">
            <div className="t3-rail-top">
              <span className="t3-rail-title">{t("nav.label")}</span>
              <button
                type="button"
                className="t3-rail-toggle"
                onClick={toggleRail}
                aria-label={railCollapsed ? "Expand sidebar" : "Collapse sidebar"}
                title={railCollapsed ? "Expand sidebar" : "Collapse sidebar"}
              >
                {railCollapsed ? <ChevronsRight size={15} /> : <ChevronsLeft size={15} />}
              </button>
            </div>

            <nav>
              <ul className="t3-side-nav">
                {links.map((l) => {
                  const Icon = l.icon;
                  const label = t(l.label);
                  return (
                    <li className="t3-side-item" key={l.to}>
                      <NavLink
                        to={l.to}
                        end={l.to === "/"}
                        data-tooltip={label}
                        className={({ isActive }) => `t3-side-row${isActive ? " active" : ""}`}
                      >
                        <span className="t3-side-left">
                          <Icon size={16} />
                          <span className="t3-side-label">{label}</span>
                        </span>
                      </NavLink>
                    </li>
                  );
                })}
              </ul>
            </nav>

            {(connected || projects.length > 0) && (
              <div className="t3-side-extra t3-rail-hide">
                {connected && projects.length > 0 && (
                  <label className="field">
                    <span>{t("overview.project")}</span>
                    <select value={projectId} onChange={(e) => selectProject(e.target.value)}>
                      {projects.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <div className="sidebar-status">
                  <div className="row-between">
                    <span className="muted">API</span>
                    <Badge tone={connected ? "ok" : authRequired ? "warn" : "bad"}>
                      {connected ? "Connected" : authRequired ? "Auth required" : "Offline"}
                    </Badge>
                  </div>
                  {health && (
                    <div className="row-between">
                      <span className="muted">Store</span>
                      <span className="mono">
                        {health.backend}
                        {health.pooled ? " (pooled)" : ""}
                      </span>
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </aside>
        <div className={`t3-backdrop${drawerOpen ? " open" : ""}`} onClick={() => setDrawerOpen(false)} />

        <main>
          <nav className="t3-breadcrumbs" aria-label="Breadcrumb">
            <NavLink to="/" className="t3-crumb-link">
              {t("nav.home")}
            </NavLink>
            <span className="t3-crumb-sep">/</span>
            {activeLink ? (
              <NavLink to={activeLink.to} end={activeLink.to === "/"} className="t3-crumb-link t3-crumb-current">
                {t(activeLink.label)}
              </NavLink>
            ) : (
              <span className="t3-crumb-current">{t("nav.overview")}</span>
            )}
          </nav>

          {(authRequired || tokenPanelOpen) && (
            <section className="card stack accent-warn" aria-label="In-memory API bearer authentication">
              <div className="row-between">
                <strong>Operator / Viewer Bearer Token (memory-only)</strong>
                {hasToken && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      clearAuthToken();
                      setTokenPanelOpen(false);
                    }}
                  >
                    Clear token
                  </button>
                )}
              </div>
              {authRequired && <Notice message={t("common.authRequired")} />}
              <form onSubmit={submitToken} className="row">
                <label className="field grow">
                  <span>Bearer token (held in browser memory until reload)</span>
                  <input
                    type="password"
                    autoComplete="off"
                    value={tokenDraft}
                    onChange={(e) => setTokenDraft(e.target.value)}
                    placeholder="Paste T3PT_API_TOKEN or viewer token..."
                  />
                </label>
                <button type="submit" className="btn btn-primary" disabled={!tokenDraft.trim()}>
                  Connect
                </button>
              </form>
            </section>
          )}

          {!serverReachable && !loading && <Notice message={t("common.offline")} />}
          {health?.model_outage && (
            <Notice
              message={t("common.modelOutage")
                .replace("{since}", new Date(health.model_outage.since).toLocaleString())
                .replace("{lastTry}", new Date(health.model_outage.last_try).toLocaleString())}
            />
          )}
          <Outlet />
        </main>
      </div>

      <LoadingModal open={modalOpen} />
    </div>
  );
}
