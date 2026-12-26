-- What happened to a finding after it was recorded, in order. A trigger writes the status changes, so
-- no writer can skip one and a finding that changes twice within a minute keeps both steps.

CREATE TABLE IF NOT EXISTS finding_events (
    id bigserial PRIMARY KEY,
    finding_id uuid NOT NULL REFERENCES findings(id) ON DELETE CASCADE,
    status text,
    note text NOT NULL DEFAULT '',
    at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS finding_events_finding ON finding_events(finding_id, id);

CREATE OR REPLACE FUNCTION record_finding_status() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'candidate' THEN
            INSERT INTO finding_events (finding_id, status, note)
            VALUES (NEW.id, NEW.status, COALESCE(NEW.judge->>'notes', ''));
        END IF;
    ELSIF NEW.status <> OLD.status THEN
        INSERT INTO finding_events (finding_id, status, note)
        VALUES (NEW.id, NEW.status,
                CASE WHEN NEW.judge IS DISTINCT FROM OLD.judge THEN COALESCE(NEW.judge->>'notes', '') ELSE '' END);
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE TRIGGER finding_status_recorded
    AFTER INSERT OR UPDATE OF status ON findings
    FOR EACH ROW EXECUTE FUNCTION record_finding_status();

-- Findings from before this table: only where they ended up is known.
INSERT INTO finding_events (finding_id, status, note, at)
SELECT id, status, COALESCE(judge->>'notes', ''), updated_at FROM findings
WHERE status <> 'candidate' ORDER BY updated_at;
