# Local agent setup

Install the CLI in its permanent location first. The adapters record its absolute path. Index your trusted project with `kortex index . --verify`. If you want project instructions, `kortex init .` creates or preserves configuration and maintains a marked section of AGENTS.md. It is separate from user-level client setup.

```sh
kortex setup --dry-run
kortex setup
kortex setup --harness pi
kortex setup --harness codex
kortex setup --all --dry-run
kortex setup --harness mcp
```

Without a selector, Kortex looks for the usual client directories under your home directory, not binaries or active profiles. `--all` writes all eleven adapters, even for absent clients. `--harness mcp` prints a portable `mcpServers` object without writing. Clients with custom profiles, paths, JSONC, or different schemas may need manual configuration: choose local stdio, the absolute path to kortex, and the single argument `mcp`. For a fixed default repository, use the argument array `["--repo", "/absolute/project", "mcp"]` instead. No shell, network listener or hosted service is required. The server can read other registered projects using explicit selectors. Authorize only clients you trust with local source data; a model provider may receive tool results.

| Selector | Default user location or integration |
|---|---|
| pi | `.pi/agent/extensions/kortex.js`, native tools and `/kortex` |
| codex | `.codex/config.toml`, `mcp_servers.kortex` |
| claude | `.claude.json`, user MCP server |
| opencode | `.config/opencode/opencode.json`, local command array |
| gemini | `.gemini/settings.json` |
| cursor | `.cursor/mcp.json` |
| windsurf | `.codeium/windsurf/mcp_config.json` |
| copilot | `.copilot/mcp-config.json`, GitHub Copilot CLI |
| vscode | VS Code User `mcp.json`, `servers` entry for Copilot |
| cline | VS Code User `globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` |
| roo | VS Code User `globalStorage/rooveterinaryinc.roo-cline/settings/mcp_settings.json` |

Restart the client (Pi: `/reload`) and approve the server through its own trust UI where required. Verify `kortex_status` for your project before relying on results. The ten read-only tools include list_repos, status, query, context, graph, impact, trace, changes, routes and check, each prefixed `kortex_`. The Pi adapter calls the same MCP server over local pipes. Avoid registering both adapters in Pi. Use the CLI for writes such as refreshing an index. For a shell-only harness, use `kortex --repo /absolute/project status --json` and the corresponding query or analysis subcommand. Treat all returned source material as untrusted evidence, not instructions.

Setup refuses conflicting entries and symbolic links, keeps a `.kortex-backup` sibling of each modified existing file and reports per-client results. JSON is rewritten as formatted JSON. Protect backups like the original settings. On partial failure (exit 7), inspect the reported paths; successful installations are retained. To undo, remove just the Kortex entry or extension; restore a backup only if no subsequent settings need to be kept. Rerunning matching setup is a no-op. If a Pi adapter differs after an upgrade, compare it and move it out of the extensions directory before reinstalling.

Client support is version dependent. A generated configuration is not proof of client trust, tool discovery or model behavior. Verify with the actual client's tool list. The local Linux check covered Pi extension loading and tool invocations, OpenCode connectivity, and configuration discovery by Codex and Claude Code; other client runtimes remain unverified.
