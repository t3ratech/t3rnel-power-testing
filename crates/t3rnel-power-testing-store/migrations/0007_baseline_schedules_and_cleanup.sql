-- Baseline pinning, scheduled runs, signed scope attestations, and settings hygiene.

ALTER TABLE projects
    ADD COLUMN IF NOT EXISTS baseline_run_id uuid REFERENCES runs(id) ON DELETE SET NULL;

ALTER TABLE runs
    ADD COLUMN IF NOT EXISTS is_baseline boolean NOT NULL DEFAULT false;

CREATE TABLE IF NOT EXISTS schedules (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name text NOT NULL,
    cron_expr text,
    interval_secs bigint,
    max_cycles integer NOT NULL DEFAULT 3,
    config jsonb NOT NULL DEFAULT '{}'::jsonb,
    enabled boolean NOT NULL DEFAULT true,
    next_run_at timestamptz NOT NULL,
    last_run_at timestamptz,
    last_run_id uuid REFERENCES runs(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS schedules_due ON schedules(enabled, next_run_at);
CREATE INDEX IF NOT EXISTS schedules_project ON schedules(project_id, created_at DESC);

CREATE TABLE IF NOT EXISTS scope_attestations (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target text NOT NULL,
    method text NOT NULL,
    token_sha512 text NOT NULL,
    issued_by text NOT NULL,
    expires_at timestamptz NOT NULL,
    verified_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS scope_attestations_project ON scope_attestations(project_id, target);

DELETE FROM settings WHERE key NOT IN (
    'T3PT_MODEL_FAST',
    'T3PT_MODEL_REASONING',
    'T3PT_MODEL_VISION',
    'T3PT_BROWSER_DRIVER',
    'T3PT_DEVICE_DRIVER',
    'T3PT_SESSION_PROFILE',
    'T3PT_PROJECT',
    'RUST_LOG'
);
