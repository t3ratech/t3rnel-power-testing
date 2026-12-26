-- Vault secrets (PQC AEAD sealed at rest), chat history, event hash-chaining, and task cycle tracking.

ALTER TABLE events ADD COLUMN IF NOT EXISTS hash_chain text;
ALTER TABLE a2a_tasks ADD COLUMN IF NOT EXISTS cycle integer NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS vault_entries (
    id uuid PRIMARY KEY,
    name text NOT NULL UNIQUE,
    provider text NOT NULL DEFAULT 'custom',
    algo text NOT NULL,
    salt_b64 text NOT NULL,
    nonce_b64 text NOT NULL,
    ciphertext_b64 text NOT NULL,
    hint text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS chat_threads (
    id uuid PRIMARY KEY,
    project_id uuid,
    run_id uuid,
    title text NOT NULL DEFAULT 'Conductor thread',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS chat_threads_project ON chat_threads(project_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS chat_messages (
    id uuid PRIMARY KEY,
    thread_id uuid NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    role text NOT NULL,
    body text NOT NULL,
    metadata jsonb NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS chat_messages_thread ON chat_messages(thread_id, created_at);
