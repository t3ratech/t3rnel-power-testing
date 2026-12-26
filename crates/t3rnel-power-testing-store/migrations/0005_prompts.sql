-- Versioned agent prompt proposals: lint/eval gated, human-approved overrides
-- over the embedded seed prompts in knowledge/prompts/.

CREATE TABLE IF NOT EXISTS prompt_versions (
    id uuid PRIMARY KEY,
    subject text NOT NULL,
    version integer NOT NULL,
    body text NOT NULL,
    status text NOT NULL DEFAULT 'proposed',
    lint_report jsonb NOT NULL DEFAULT '{}',
    eval_report jsonb NOT NULL DEFAULT '{}',
    proposed_by text NOT NULL DEFAULT 'operator',
    decided_by text,
    decided_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (subject, version)
);
CREATE INDEX IF NOT EXISTS prompt_versions_subject_status
    ON prompt_versions(subject, status, version DESC);
