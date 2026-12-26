CREATE TABLE IF NOT EXISTS a2a_tasks (
    id uuid PRIMARY KEY,
    context_id uuid NOT NULL REFERENCES contexts(id),
    agent_id uuid NOT NULL,
    run_id uuid NOT NULL,
    kind text NOT NULL,
    state text NOT NULL DEFAULT 'submitted',
    payload jsonb NOT NULL DEFAULT '{}',
    status_message jsonb,
    artifacts jsonb NOT NULL DEFAULT '[]',
    history jsonb NOT NULL DEFAULT '[]',
    idempotency_key text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (context_id, kind, idempotency_key)
);
CREATE INDEX IF NOT EXISTS a2a_tasks_agent ON a2a_tasks(agent_id, state);
CREATE INDEX IF NOT EXISTS a2a_tasks_context ON a2a_tasks(context_id);
CREATE INDEX IF NOT EXISTS a2a_tasks_run ON a2a_tasks(run_id);
