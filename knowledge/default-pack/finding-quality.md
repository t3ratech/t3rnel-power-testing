# Finding Quality

## What makes a good finding

- **Title** states the defect, not the symptom ("Checkout totals ignore
  coupon" not "Something wrong on checkout").
- **Repro** is numbered, deterministic steps a human can follow.
- **Severity** follows user impact: critical = data loss/security/payments,
  high = broken core flow, medium = degraded UX, low = cosmetic.
- **Evidence** links artefacts (screenshots, HAR slices, log excerpts),
  not descriptions of them.

## Deduplication

Findings dedupe on project + normalised title + state fingerprint.
Update the existing finding rather than filing a twin.
