# Native backend — no upstream CLI dependency

The original v1 design wrapped the upstream `codexbar` CLI (spawning it per-provider). The redesign implements all provider probes natively in Rust, reading on-disk credentials directly. This was driven by three factors: (1) the user switched from Codex/Claude to OpenCode + Antigravity, and there is no equivalent upstream CLI for the OpenCode ecosystem that works on Linux — opencode-bar is macOS-only Swift; (2) spawning a subprocess per probe is inherently fragile (RPC errors, binary version drift, distro packaging issues); (3) the credential files (`~/.gemini/oauth_creds.json`, OpenCode `auth.json`, and the optional Zen dashboard cookie) are already on disk, making native probing simpler than wrapping a provider CLI.

Interactive setup commands are a narrow exception.
`kodebar login fish-audio` opens the OAuth authorization page and receives a loopback callback.
The backend calls the MCP server directly over HTTP, without an MCP client subprocess.
`kodebar login opencode` opens `https://opencode.ai/auth` through the desktop URL handler.
It accepts an API key through a hidden terminal prompt.
X Premium reads the Grok CLI OIDC Credential File and calls its billing API directly.
`kodebar login x-premium` verifies that session without starting an interactive Grok login.

CLI-backed Providers (`antigravity` via `agy`, `x_premium` via `grok`, `chatgpt` via `codex`, and `opencode_go` via `opencode`) also have a narrow token-refresh exception:
- Normal Probes remain direct HTTP calls against each CLI's existing Credential File (strictly read-only in Kodebar) whenever the access token is valid.
- If a Provider's CLI binary is not installed, Kodebar skips probing that Provider (`NoCredentials`) rather than requiring separate Kodebar credentials.
- When an access token is expired or rejected with HTTP 401, Kodebar invokes the installed CLI non-interactively with a bounded timeout (`agy models`, `grok models`, `codex debug models`) so that CLI refreshes its own credentials using its native OAuth client and lock protocol (`auth.json.lock` / `auth.json.commit.lock`, Secret Service, etc.), then re-reads the refreshed token and retries the HTTP Probe once.
- Fish Audio remains self-contained (dedicated OAuth session in `~/.config/kodebar/fish-audio.json`) because it has no upstream CLI.

The Plasma 6 frontend has a second, read-only compatibility exception. A pure-QML
Plasmoid has no general local-file content API, while QML XHR blocks `file:` reads
unless the host opts into them globally. `SnapshotReader.qml` therefore uses
Plasma's executable data engine to run the fixed command `/usr/bin/cat -- <quoted
Snapshot path>`. The path is generated from Qt's cache location (or supplied by
the test harness), is shell-quoted, and no Snapshot or Provider value becomes an
executable. This adapter only transports the cached JSON into QML; it performs no
Provider discovery, authentication, probing, or network access.
