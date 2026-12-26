# Journey Authoring

## Structure

A journey is an ordered list of steps. Each step is one hop: `ui`
(drive a surface toward a goal), `api` (HTTP call), `assert`, `fork`,
`parallel`, or `wait`. Every journey declares cleanup steps that run on
success, failure and cancel.

## Variants

- `happy` — the documented path.
- `hostile` — malformed input, expired sessions, permission edges.
- `repeat` — idempotency and state accumulation; set `repeat: N`.
- `smoke` — shallow pass for fast feedback.

## Barriers and siblings

Use barriers when two personas must arrive at a shared state before
proceeding (e.g. buyer pays, seller fulfils). Sibling-surface assertions
check that both sides of a transaction agree.
