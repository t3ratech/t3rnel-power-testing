# Testing Principles

## Evidence or silence

A check passes only when a deterministic observation proves it. If the
system cannot determine an outcome, the verdict is `untestable` — never
a guess dressed as a pass.

## Claims are the contract

Every testable statement extracted from documentation becomes a claim.
Work is measured by claim coverage: verified / (total - untestable -
not-yet-tested). New claims reset coverage; keep the corpus small and
precise.

## Findings need reproduction

A candidate finding becomes confirmed only after an independent agent
(Judge) reproduces it on a fresh session. Single-observation anomalies
are marked flaky, not confirmed.

## Journeys over screenshots

Prefer journey steps (navigate → act → assert layers) over one-off
screenshots. Assertions should name the layers they check: ui, api, db,
logs, events, sibling_surface, comms.
