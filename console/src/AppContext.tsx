import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import {
  api,
  ApiError,
  clearApiToken,
  getApiToken,
  setApiToken,
  setUnauthorizedHandler,
  type HealthResponse,
  type ProbesResponse,
  type ProjectRow,
  type RunRow,
} from "./api";

interface AppState {
  connected: boolean;
  serverReachable: boolean;
  authRequired: boolean;
  hasToken: boolean;
  loading: boolean;
  error: string | null;
  health: HealthResponse | null;
  probes: ProbesResponse | null;
  projects: ProjectRow[];
  projectId: string;
  runs: RunRow[];
  activeRunId: string;
  selectProject: (id: string) => void;
  selectRun: (id: string) => void;
  setAuthToken: (token: string) => void;
  clearAuthToken: () => void;
  pinBaseline: (runId: string | null) => Promise<void>;
  refreshAll: () => Promise<void>;
  refreshRuns: (pid?: string) => Promise<void>;
  createProject: (name: string, description: string) => Promise<ProjectRow>;
}

const Ctx = createContext<AppState | null>(null);
const PROJECT_KEY = "t3pt-active-project";

export function AppProvider({ children }: { children: ReactNode }) {
  const [connected, setConnected] = useState(false);
  const [serverReachable, setServerReachable] = useState(false);
  const [authRequired, setAuthRequired] = useState(false);
  const [hasToken, setHasToken] = useState(() => getApiToken().length > 0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [health, setHealth] = useState<HealthResponse | null>(null);
  const [probes, setProbes] = useState<ProbesResponse | null>(null);
  const [projects, setProjects] = useState<ProjectRow[]>([]);
  const [projectId, setProjectId] = useState<string>(() => {
    try {
      return localStorage.getItem(PROJECT_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const [runs, setRuns] = useState<RunRow[]>([]);
  const [activeRunId, setActiveRunId] = useState<string>("");

  useEffect(() => {
    setUnauthorizedHandler(() => {
      setAuthRequired(true);
      setConnected(false);
    });
    return () => setUnauthorizedHandler(null);
  }, []);

  const refreshRuns = useCallback(
    async (pid?: string) => {
      const target = pid ?? projectId;
      if (!target) {
        setRuns([]);
        setActiveRunId("");
        return;
      }
      const res = await api.listRuns(target);
      setRuns(res.runs);
      setActiveRunId((prev) => {
        if (prev && res.runs.some((r) => r.id === prev)) return prev;
        return res.runs[0]?.id ?? "";
      });
    },
    [projectId]
  );

  const refreshAll = useCallback(async () => {
    setLoading(true);
    try {
      const h = await api.health();
      setHealth(h);
      setServerReachable(true);

      const [pr, projRes] = await Promise.all([api.probes(), api.listProjects()]);
      setProbes(pr);
      setProjects(projRes.projects);
      setConnected(true);
      setAuthRequired(false);
      setError(null);

      let chosen = projectId;
      if (!chosen || !projRes.projects.some((p) => p.id === chosen)) {
        chosen = projRes.projects[0]?.id ?? "";
        setProjectId(chosen);
      }
      if (chosen) {
        const runsRes = await api.listRuns(chosen);
        setRuns(runsRes.runs);
        setActiveRunId((prev) => {
          if (prev && runsRes.runs.some((r) => r.id === prev)) return prev;
          return runsRes.runs[0]?.id ?? "";
        });
      } else {
        setRuns([]);
        setActiveRunId("");
      }
    } catch (e) {
      setConnected(false);
      if (e instanceof ApiError && e.status === 401) {
        setAuthRequired(true);
        setServerReachable(true);
        setError("Bearer authentication required by server");
      } else {
        setServerReachable(false);
        setError(e instanceof Error ? e.message : "Backend server unreachable");
      }
    } finally {
      setLoading(false);
    }
  }, [projectId]);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  // An outage of the language models begins and ends while the page is open.
  useEffect(() => {
    const id = setInterval(() => {
      api.health().then(setHealth, () => undefined);
    }, 30_000);
    return () => clearInterval(id);
  }, []);

  const selectProject = useCallback(
    (id: string) => {
      setProjectId(id);
      try {
        localStorage.setItem(PROJECT_KEY, id);
      } catch {
        /* ignore storage failures */
      }
      void refreshRuns(id);
    },
    [refreshRuns]
  );

  const setAuthToken = useCallback(
    (token: string) => {
      setApiToken(token);
      setHasToken(token.trim().length > 0);
      setAuthRequired(false);
      void refreshAll();
    },
    [refreshAll]
  );

  const clearAuthToken = useCallback(() => {
    clearApiToken();
    setHasToken(false);
    void refreshAll();
  }, [refreshAll]);

  const pinBaseline = useCallback(
    async (runId: string | null) => {
      if (!projectId) return;
      const res = await api.pinBaseline(projectId, runId);
      setProjects((prev) => prev.map((p) => (p.id === projectId ? res.project : p)));
    },
    [projectId]
  );

  const createProject = useCallback(
    async (name: string, description: string) => {
      const created = await api.createProject({ name, description });
      setProjects((prev) => [...prev, created]);
      selectProject(created.id);
      return created;
    },
    [selectProject]
  );

  return (
    <Ctx.Provider
      value={{
        connected,
        serverReachable,
        authRequired,
        hasToken,
        loading,
        error,
        health,
        probes,
        projects,
        projectId,
        runs,
        activeRunId,
        selectProject,
        selectRun: setActiveRunId,
        setAuthToken,
        clearAuthToken,
        pinBaseline,
        refreshAll,
        refreshRuns,
        createProject,
      }}
    >
      {children}
    </Ctx.Provider>
  );
}

export function useApp(): AppState {
  const ctx = useContext(Ctx);
  if (!ctx) throw new Error("useApp must be used inside AppProvider");
  return ctx;
}
