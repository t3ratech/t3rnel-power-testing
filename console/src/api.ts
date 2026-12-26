export interface HealthResponse {
  status: string;
  backend: "neon" | "postgres" | "memory" | string;
  pooled: boolean;
  version: string;
  /** Set while no language model answers the workers. */
  model_outage?: { since: string; last_try: string } | null;
}

export interface DriverProbe {
  name: string;
  available: boolean;
  detail: string;
}

export interface ProbesResponse {
  database: {
    backend: string;
    pooled: boolean;
    healthy: boolean;
  };
  security: {
    vault_algo: string;
    attestation_algo: string;
    hash_algo: string;
    master_key_custom: boolean;
  };
  llm: {
    configured: boolean;
    source: string;
  };
  drivers: DriverProbe[];
}

export interface VaultEntryMeta {
  id: string;
  name: string;
  provider: string;
  algo: string;
  hint: string;
  created_at: string;
  updated_at: string;
}

export interface SettingRow {
  key: string;
  group: string;
  kind: "runtime" | "restart";
  secret: boolean;
  blurb: string;
  value: string | null;
  set: boolean;
  source: "override" | "env" | "unset";
  updated_at: string | null;
}

export interface ProjectRow {
  id: string;
  name: string;
  description: string;
  baseline_run_id?: string | null;
  config?: ProjectConfig | null;
  created_at: string;
  updated_at: string;
}

export interface BrowserPrefs {
  session_mode?: "auto" | "extension" | "standalone" | null;
  browser?: string | null;
  visibility?: "headed" | "headless" | null;
  profile?: "signed-in" | "persistent" | "incognito" | null;
  viewport?: string | null;
}

export interface ProjectConfig {
  surface_kinds?: string[];
  browser_driver?: string | null;
  repo_roots?: string[];
  scope_allow?: string[];
  scope_deny?: string[];
  emitters?: string[];
  gate?: unknown;
  knowledge_pack?: string | null;
  defaults?: unknown;
  browser?: BrowserPrefs | null;
  cloud_project_id?: string | null;
}

export type SurfaceKindValue = string | { other?: string } | Record<string, unknown>;

export function surfaceKindLabel(kind: SurfaceKindValue): string {
  if (typeof kind === "string") return kind;
  if (kind && typeof kind === "object" && "other" in kind) {
    const v = (kind as { other?: unknown }).other;
    return typeof v === "string" ? v : "other";
  }
  return String(kind);
}

export interface SurfaceRow {
  id: string;
  project_id: string;
  kind: SurfaceKindValue;
  name: string;
  base?: string | null;
  package?: string | null;
  driver?: string | null;
  env: string;
  created_at: string;
}

export interface RunRow {
  id: string;
  project_id: string;
  name: string;
  state: string;
  cycle: number;
  max_cycles: number;
  started_at: string;
  ended_at?: string | null;
  created_at: string;
}

export interface ScheduleRow {
  id: string;
  project_id: string;
  name: string;
  cron_expr?: string | null;
  interval_secs?: number | null;
  max_cycles: number;
  config: unknown;
  enabled: boolean;
  next_run_at: string;
  last_run_at?: string | null;
  last_run_id?: string | null;
  created_at: string;
  updated_at: string;
}

export interface GateMetrics {
  claims_total: number;
  claims_verified: number;
  claims_violated: number;
  claims_untestable: number;
  claims_not_tested: number;
  verified_ratio: number;
  findings_critical: number;
  findings_high: number;
  findings_medium: number;
  findings_low: number;
  flaky_count: number;
  new_findings: number;
  check_pass_rate: number;
}

export interface GateEvaluation {
  id: string;
  run_id: string;
  cycle: number;
  passed: boolean;
  reasons: string[];
  created_at: string;
}

export interface RunGateResponse {
  run_id: string;
  latest_gate: GateEvaluation | null;
  metrics: GateMetrics;
}

export interface RunEventActor {
  agent?: string;
  agent_instance?: string;
  persona?: string;
  surface?: string;
}

export interface RunEventRow {
  id: string;
  run_id: string;
  cycle: number;
  seq: number;
  kind: string;
  actor: RunEventActor | string;
  ts_wall: string;
  payload: unknown;
}

export interface RunTaskRow {
  id: string;
  context_id: string;
  agent_id: string;
  run_id: string;
  cycle: number;
  kind: string;
  state: string;
  status_message?: unknown;
  updated_at: string;
}

export interface AgentRoleCard {
  role: string;
  title: string;
  summary: string;
  model_tier: string;
  task_kinds: string[];
  tools: string[];
}

export interface AgentRegistration {
  agent_id: string;
  name: string;
  role: string;
  status: string;
  endpoint?: string | null;
  registered_at: string;
}

export interface PromptLintIssue {
  severity: string;
  rule: string;
  detail: string;
}

export interface PromptLintReport {
  passed: boolean;
  issues: PromptLintIssue[];
}

export interface PromptEvalCheck {
  name: string;
  ok: boolean;
  detail: string;
}

export interface PromptEvalReport {
  passed: boolean;
  mode: string;
  checks: PromptEvalCheck[];
}

export interface PromptVersionRow {
  id: string;
  subject: string;
  version: number;
  body: string;
  status: string;
  lint_report: PromptLintReport;
  eval_report: PromptEvalReport;
  proposed_by: string;
  decided_by?: string | null;
  decided_at?: string | null;
  created_at: string;
}

export interface FindingRow {
  id: string;
  project_id: string;
  run_id: string;
  cycle?: number | null;
  title: string;
  description: string;
  severity: string;
  status: string;
  source: string;
  surface?: string | null;
  repro?: string[];
  created_at: string;
}

export interface ClaimRow {
  id: string;
  project_id: string;
  text: string;
  module?: string | null;
  verdict: string;
  verdict_reason?: string | null;
  covered_by: string[];
  updated_at: string;
}

export interface DocumentRow {
  id: string;
  project_id: string;
  title: string;
  doc_type?: string | null;
  version?: string | null;
  source_uri: string;
  sha512: string;
  span_count: number;
  ingested_at: string;
}

export interface DocumentSpanRow {
  id: number;
  document_id: string;
  span_id: string;
  kind: string;
  text: string;
  section?: string | null;
  ordinal: number;
}

export interface InboxItem {
  id: string;
  project_id: string;
  run_id?: string | null;
  question: string;
  options: string[];
  blocking: boolean;
  answer?: string | null;
  status: string;
  created_at: string;
}

export interface ChatThread {
  id: string;
  project_id?: string | null;
  run_id?: string | null;
  title: string;
  created_at: string;
}

export interface ChatMessageRow {
  id: number;
  thread_id: string;
  role: string;
  body: string;
  created_at: string;
}

export interface CompiledTestRow {
  id: string;
  project_id: string;
  name: string;
  emitter: string;
  repo_path: string;
  rel_path: string;
  sabotage_passed: boolean;
  created_at: string;
}

export interface PersonaRow {
  id: string;
  project_id: string;
  name: string;
  role?: string | null;
  credential_refs: string[];
  locale?: string | null;
  theme?: string | null;
  viewport?: string | null;
  notes?: string | null;
}

export interface JourneyStep {
  id: string;
  kind: string;
  [key: string]: unknown;
}

export interface JourneyRow {
  id: string;
  project_id: string;
  name: string;
  claim_ids: string[];
  personas: string[];
  steps: JourneyStep[];
  variant: string;
  repeat: number;
  cleanup: JourneyStep[];
  intent?: string | null;
  created_at: string;
  updated_at: string;
}

export interface TraceStep {
  step_id: string;
  hop: string;
  ok: boolean;
  observation_id?: string | null;
  detail?: string | null;
  duration_ms: number;
}

export interface JourneyRunResponse {
  journey_id: string;
  run_id: string;
  verified: boolean;
  failure?: string | null;
  trace: {
    steps: TraceStep[];
    observations: string[];
    verified: boolean;
    failure?: string | null;
  };
}

export interface DoctorCheck {
  name: string;
  status: "pass" | "warn" | "fail" | string;
  detail: string;
}

export interface DoctorResponse {
  ok: boolean;
  backend: string;
  checks: DoctorCheck[];
}

export interface ScopeVerifyResponse {
  project_id: string;
  mode: string;
  verified: boolean;
  url?: string;
  status?: number;
  excerpt?: string;
  error?: string;
  attestation?: {
    id: string;
    algo: string;
    scope_pattern: string;
    issued_by: string;
    expires_at: string;
    signature_hex: string;
  };
}

export interface RatingCell {
  surface: string;
  module: string;
  family: string;
  claims_total: number;
  claims_verified: number;
  findings_blocking: number;
  findings_total: number;
  checks_passed: number;
  checks_failed: number;
  checks_untestable?: number;
  coverage_pct: number;
  pass_rate_pct: number;
  grade: string;
}

export interface BaselineDiff {
  baseline_run_id: string;
  baseline_run_name: string;
  delta_verified_ratio: number;
  delta_critical: number;
  delta_high: number;
  delta_check_pass_rate: number;
  new_blocking_titles: string[];
  resolved_titles: string[];
  regressed: boolean;
}

export interface RatingCubeResponse {
  project_id: string;
  run_id?: string | null;
  overall_grade: string;
  overall_score: number;
  insufficient_data?: boolean;
  cells: RatingCell[];
  baseline_diff?: BaselineDiff | null;
}

export interface ObservationRow {
  id: string;
  run_id: string;
  surface?: string | null;
  surface_id?: string | null;
  kind?: string;
  target?: string | null;
  url?: string | null;
  status?: number | null;
  summary?: unknown;
  captured_at?: string;
}

export interface LatestSurfaceSummaryResponse {
  project_id: string;
  surface: SurfaceRow;
  latest_run: RunRow | null;
  observations: ObservationRow[];
  findings: FindingRow[];
  claims: ClaimRow[];
  rating_cells: RatingCell[];
  overall_grade: string;
  overall_score: number;
  insufficient_data?: boolean;
  counts: {
    observations: number;
    findings: number;
    claims: number;
  };
}

export interface SyncStatusResponse {
  cloud_url: string;
  vault_master_key: boolean;
  cloud_token: boolean;
  cloud_project_id: string | null;
  cloud_items: number | null;
  cloud_error: string | null;
  project_findings: number;
  project_knowledge: number;
}

export interface SyncPushResponse {
  ok: boolean;
  project_id: string;
  cloud_project_id: string;
  stack_tag: string;
  pushed: number;
  unchanged: number;
  skipped_invalid: number;
}

export interface SyncPullResponse {
  ok: boolean;
  project_id: string;
  cloud_project_id: string;
  imported: number;
  skipped_duplicate: number;
  skipped_invalid: number;
  unreadable: number;
  titles: string[];
}

export interface SyncDeleteResponse {
  ok: boolean;
  cloud_project_id: string;
  deleted: number;
}

export interface BugZooEvalResponse {
  mode: "clean" | "defective" | string;
  total_seeded: number;
  detected_check_ids: string[];
  missed_check_ids: string[];
  false_positive_check_ids: string[];
  recall: number;
  precision: number;
  false_positive_rate: number;
  checks_executed: number;
  elapsed_ms: number;
}

export interface SabotageReport {
  target_name: string;
  lint_passed: boolean;
  lint_errors: string[];
  mutations_tested: number;
  mutations_caught: number;
  passed: boolean;
  summary: string;
}

export interface KnowledgeRow {
  id: string;
  project_id: string;
  kind: string;
  title: string;
  body: string;
  tags: string[];
  confidence: number;
  status: string;
  version: number;
  created_at: string;
}

export interface PromoteKnowledgeResponse {
  decision: {
    allowed: boolean;
    status: string;
    violations: string[];
    written_path?: string | null;
  };
  id?: string | null;
}

export interface InterposerRuleRow {
  id: number;
  host: string;
  path_regex?: string | null;
  headers: Record<string, string>;
  persona?: string | null;
  enabled: boolean;
  created_at: string;
}

export interface InterposerRequestRow {
  id: number;
  ts: string;
  run_id?: string | null;
  persona?: string | null;
  method: string;
  url: string;
  status?: number | null;
  duration_ms?: number | null;
  req_body_sha?: string | null;
  resp_body_sha?: string | null;
  note?: string | null;
}

export type ReportFormat = "json" | "md" | "html" | "sarif" | "junit";

export class ApiError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
    this.name = "ApiError";
  }
}

// Operator bearer token is held strictly in JS memory, never localStorage/sessionStorage.
let memoryToken = "";
let unauthorizedHandler: (() => void) | null = null;

export function setApiToken(token: string) {
  memoryToken = token.trim();
}

export function getApiToken(): string {
  return memoryToken;
}

export function clearApiToken() {
  memoryToken = "";
}

export function setUnauthorizedHandler(handler: (() => void) | null) {
  unauthorizedHandler = handler;
}

function normalizeApiUrl(path: string): string {
  return path.startsWith("/api/") && !path.startsWith("/api/v1/")
    ? `/api/v1${path.slice(4)}`
    : path;
}

function authHeaders(extra?: HeadersInit): Headers {
  const headers = new Headers(extra);
  if (memoryToken && !headers.has("Authorization")) {
    headers.set("Authorization", `Bearer ${memoryToken}`);
  }
  return headers;
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const url = normalizeApiUrl(path);
  const headers = authHeaders(init?.headers);
  if (!headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }

  const res = await fetch(url, {
    ...init,
    headers,
  });
  const text = await res.text();
  let data: unknown = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { raw: text };
    }
  }
  if (!res.ok) {
    if (res.status === 401 && unauthorizedHandler) {
      unauthorizedHandler();
    }
    const errMsg =
      typeof data === "object" && data !== null && "error" in data
        ? String((data as { error: unknown }).error)
        : `HTTP ${res.status}`;
    throw new ApiError(res.status, errMsg);
  }
  return data as T;
}

export function streamRunEvents(
  runId: string,
  sinceSeq: number,
  onEvents: (events: RunEventRow[]) => void,
  onError?: (err: Error) => void
): () => void {
  const controller = new AbortController();
  const url = `/api/v1/runs/${encodeURIComponent(runId)}/events/stream?since_seq=${Math.max(0, sinceSeq)}`;

  (async () => {
    try {
      const res = await fetch(url, {
        headers: authHeaders({ Accept: "text/event-stream" }),
        signal: controller.signal,
      });
      if (!res.ok) {
        if (res.status === 401 && unauthorizedHandler) {
          unauthorizedHandler();
        }
        throw new ApiError(res.status, `SSE HTTP ${res.status}`);
      }
      const reader = res.body?.getReader();
      if (!reader) return;

      const decoder = new TextDecoder();
      let buffer = "";

      while (!controller.signal.aborted) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });

        let boundary: number;
        while ((boundary = buffer.indexOf("\n\n")) !== -1 || (boundary = buffer.indexOf("\r\n\r\n")) !== -1) {
          const isCrlf = buffer[boundary] === "\r";
          const frame = buffer.slice(0, boundary);
          buffer = buffer.slice(boundary + (isCrlf ? 4 : 2));

          let eventType = "message";
          const dataLines: string[] = [];
          for (const rawLine of frame.split(/\r?\n/)) {
            if (rawLine.startsWith("event:")) {
              eventType = rawLine.slice(6).trim();
            } else if (rawLine.startsWith("data:")) {
              dataLines.push(rawLine.slice(5).trimStart());
            }
          }
          if (eventType === "events" && dataLines.length > 0) {
            try {
              const parsed = JSON.parse(dataLines.join("\n")) as RunEventRow[];
              if (Array.isArray(parsed) && parsed.length > 0) {
                onEvents(parsed);
              }
            } catch {
              /* ignore malformed event payload */
            }
          }
        }
      }
    } catch (err) {
      if (!controller.signal.aborted && onError) {
        onError(err instanceof Error ? err : new Error("SSE stream failed"));
      }
    }
  })();

  return () => controller.abort();
}

function reportFilename(runId: string, format: ReportFormat): string {
  switch (format) {
    case "sarif":
      return `report-${runId}.sarif.json`;
    case "junit":
      return `report-${runId}.junit.xml`;
    case "md":
      return `report-${runId}.md`;
    case "html":
      return `report-${runId}.html`;
    default:
      return `report-${runId}.json`;
  }
}

export async function downloadRunReport(runId: string, format: ReportFormat): Promise<void> {
  const res = await fetch(api.reportUrl(runId, format), {
    headers: authHeaders(),
  });
  if (!res.ok) {
    if (res.status === 401 && unauthorizedHandler) {
      unauthorizedHandler();
    }
    throw new ApiError(res.status, `Failed to export report (HTTP ${res.status})`);
  }
  const blob = await res.blob();
  const objUrl = URL.createObjectURL(blob);
  try {
    const a = document.createElement("a");
    a.href = objUrl;
    a.download = reportFilename(runId, format);
    a.rel = "noopener";
    document.body.appendChild(a);
    a.click();
    a.remove();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(objUrl), 2500);
  }
}

export const api = {
  health: () => req<HealthResponse>("/api/v1/health"),
  probes: () => req<ProbesResponse>("/api/v1/system/probes"),
  doctor: () => req<DoctorResponse>("/api/v1/system/doctor"),

  listVault: () => req<{ algo: string; entries: VaultEntryMeta[] }>("/api/v1/vault"),
  upsertVault: (body: { name: string; provider: string; secret: string }) =>
    req<{ entry: VaultEntryMeta }>("/api/v1/vault", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  deleteVault: (name: string) =>
    req<{ ok: boolean }>(`/api/v1/vault/${encodeURIComponent(name)}`, { method: "DELETE" }),

  listSettings: () => req<{ settings: SettingRow[] }>("/api/v1/settings"),
  putSetting: (key: string, value: string) =>
    req<{ ok: boolean; key: string; kind: string; restart_required: boolean }>(
      `/api/v1/settings/${encodeURIComponent(key)}`,
      { method: "PUT", body: JSON.stringify({ value }) }
    ),
  deleteSetting: (key: string) =>
    req<{ ok: boolean }>(`/api/v1/settings/${encodeURIComponent(key)}`, { method: "DELETE" }),

  listProjects: () => req<{ projects: ProjectRow[] }>("/api/v1/projects"),
  createProject: (body: { name: string; description: string }) =>
    req<ProjectRow>("/api/v1/projects", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  getProject: (pid: string) => req<ProjectRow>(`/api/v1/projects/${pid}`),
  updateProject: (pid: string, config: ProjectConfig) =>
    req<ProjectRow>(`/api/v1/projects/${pid}`, {
      method: "PATCH",
      body: JSON.stringify({ config }),
    }),
  pinBaseline: (pid: string, runId: string | null) =>
    req<{ project: ProjectRow; baseline_run_id?: string | null }>(
      `/api/v1/projects/${pid}/baseline`,
      {
        method: "POST",
        body: JSON.stringify({ run_id: runId }),
      }
    ),
  updateSurface: (
    pid: string,
    sid: string,
    body: { name?: string; base?: string; package?: string; kind?: string; driver?: string; env?: string; proxy?: boolean }
  ) =>
    req<SurfaceRow>(`/api/v1/projects/${pid}/surfaces/${sid}`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),
  verifyScope: (
    pid: string,
    body: { target_url: string; mode: string; expected_token?: string }
  ) =>
    req<ScopeVerifyResponse>(`/api/v1/projects/${pid}/scope/verify`, {
      method: "POST",
      body: JSON.stringify(body),
    }),
  projectRatings: (pid: string, runId?: string) => {
    const q = runId ? `?run_id=${encodeURIComponent(runId)}` : "";
    return req<RatingCubeResponse>(`/api/v1/projects/${pid}/ratings${q}`);
  },

  listSurfaces: (pid: string) => req<{ surfaces: SurfaceRow[] }>(`/api/v1/projects/${pid}/surfaces`),
  latestSurfaceSummary: (pid: string, surface: string) =>
    req<LatestSurfaceSummaryResponse>(
      `/api/v1/projects/${pid}/surfaces/${encodeURIComponent(surface)}/latest-summary`
    ),
  createSurface: (
    pid: string,
    body: { name: string; kind: string; base?: string; package?: string; driver?: string; env: string }
  ) =>
    req<SurfaceRow>(`/api/v1/projects/${pid}/surfaces`, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listPersonas: (pid: string) => req<{ personas: PersonaRow[] }>(`/api/v1/projects/${pid}/personas`),
  createPersona: (
    pid: string,
    body: {
      name: string;
      role?: string;
      credential_refs: string[];
      locale?: string;
      theme?: string;
      viewport?: string;
      notes?: string;
    }
  ) =>
    req<PersonaRow>(`/api/v1/projects/${pid}/personas`, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listJourneys: (pid: string) => req<{ journeys: JourneyRow[] }>(`/api/v1/projects/${pid}/journeys`),
  createJourney: (
    pid: string,
    body: { name: string; variant: string; repeat: number; intent?: string; steps: JourneyStep[] }
  ) =>
    req<JourneyRow>(`/api/v1/projects/${pid}/journeys`, {
      method: "POST",
      body: JSON.stringify(body),
    }),
  runJourney: (jid: string, runId?: string) =>
    req<JourneyRunResponse>(`/api/v1/journeys/${jid}/run`, {
      method: "POST",
      body: JSON.stringify(runId ? { run_id: runId } : {}),
    }),

  listSchedules: (pid: string) => req<{ schedules: ScheduleRow[] }>(`/api/v1/projects/${pid}/schedules`),
  createSchedule: (
    pid: string,
    body: { name: string; cron_expr?: string; interval_secs?: number; max_cycles: number; enabled?: boolean }
  ) =>
    req<{ schedule: ScheduleRow }>(`/api/v1/projects/${pid}/schedules`, {
      method: "POST",
      body: JSON.stringify(body),
    }),
  toggleSchedule: (id: string, enabled: boolean) =>
    req<{ schedule: ScheduleRow }>(`/api/v1/schedules/${id}`, {
      method: "PATCH",
      body: JSON.stringify({ enabled }),
    }),
  deleteSchedule: (id: string) =>
    req<{ ok: boolean }>(`/api/v1/schedules/${id}`, { method: "DELETE" }),

  listRuns: (pid: string) => req<{ runs: RunRow[] }>(`/api/v1/projects/${pid}/runs`),
  listRecentRuns: () => req<{ runs: RunRow[] }>("/api/v1/runs"),
  createRun: (pid: string, body: { name: string; max_cycles: number; auto_start: boolean }) =>
    req<{ run: RunRow; launched: boolean }>(`/api/v1/projects/${pid}/runs`, {
      method: "POST",
      body: JSON.stringify(body),
    }),
  startRun: (rid: string) => req<{ ok: boolean }>(`/api/v1/runs/${rid}/start`, { method: "POST", body: "{}" }),
  pauseRun: (rid: string) => req<{ ok: boolean }>(`/api/v1/runs/${rid}/pause`, { method: "POST", body: "{}" }),
  resumeRun: (rid: string) => req<{ ok: boolean }>(`/api/v1/runs/${rid}/resume`, { method: "POST", body: "{}" }),
  stopRun: (rid: string) => req<{ ok: boolean }>(`/api/v1/runs/${rid}/stop`, { method: "POST", body: "{}" }),
  steerRun: (
    rid: string,
    body: { message: string; role?: string; surface_id?: string; issued_by?: string }
  ) =>
    req<{ ok: boolean; run_id: string; seq: number; role?: string | null; surface_id?: string | null }>(
      `/api/v1/runs/${rid}/steer`,
      { method: "POST", body: JSON.stringify(body) }
    ),
  killAllRuns: () =>
    req<{ ok: boolean; stopped_count: number; stopped_runs: string[] }>("/api/v1/kill", {
      method: "POST",
      body: "{}",
    }),

  runGate: (rid: string) => req<RunGateResponse>(`/api/v1/runs/${rid}/gate`),
  runTasks: (rid: string) => req<{ tasks: RunTaskRow[] }>(`/api/v1/runs/${rid}/tasks`),
  runObservations: (rid: string, surfaceId?: string, limit = 100) => {
    const params = new URLSearchParams({ limit: String(limit) });
    if (surfaceId) params.set("surface_id", surfaceId);
    return req<{ observations: ObservationRow[] }>(
      `/api/v1/runs/${rid}/observations?${params.toString()}`
    );
  },
  runEvents: (rid: string, sinceSeq = 0) =>
    req<{ events: RunEventRow[] }>(`/api/v1/runs/${rid}/events?since_seq=${sinceSeq}&limit=200`),
  reportUrl: (rid: string, format: ReportFormat) =>
    `/api/v1/runs/${rid}/report?format=${format}`,

  listDocuments: (pid: string) => req<{ documents: DocumentRow[] }>(`/api/v1/projects/${pid}/documents`),
  ingestDocument: (
    pid: string,
    body: { title: string; doc_type?: string; source_uri: string; body: string; extract_claims: boolean }
  ) =>
    req<{ id: string; sha512: string; span_count: number; claims_extracted: number; extraction: "pending" | "none" }>(
      `/api/v1/projects/${pid}/documents`,
      { method: "POST", body: JSON.stringify(body) }
    ),
  listDocumentSpans: (did: string) => req<{ spans: DocumentSpanRow[] }>(`/api/v1/documents/${did}/spans`),

  listClaims: (pid: string, filter?: string | { verdict?: string; surface_id?: string }) => {
    const opts = typeof filter === "string" ? { verdict: filter } : (filter ?? {});
    const params = new URLSearchParams();
    if (opts.verdict) params.set("verdict", opts.verdict);
    if (opts.surface_id) params.set("surface_id", opts.surface_id);
    const q = params.toString() ? `?${params.toString()}` : "";
    return req<{ claims: ClaimRow[]; rollup: { by_verdict: Record<string, number> } }>(`/api/v1/projects/${pid}/claims${q}`);
  },
  updateClaim: (id: string, verdict: string, reason?: string) =>
    req<{ ok: boolean; claim: ClaimRow }>(`/api/v1/claims/${id}`, {
      method: "PATCH",
      body: JSON.stringify({ verdict, reason }),
    }),

  listFindings: (
    pid: string,
    filter?: string | { status?: string; surface_id?: string; run_id?: string; severity?: string }
  ) => {
    const opts = typeof filter === "string" ? { status: filter } : (filter ?? {});
    const params = new URLSearchParams();
    if (opts.status) params.set("status", opts.status);
    if (opts.surface_id) params.set("surface_id", opts.surface_id);
    if (opts.run_id) params.set("run_id", opts.run_id);
    if (opts.severity) params.set("severity", opts.severity);
    const q = params.toString() ? `?${params.toString()}` : "";
    return req<{ findings: FindingRow[] }>(`/api/v1/projects/${pid}/findings${q}`);
  },
  updateFinding: (id: string, body: { status?: string; severity?: string }) =>
    req<FindingRow>(`/api/v1/findings/${id}`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),
  waiveFinding: (id: string, body: { reason: string; waived_by?: string }) =>
    req<{ ok: boolean; finding: FindingRow }>(`/api/v1/findings/${id}/waive`, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listAgents: () => req<{ roles: AgentRoleCard[]; registered: AgentRegistration[] }>("/api/v1/agents"),

  listPromptVersions: (subject?: string) => {
    const q = subject ? `?subject=${encodeURIComponent(subject)}` : "";
    return req<{ versions: PromptVersionRow[] }>(`/api/v1/prompts${q}`);
  },
  activePrompts: () => req<{ active: Record<string, string> }>("/api/v1/prompts/active"),
  proposePrompt: (body: { subject: string; body: string; proposed_by?: string }) =>
    req<{ id: string; lint: PromptLintReport; eval: PromptEvalReport }>("/api/v1/prompts/proposals", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  approvePrompt: (id: string, decidedBy?: string) =>
    req<{ approved: boolean }>(`/api/v1/prompts/${encodeURIComponent(id)}/approve`, {
      method: "POST",
      body: JSON.stringify({ decided_by: decidedBy }),
    }),
  rejectPrompt: (id: string, decidedBy?: string) =>
    req<{ rejected: boolean }>(`/api/v1/prompts/${encodeURIComponent(id)}/reject`, {
      method: "POST",
      body: JSON.stringify({ decided_by: decidedBy }),
    }),

  listInbox: (pid?: string, status = "open") => {
    const params = new URLSearchParams();
    if (pid) params.set("project_id", pid);
    if (status) params.set("status", status);
    return req<{ items: InboxItem[] }>(`/api/v1/inbox?${params.toString()}`);
  },
  answerInbox: (id: string, answer: string) =>
    req<{ ok: boolean }>(`/api/v1/inbox/${id}/answer`, {
      method: "POST",
      body: JSON.stringify({ answer }),
    }),

  listTests: (pid: string) => req<{ tests: CompiledTestRow[] }>(`/api/v1/tests?project_id=${pid}`),
  sabotageTest: (tid: string, body: { project_id: string; source?: string }) =>
    req<SabotageReport>(`/api/v1/tests/${tid}/sabotage`, {
      method: "POST",
      body: JSON.stringify(body),
    }),

  evalBugZoo: (mode: "defective" | "clean") =>
    req<BugZooEvalResponse>("/api/v1/eval/bugzoo", {
      method: "POST",
      body: JSON.stringify({ mode }),
    }),

  searchKnowledge: (pid: string, q = "") =>
    req<{ hits: KnowledgeRow[] }>(
      `/api/v1/knowledge/search?project_id=${encodeURIComponent(pid)}&q=${encodeURIComponent(q)}&limit=50`
    ),
  promoteKnowledge: (body: {
    project_id: string;
    title: string;
    body: string;
    tags: string[];
    diff?: string;
    write_to_pack: boolean;
  }) =>
    req<PromoteKnowledgeResponse>("/api/v1/knowledge/promote", {
      method: "POST",
      body: JSON.stringify(body),
    }),

  listInterposerRules: () => req<{ rules: InterposerRuleRow[] }>("/api/v1/interposer/rules"),
  createInterposerRule: (body: {
    host: string;
    path_regex?: string;
    headers: Record<string, string>;
    persona?: string;
  }) =>
    req<{ rule: InterposerRuleRow }>("/api/v1/interposer/rules", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  deleteInterposerRule: (id: number) =>
    req<{ ok: boolean }>(`/api/v1/interposer/rules/${id}`, { method: "DELETE" }),
  listInterposerRequests: (limit = 100) =>
    req<{ requests: InterposerRequestRow[] }>(`/api/v1/interposer/requests?limit=${limit}`),

  listChatThreads: (pid?: string) => {
    const q = pid ? `?project_id=${encodeURIComponent(pid)}` : "";
    return req<{ threads: ChatThread[] }>(`/api/v1/chat/threads${q}`);
  },
  createChatThread: (body: { project_id?: string; run_id?: string; title: string }) =>
    req<{ thread: ChatThread }>("/api/v1/chat/threads", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  listChatMessages: (tid: string) => req<{ messages: ChatMessageRow[] }>(`/api/v1/chat/threads/${tid}/messages`),
  postChatMessage: (
    tid: string,
    body: { body: string; role_target?: string; project_id?: string; run_id?: string }
  ) =>
    req<{ user_message: ChatMessageRow; assistant_message: ChatMessageRow }>(
      `/api/v1/chat/threads/${tid}/messages`,
      { method: "POST", body: JSON.stringify(body) }
    ),

  syncStatus: (pid?: string) => {
    const q = pid ? `?project_id=${encodeURIComponent(pid)}` : "";
    return req<SyncStatusResponse>(`/api/v1/sync/status${q}`);
  },
  syncPush: (body: { project_id: string; cloud_project_id?: string; stack_tag?: string }) =>
    req<SyncPushResponse>("/api/v1/sync/push", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  syncPull: (body: { project_id: string; cloud_project_id?: string; stack_tag?: string; limit?: number }) =>
    req<SyncPullResponse>("/api/v1/sync/pull", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  syncDelete: (body: { project_id: string; filter: unknown }) =>
    req<SyncDeleteResponse>("/api/v1/sync/delete", {
      method: "POST",
      body: JSON.stringify(body),
    }),
};
