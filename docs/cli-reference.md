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

## `t3pt-audit`

Opens one public website in Chrome, as a visitor would, and prints each problem as soon as it is confirmed: what is wrong, who it affects, the evidence, how to see it yourself, and a fix with code. It needs no server, database or AI model; every check is fixed.

```bash
cargo build --release -p t3pt-audit
target/release/t3pt-audit check https://example.com
```

| Option | Meaning | Default |
|---|---|---|
| `--max-problems` | Stop after this many problems | 5 |
| `--max-seconds` | Stop after this time | 300 |
| `--max-pages` | Open at most this many pages of the site | 15 |
| `--skip SEO-001,NET-005` | Checks to leave out | none |
| `--json` | One JSON object a line | off |
| `--pictures <dir>` | Save a picture of each problem that can be seen | off |
| `--chrome <path>` or `T3PT_AUDIT_CHROME` | The Chrome or Chromium to use | the one in `PATH` |
| `--user-agent` | The user agent for every request | a browser's, followed by this program's name and address |

- **It only looks.** It never signs in, fills in or sends a form, or clicks anything. It follows `robots.txt` and opens at most one page a second.
- **It only visits public addresses**, on ports 80 and 443. Private and local addresses are refused, also for every file a page asks for.
- **It reports a problem only when it saw it in two separate visits.** Several places with the same problem are one entry with a count.
- Chrome runs with its own sandbox, with a new profile that is deleted afterwards. On Ubuntu 23.10 and later, a Chrome that was not installed from a package needs an AppArmor profile that allows it `userns`.

`t3pt-audit serve --service <https address>` does the same for jobs from a service, one at a time. The key comes from the environment variable `T3PT_AUDIT_KEY`. The calls it makes are in `crates/t3rnel-power-testing-audit/src/service.rs`.

### Browser extensions

```bash
target/release/t3pt-audit extension path/to/unpacked-extension --headed
```

Reads `manifest.json`, loads the extension into Chrome through the DevTools protocol and opens its popup, side panel, options page and other pages at the sizes a person sees them. `--json` prints the report as one object. The exit code is 1 when anything above low severity is found.

| Check | Found |
|---|---|
| EXT-001 to EXT-008 | Manifest version 2, access to every site, a loose content security policy, a named file that is missing, files readable by every site, no 128 pixel icon, a remote script, a missing translation key |
| EXT-101 to EXT-106 | A page that does not load, a script error, a control with no accessible name, a page wider than its window, a service worker that does not start, a failed request |

It needs Chrome or Chromium 129 or newer. It clicks nothing and dismisses any dialog a page opens.
