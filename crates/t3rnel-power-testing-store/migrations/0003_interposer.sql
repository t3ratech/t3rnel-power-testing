CREATE TABLE IF NOT EXISTS interposer_requests (
    id            BIGSERIAL PRIMARY KEY,
    ts            TIMESTAMPTZ NOT NULL DEFAULT now(),
    run_id        UUID,
    context_id    UUID,
    persona       TEXT,
    method        TEXT NOT NULL,
    url           TEXT NOT NULL,
    req_headers   JSONB NOT NULL DEFAULT '{}',
    req_body_sha  TEXT,
    status        INT,
    resp_headers  JSONB NOT NULL DEFAULT '{}',
    resp_body_sha TEXT,
    duration_ms   INT,
    note          TEXT
);
CREATE INDEX IF NOT EXISTS idx_interposer_run ON interposer_requests (run_id, ts);
CREATE INDEX IF NOT EXISTS idx_interposer_url  ON interposer_requests (url);

CREATE TABLE IF NOT EXISTS interposer_rules (
    id         BIGSERIAL PRIMARY KEY,
    host       TEXT NOT NULL,
    path_regex TEXT,
    headers    JSONB NOT NULL DEFAULT '{}',
    persona    TEXT,
    enabled    BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
