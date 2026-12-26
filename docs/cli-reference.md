# CLI and Configuration Reference

## Configuration Sources

Configuration loads once at startup in order of increasing precedence:

1. Built-in defaults
2. `~/.t3pt/config.toml` (`$T3PT_HOME/config.toml`)
3. Environment variables (`.env` / shell)

### Core Environment Variables

- `DATABASE_URL`: PostgreSQL or Neon pooled connection URI.
- `DATABASE_URL_UNPOOLED`: Optional direct PostgreSQL URI for migrations.
- `T3PT_BIND`: Bind host and port (default `127.0.0.1:8080`). Non-loopback binds require `T3PT_API_TOKEN`.
- `T3PT_LOCAL_ONLY`: Allow loopback unauthenticated access for local development (`true`/`1`).
- `T3PT_API_TOKEN`: Operator bearer token.
- `T3PT_VAULT_MASTER_KEY` / `T3PT_VAULT_KEY_FILE`: Master key material for the Argon2id + XChaCha20-Poly1305 encrypted secrets vault.
- `T3PT_BROWSER_DRIVER`: `t3rnel`, `playwright-mcp`, `cdp`, or `flutter-web`.
- `T3PT_DEVICE_DRIVER`: `adb` or `artemis`.
- `T3PT_LLM_API_KEY`, `T3PT_LLM_BASE_URL`, `T3PT_LLM_PROVIDER`: Direct OpenAI-compatible inference, Tier-1 gateway, or `mcp_sampling`.

## `t3pt` CLI Commands

- `t3pt health` / `t3pt probes` / `t3pt doctor`
- `t3pt vault list|set|delete`
- `t3pt project list|create|get|pin-baseline|scope-verify|ratings`
- `t3pt surface list|create`
- `t3pt run list|create|get|start|pause|resume|stop|kill-all|gate|events|tasks|findings`
- `t3pt schedule list|create|pause|resume|delete`
- `t3pt findings list|get|set|waive`
- `t3pt claims list|get|verdict`
- `t3pt pack install <file.json>|list|remove <name>`: knowledge packs from the marketplace. An installed pack is in
  `~/.t3pt/knowledge/<name>` and every run uses it.
- `t3pt prompt list|active|propose|approve|reject`
- `t3pt eval bugzoo --mode clean|defective`
- `t3pt report <run_id> --format json|md|html|sarif|junit`
