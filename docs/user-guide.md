# User Guide

T3rnel Power Testing connects specification claims, live multi-surface exploration, deterministic runtime verification, and regression suite compilation into a single operator workflow.

## 1. Setup and Startup

1. Install PostgreSQL 16+ (or provision a Neon database) and export `DATABASE_URL`.
2. Configure a vault master key using one of:
   - `T3PT_VAULT_MASTER_KEY`
   - `~/.t3pt/vault.key` with file mode `0600` (`chmod 600 ~/.t3pt/vault.key`)
   - Your OS keyring (`service=t3pt`, `account=vault-master-key`)
3. Set `T3PT_API_TOKEN` to a strong bearer token, or set `T3PT_LOCAL_ONLY=1` while the server listens only on this computer (`127.0.0.1:8080`, the default).
4. Run the server and console:

```bash
cargo run -p t3pt-server
cd console && npm install && npm run dev
```

## 2. Core Workflow

1. **Create a project and register surfaces**: Define `web.consumer`, `web.admin`, `api.rest`, `mcp.server`, `mobile.android`, or `flutter-web` driver targets.
2. **Verify domain scope**: Prove ownership for non-local targets via `.well-known/t3pt-ownership` or `_t3pt.<host>` DNS TXT records, then issue signed scope attestations.
3. **Ingest specifications**: Upload Markdown specifications to extract traceable document spans and verifiable claims.
4. **Launch a run**: Start autonomous multi-agent exploration or schedule recurring runs (`/api/v1/projects/{id}/schedules`).
5. **Triage and release gate**: Review findings, pin a baseline run for score-cube diffs, export reports (`json`, `md`, `html`, `sarif`, `junit`), and verify gate pass/fail criteria.

### Scenarios: listed first, then tested

A run does not stop at the front pages. Each non-production surface goes through three steps:

1. `inventory.scenarios`: a Cartographer walks the surface and records every scenario it offers (happy paths, validation failures, empty and error states, permissions) as claims. Duplicates are dropped. Documents of type `issues` or `runbook` are ingested but never turned into claims.
2. `verify.claims`: an Actor takes a batch of scenarios, drives the surface with the matching persona, and gives each a `verified` or `violated` verdict with the reason it observed. A verdict without looking at the target is refused. A passing journey also verifies the claims it covers.
3. The run is not saturated while a claim is untested or a surface has no inventory.

Batch size is `T3PT_VERIFY_BATCH` (default 5) and batches per cycle `T3PT_VERIFY_BATCHES` (default 8), so set `max_cycles` to at least the number of scenarios divided by 40.

## 3. MCP Host Integration

Start `t3pt-mcp` over stdio from Claude Code, Gemini CLI, Codex, Cursor, or VS Code using the manifests under `packaging/hosts/`. Export `T3PT_API` and `T3PT_TOKEN` (or store `~/.t3pt/session.token`), and optionally set `T3PT_MCP_READ_ONLY=1` for read-only inspection sessions.

## 4. Verdict doctrine

Platform verdicts follow the same outcome-first doctrine as any serious test
suite: a run is evidence only when its findings carry artefacts a person can
open (screenshots, traces, response bodies, database read-backs). A green gate
with no artefacts is a hypothesis, not a pass; a reported defect is reproduced
by hand before it is trusted. When this platform is driven by an external
recursive-testing harness, the harness's reproductions and automated gates are
the authority — platform findings feed the ledger, they do not close it.
