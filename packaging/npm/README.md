# T3rnel Power Testing: MCP server

`t3pt-mcp` lets Claude Code, Codex, Cursor, Gemini CLI, VS Code and other MCP clients start test runs in your own [T3rnel Power Testing](https://power-testing.t3ratech.co.zw) engine and read the findings, the release decision and the report. It has 21 tools, each with a described input and output.

[Install the engine](https://github.com/t3ratech/t3rnel-power-testing#install) and start it first. Then add:

```json
{
  "mcpServers": {
    "t3pt": {
      "command": "npx",
      "args": ["-y", "@t3ratech/t3pt-mcp"],
      "env": { "T3PT_API": "http://127.0.0.1:8080" }
    }
  }
}
```

If your engine needs a token, add `T3PT_TOKEN` to `env`. Set `T3PT_MCP_READ_ONLY` to `1` to hide every tool that changes something.

Linux on x64 and arm64. The programs are the ones from the [GitHub release](https://github.com/t3ratech/t3rnel-power-testing/releases).
