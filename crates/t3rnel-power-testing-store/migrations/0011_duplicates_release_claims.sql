-- Marking a finding as a duplicate sends the violated claims that no standing finding names back to
-- testing, like rejecting or fixing it does. Nobody records which finding it repeats, so a claim named
-- only by the duplicate stayed violated for good. When the retest fails, the claim joins the finding
-- that stands.

CREATE OR REPLACE TRIGGER finding_claims_released
    AFTER UPDATE OF status, claim_ids ON findings
    FOR EACH ROW
    WHEN (NEW.status IN ('rejected', 'fixed', 'duplicate')
          AND (NEW.status <> OLD.status OR NEW.claim_ids <> OLD.claim_ids))
    EXECUTE FUNCTION release_finding_claims();

-- Claims already left behind this way.
UPDATE claims c
SET verdict = 'not_yet_tested', verdict_reason = 'only a duplicate finding named it; to be tested again',
    covered_by = '[]', updated_at = now()
WHERE c.verdict = 'violated'
  AND EXISTS (SELECT 1 FROM findings d
              WHERE d.project_id = c.project_id AND d.status = 'duplicate' AND d.claim_ids ? c.id::text)
  AND NOT EXISTS (SELECT 1 FROM findings o
                  WHERE o.project_id = c.project_id AND o.status NOT IN ('rejected', 'fixed', 'duplicate')
                    AND o.claim_ids ? c.id::text);
