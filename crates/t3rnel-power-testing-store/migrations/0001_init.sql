-- Schema v1

CREATE TABLE IF NOT EXISTS projects (
    id uuid PRIMARY KEY,
    name text NOT NULL,
    description text NOT NULL DEFAULT '',
    env_tags jsonb NOT NULL DEFAULT '["local","staging"]',
    config jsonb NOT NULL DEFAULT '{}',
    knowledge_pack_version bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS runs (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    name text NOT NULL,
    state text NOT NULL DEFAULT 'draft',
    cycle integer NOT NULL DEFAULT 0,
    max_cycles integer NOT NULL DEFAULT 50,
    config jsonb NOT NULL DEFAULT '{}',
    started_at timestamptz NOT NULL DEFAULT now(),
    ended_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS runs_project ON runs(project_id, created_at DESC);

CREATE TABLE IF NOT EXISTS run_seq (
    run_id uuid PRIMARY KEY REFERENCES runs(id),
    last_seq bigint NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS events (
    id uuid NOT NULL,
    run_id uuid NOT NULL,
    cycle integer NOT NULL DEFAULT 0,
    context_id uuid,
    seq bigint NOT NULL,
    kind text NOT NULL,
    actor jsonb NOT NULL,
    causation_id uuid,
    correlation_id text,
    ts_wall timestamptz NOT NULL,
    ts_mono_ms bigint NOT NULL DEFAULT 0,
    payload jsonb NOT NULL DEFAULT '{}',
    artefacts jsonb NOT NULL DEFAULT '[]',
    schema integer NOT NULL DEFAULT 1,
    PRIMARY KEY (run_id, seq)
);
CREATE INDEX IF NOT EXISTS events_run_kind ON events(run_id, kind, seq);
CREATE INDEX IF NOT EXISTS events_context ON events(context_id, seq);
CREATE INDEX IF NOT EXISTS events_causation ON events(causation_id);

CREATE TABLE IF NOT EXISTS claims (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    text text NOT NULL,
    source jsonb NOT NULL,
    module text,
    surfaces jsonb NOT NULL DEFAULT '[]',
    verdict text NOT NULL DEFAULT 'not_yet_tested',
    verdict_reason text,
    covered_by jsonb NOT NULL DEFAULT '[]',
    stale boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS claims_project_verdict ON claims(project_id, verdict);

CREATE TABLE IF NOT EXISTS findings (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    run_id uuid NOT NULL,
    cycle integer,
    title text NOT NULL,
    description text NOT NULL DEFAULT '',
    severity text NOT NULL DEFAULT 'medium',
    status text NOT NULL DEFAULT 'candidate',
    source text NOT NULL DEFAULT '',
    surface uuid,
    state_fingerprint text,
    repro jsonb NOT NULL DEFAULT '[]',
    evidence jsonb NOT NULL DEFAULT '[]',
    judge jsonb,
    flake jsonb,
    module text,
    claim_ids jsonb NOT NULL DEFAULT '[]',
    owner_hint text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS findings_project_status ON findings(project_id, status);
CREATE INDEX IF NOT EXISTS findings_run ON findings(run_id);

CREATE TABLE IF NOT EXISTS surfaces (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    kind text NOT NULL,
    name text NOT NULL,
    base text,
    package text,
    driver text,
    proxy_of uuid,
    proxy boolean NOT NULL DEFAULT false,
    env text NOT NULL DEFAULT 'local',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS surfaces_project ON surfaces(project_id);

CREATE TABLE IF NOT EXISTS surface_states (
    id uuid PRIMARY KEY,
    surface_id uuid NOT NULL REFERENCES surfaces(id),
    fingerprint text NOT NULL,
    url_pattern text,
    title text,
    headings jsonb NOT NULL DEFAULT '[]',
    first_seen_run uuid NOT NULL,
    last_seen_run uuid NOT NULL,
    visit_count bigint NOT NULL DEFAULT 1,
    is_new boolean NOT NULL DEFAULT false,
    UNIQUE (surface_id, fingerprint)
);
CREATE INDEX IF NOT EXISTS states_surface ON surface_states(surface_id);

CREATE TABLE IF NOT EXISTS state_transitions (
    surface_id uuid NOT NULL REFERENCES surfaces(id),
    from_fingerprint text NOT NULL,
    to_fingerprint text NOT NULL,
    via text NOT NULL,
    count bigint NOT NULL DEFAULT 1,
    PRIMARY KEY (surface_id, from_fingerprint, to_fingerprint, via)
);

CREATE TABLE IF NOT EXISTS observations (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL,
    surface_id uuid NOT NULL,
    url text NOT NULL,
    state_fingerprint text NOT NULL,
    persona text,
    theme text,
    locale text,
    viewport text,
    build jsonb NOT NULL DEFAULT '{}',
    artefacts jsonb NOT NULL DEFAULT '[]',
    summary jsonb NOT NULL DEFAULT '{}',
    captured_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS obs_run ON observations(run_id, captured_at);
CREATE INDEX IF NOT EXISTS obs_fp ON observations(run_id, state_fingerprint);

CREATE TABLE IF NOT EXISTS personas (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    name text NOT NULL,
    role text,
    surfaces jsonb NOT NULL DEFAULT '[]',
    credential_refs jsonb NOT NULL DEFAULT '[]',
    locale text,
    theme text,
    viewport text,
    notes text
);

CREATE TABLE IF NOT EXISTS journeys (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    name text NOT NULL,
    claim_ids jsonb NOT NULL DEFAULT '[]',
    personas jsonb NOT NULL DEFAULT '[]',
    steps jsonb NOT NULL DEFAULT '[]',
    variant text NOT NULL DEFAULT 'happy',
    repeat integer NOT NULL DEFAULT 1,
    cleanup jsonb NOT NULL DEFAULT '[]',
    intent text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS journeys_project ON journeys(project_id);

CREATE TABLE IF NOT EXISTS documents (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    title text NOT NULL,
    doc_type text,
    version text,
    source_uri text NOT NULL,
    sha512 text NOT NULL,
    span_count integer NOT NULL DEFAULT 0,
    ingested_at timestamptz NOT NULL DEFAULT now(),
    superseded_by uuid,
    UNIQUE (project_id, sha512)
);

CREATE TABLE IF NOT EXISTS document_spans (
    id bigserial PRIMARY KEY,
    document_id uuid NOT NULL REFERENCES documents(id),
    span_id text NOT NULL,
    kind text NOT NULL,
    text text NOT NULL,
    section text,
    ordinal integer NOT NULL DEFAULT 0,
    UNIQUE (document_id, span_id)
);
CREATE INDEX IF NOT EXISTS spans_doc ON document_spans(document_id);

CREATE TABLE IF NOT EXISTS knowledge (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    kind text NOT NULL,
    title text NOT NULL,
    body text NOT NULL,
    tags jsonb NOT NULL DEFAULT '[]',
    source jsonb,
    confidence real NOT NULL DEFAULT 0.5,
    status text NOT NULL DEFAULT 'active',
    version integer NOT NULL DEFAULT 1,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS knowledge_project ON knowledge(project_id, status);

CREATE TABLE IF NOT EXISTS leases (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL,
    holder text NOT NULL,
    resource_kind text NOT NULL,
    resource_id text NOT NULL,
    expires_at timestamptz NOT NULL,
    released_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS leases_resource ON leases(resource_kind, resource_id)
    WHERE released_at IS NULL;

CREATE TABLE IF NOT EXISTS tests (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    name text NOT NULL,
    emitter text NOT NULL,
    repo_path text NOT NULL,
    rel_path text NOT NULL,
    claim_ids jsonb NOT NULL DEFAULT '[]',
    journey_id uuid,
    sabotage_passed boolean NOT NULL DEFAULT false,
    committed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS tests_project ON tests(project_id);

CREATE TABLE IF NOT EXISTS operator_inbox (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL,
    run_id uuid,
    kind text NOT NULL,
    question text NOT NULL,
    options jsonb NOT NULL DEFAULT '[]',
    blocking boolean NOT NULL DEFAULT false,
    context_refs jsonb NOT NULL DEFAULT '[]',
    answer text,
    status text NOT NULL DEFAULT 'open',
    created_at timestamptz NOT NULL DEFAULT now(),
    answered_at timestamptz
);

CREATE TABLE IF NOT EXISTS gate_evaluations (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL,
    cycle integer NOT NULL,
    passed boolean NOT NULL,
    reasons jsonb NOT NULL DEFAULT '[]',
    metrics jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS gate_run ON gate_evaluations(run_id, cycle);

CREATE TABLE IF NOT EXISTS agent_registry (
    agent_id uuid PRIMARY KEY,
    name text NOT NULL,
    role text NOT NULL,
    card jsonb NOT NULL DEFAULT '{}',
    endpoint text,
    status text NOT NULL DEFAULT 'idle',
    registered_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS contexts (
    id uuid PRIMARY KEY,
    run_id uuid NOT NULL,
    label text,
    state jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS contexts_run ON contexts(run_id);
