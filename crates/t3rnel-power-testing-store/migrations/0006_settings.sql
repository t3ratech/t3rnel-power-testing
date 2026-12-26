-- Runtime-editable settings: UI-managed overrides for environment variables.
-- Secrets stay in the vault; this table holds non-secret configuration only.

CREATE TABLE IF NOT EXISTS settings (
    key text PRIMARY KEY,
    value text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
