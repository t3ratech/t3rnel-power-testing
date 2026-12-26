-- The Archivist reads an uploaded document and writes its claims. An upload used to store every sentence
-- as a claim; nothing else wrote untested document claims, so those leave the scenario list. A sentence
-- that was tested keeps its place and its verdict.

ALTER TABLE documents ADD COLUMN IF NOT EXISTS extract_claims boolean NOT NULL DEFAULT true;

UPDATE claims SET stale = true, updated_at = now()
WHERE source->>'type' = 'document' AND verdict = 'not_yet_tested' AND NOT stale;
