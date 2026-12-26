-- A rejected or fixed finding no longer says its claims are broken: each violated one goes back to
-- testing, unless another finding that still stands names it. A trigger, so no writer can skip it.
-- A duplicate neither resets a claim nor holds one: the finding it repeats decides.

CREATE OR REPLACE FUNCTION release_finding_claims() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- Two findings closing at once each see the other as open; the lock makes the later one look again.
    PERFORM 1 FROM claims
    WHERE project_id = NEW.project_id AND NEW.claim_ids ? id::text
    ORDER BY id FOR UPDATE;

    UPDATE claims c
    SET verdict = 'not_yet_tested',
        verdict_reason = 'finding ' || NEW.id || ' was ' || NEW.status || '; to be tested again',
        covered_by = '[]', updated_at = now()
    WHERE c.project_id = NEW.project_id AND c.verdict = 'violated' AND NEW.claim_ids ? c.id::text
      AND NOT EXISTS (SELECT 1 FROM findings o
                      WHERE o.project_id = NEW.project_id AND o.id <> NEW.id
                        AND o.status NOT IN ('rejected', 'fixed', 'duplicate')
                        AND o.claim_ids ? c.id::text);
    RETURN NEW;
END $$;

CREATE OR REPLACE TRIGGER finding_claims_released
    AFTER UPDATE OF status, claim_ids ON findings
    FOR EACH ROW
    WHEN (NEW.status IN ('rejected', 'fixed')
          AND (NEW.status <> OLD.status OR NEW.claim_ids <> OLD.claim_ids))
    EXECUTE FUNCTION release_finding_claims();
