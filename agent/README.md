# VellTeX for AI agents

VellTeX can be driven completely by an AI agent: open or create projects, read and edit files, compile, read
errors with their explanations, look at the typeset PDF, jump between source and PDF, check spelling and grammar,
manage references, history, Git, packages and exports. It works with any agent that speaks the
[Model Context Protocol](https://modelcontextprotocol.io) (Claude Code, OpenAI Codex, Cursor, Gemini CLI,
VS Code Copilot, Claude Desktop, Windsurf, Cline, Zed, Goose…), with agents that only have a shell, and with
plain HTTP clients.

The agent works **in the window the user sees**, through the same code paths as the user:

* edits to an open file become editor changes the user can undo with Ctrl+Z, are autosaved and kept in the
  local version history (the first change to a file also keeps its original version);
* compiles run through the normal pipeline, so the PDF and log views update;
* `get_state` tells the agent what the user is looking at (active file, cursor, selected text), so "fix this
  paragraph" works;
* an indicator in the window shows what the agent is doing, and **Settings → AI agents** turns the whole
  interface off.

## Connect an agent

Open **Settings → AI agents** in VellTeX: it shows the exact command for your installation and a ready-to-copy
configuration for each agent. All of them run the VellTeX executable as an MCP server over stdio:

```
<path to VellTeX executable> mcp
```

| System | What to run (Settings → AI agents shows the exact path) |
|---|---|
| Windows | `%USERPROFILE%\.velltex\agent\bin\velltex-mcp.exe` — a copy of the installed release that VellTeX refreshes after every update (the installer replaces `velltex.exe` itself and would stop MCP servers running from it); the `.exe` of a portable zip |
| macOS | inside the app bundle: `/Applications/VellTeX.app/Contents/MacOS/<name>` |
| Linux | `/usr/bin/<name>` for `.deb`/`.rpm`, or the path of the AppImage |

The MCP server **always follows the newest installed release**: each release records where it is installed
(`~/.velltex/agent/app.json`) when it starts unless a newer one already did, the server takes its tool list from the running VellTeX (and tells
the agent when that list changes), connects to a release in preference to a development build, and starts the
installed release when none is running. So a configured agent keeps working across updates without changes.

Examples (replace `VELLTEX` with that path):

```sh
# Claude Code
claude mcp add --scope user velltex -- VELLTEX mcp
# OpenAI Codex CLI
codex mcp add velltex -- VELLTEX mcp
# Gemini CLI
gemini mcp add velltex VELLTEX mcp
```

```jsonc
// Cursor (~/.cursor/mcp.json), Claude Desktop, Windsurf, Cline, … ("mcpServers" format)
{ "mcpServers": { "velltex": { "command": "VELLTEX", "args": ["mcp"] } } }

// VS Code (.vscode/mcp.json)
{ "servers": { "velltex": { "type": "stdio", "command": "VELLTEX", "args": ["mcp"] } } }
```

```toml
# Codex (~/.codex/config.toml) — compiles can take longer than Codex's default 60 s tool timeout
[mcp_servers.velltex]
command = "VELLTEX"
args = ["mcp"]
tool_timeout_sec = 900
```

`velltex agent config` prints all of these with the right path filled in. More in [examples/](examples/).

If VellTeX is not running, the **first tool call starts it** (listing tools never does, so agents that start
their MCP servers at launch do not open a window). Options:

* `--toolsets core,editor,pdf` — offer only some tool groups (for hosts with a tool limit); default: all.
  Groups: `core`, `editor`, `pdf`, `check`, `history`, `git`, `refs`, `io`, `packages`, `settings`.
* `--no-launch` — never start VellTeX; fail with a clear message instead.

The same can be set with the environment variables `VELLTEX_MCP_TOOLSETS` and `VELLTEX_MCP_NO_LAUNCH=1`.

## Tools

The catalogue is [protocol/tools.json](protocol/tools.json) (names, descriptions, JSON Schemas, MCP
annotations), shared by every layer. `velltex agent tools` lists it.

| Group | Tools |
|---|---|
| core | `get_state`, `list_projects`, `open_project`, `create_project`, `list_templates`, `save_as_template`, `close_project`, `manage_project` (duplicate, trash, forget), `project_settings` (also renames the project), `list_files`, `read_file`, `write_file`, `edit_file`, `rename_file`, `delete_file`, `search`, `compile`, `stop_compile`, `get_diagnostics`, `get_log` |
| editor | `open_file`, `insert_text`, `select_text`, `undo` (undo / redo) |
| pdf | `pdf_info`, `pdf_page_image` (PNG), `pdf_text`, `sync_to_pdf`, `sync_to_source` |
| check | `check_file` (spelling, grammar, LaTeX structure), `word_count`, `overleaf_check` |
| history | `history_list`, `history_read`, `history_checkpoint` |
| git | `git_status`, `git` (commit, pull, push, fetch, init) |
| collab | `collab_status` (members, roles, who has which file open, activity), `collab_share`, `collab_invite`, `collab_join`, `collab_member` (roles, co-host permissions, remove), `collab_settings` (sync mode, what read-only members see), `collab_deletions`, `collab_stop` |
| refs | `search_papers`, `add_citation` |
| io | `export` (pdf, docx, zip, to any folder; replaces a file only with `overwrite`), `import` (files, docx, zip, folder), `show_folder` (opens it in the file manager) |
| packages | `find_package`, `install_packages`, `setup_tex` (TeX Live / Pandoc status and one-click install, Docker sandbox status) |
| settings | `get_settings`, `update_settings`, `show` (notification, panels, layout) |

Tools that change files or run outward actions carry `destructiveHint` / `openWorldHint`, so MCP hosts ask the
user before running them unless the user allowed them. A typical loop:

```
get_state → read_file → edit_file → compile → (errors? get_diagnostics → edit_file → compile)
          → pdf_page_image to check the layout → history_checkpoint before big restructurings
```

### Shared projects (live collaboration, 0.2.0)

In a project shared with live collaboration, agents work like a collaborator at this computer:

* `edit_file`, `write_file`, `insert_text` change the shared document, so collaborators see the edit within a
  second, also for files open in a background tab or not open at all; `undo` takes back this computer's edits
  (the user's and the agent's), never a collaborator's.
* `get_state` → `collab` says your role, whether you may edit (`readOnly`) and which file each collaborator has
  open; `collab_status` adds the member list and the activity record. Read-only members get a clear refusal
  from every tool that would change the project.
* Invite links give access to the project: `collab_invite` returns the link for the user to send privately.

## Agents without MCP: the CLI

```sh
velltex agent status
velltex agent tools
velltex agent call get_state
velltex agent call compile '{"maxEntries": 10}'
velltex agent call edit_file @edit.json              # arguments from a file, or "-" for stdin
velltex agent call pdf_page_image '{"page": 1}' --save-image page1.png
```

It prints the tool's JSON result and exits with 1 when the tool fails. On Windows, pass arguments through a
file or stdin when shell quoting gets in the way.

## Any language: the HTTP API

While VellTeX runs (and agent access is on), it serves a small JSON API on `127.0.0.1`. Its port and a
random token are in `~/.velltex/agent/instances/<pid>.json` (newest file = newest instance; override the
folder with `VELLTEX_AGENT_DIR`):

```json
{ "pid": 4242, "port": 51234, "token": "…64 hex…", "version": "0.1.1", "exe": "…", "started": 1764720000000, "protocol": 1 }
```

| Request | Answer |
|---|---|
| `GET /v1/hello` | `{ ok, app, version, pid, protocol, ready }` |
| `GET /v1/tools` | the catalogue (`protocol/tools.json`) |
| `POST /v1/tools/<name>` with the arguments as a JSON object | `200 { ok: true, result }`, or `422 { ok: false, error }` when the tool fails |
| `POST /v1/call` with `{ "tool": "...", "arguments": {...} }` | same |

Every request needs `Authorization: Bearer <token>`. Requests with an `Origin` header (web pages) or a `Host`
other than `127.0.0.1:<port>` / `localhost:<port>` are refused. Results are JSON; two keys are special:
`_text` holds raw text (file content, logs) and `_image` holds `{ data: <base64>, mimeType }`. The MCP server
turns them into text and image content blocks.

```python
import json, pathlib, urllib.request
inst = max((json.loads(p.read_text()) for p in pathlib.Path.home().glob(".velltex/agent/instances/*.json")),
           key=lambda i: i["started"])
def call(tool, **args):
    req = urllib.request.Request(f"http://127.0.0.1:{inst['port']}/v1/tools/{tool}", json.dumps(args).encode(),
                                 {"Authorization": f"Bearer {inst['token']}", "Content-Type": "application/json"})
    return json.load(urllib.request.urlopen(req, timeout=900))["result"]
print(call("compile")["status"])
```

Because the catalogue uses plain JSON Schema (no `$ref`/`oneOf`), it can be handed directly to function-calling
APIs (OpenAI, Gemini, Anthropic `tools`): use `name`, `description` and `inputSchema` as the parameters schema.

## Skill / instructions file

[skills/velltex/SKILL.md](skills/velltex/SKILL.md) is an [Agent Skill](https://agentskills.io) with the workflow
and pitfalls of writing LaTeX through VellTeX. Agents that support skills (Claude Code, Codex, Gemini CLI,
Copilot, Cursor…) can install it by copying the `velltex` folder into their skills folder (e.g.
`~/.claude/skills/`, `~/.codex/skills/`); for others, paste it into `AGENTS.md` or the system prompt.

## Security

* Off switch: **Settings → AI agents**, or start VellTeX with `VELLTEX_AGENT=0`.
* Loopback only, random 256-bit token per run in a file only your user can read, no browser access (Origin and
  Host checks), no API keys or agent-access settings changeable through the API.
* An agent connected to VellTeX can do what you can do in VellTeX — including compiling with shell escape if a
  project enables it. Connect only agents you trust, and keep your MCP host's tool approval on for the
  destructive tools.

## How it is built

```
agent/
  protocol/tools.json   tool catalogue (single source of truth)
  bridge/               Rust crate vt-agent (in the app's Cargo workspace)
    src/relay.rs        HTTP server inside the app → event to the webview → reply (no Tauri dependency;
                        main.rs passes the emitter and wraps 4 functions as Tauri commands)
    src/mcp.rs          MCP server on stdio (`velltex mcp`)
    src/cli.rs          `velltex mcp` / `velltex agent …` entry points
    src/client.rs       discovery, auto-start, HTTP client
    src/http.rs         minimal loopback HTTP/1.1 server and client, access checks
    src/discovery.rs    ~/.velltex/agent/instances/<pid>.json
    src/configs.rs      ready-made MCP configs per agent
  webview/              runs inside the VellTeX window
    bridge.ts           receives calls, validates arguments against the schema, replies
    handlers.ts         one function per tool, using the app's store, editor and PDF code
    AgentUi.tsx         activity indicator and Settings → AI agents
  skills/velltex/       Agent Skill
  examples/             configs per agent
  test/                 end-to-end test (MCP over stdio against the running app)
```

The discovery folder is in the home folder rather than AppData on purpose: on Windows, programs started from a
packaged (MSIX) app — such as some agents' desktop apps — see a private copy of AppData and would not find it.
For the same reason, and so that VellTeX outlives the agent, the auto-start on Windows goes through Explorer.

**Adding a tool:** add it to `protocol/tools.json`, implement it in `webview/handlers.ts` (a dev build warns
about tools without a handler), and run `cargo test -p vt-agent` (checks names and schema portability).

**Tests:** `cargo test -p vt-agent` (from `src-tauri/`), and with VellTeX running,
`node agent/test/e2e.mjs <path-to-velltex-executable>` runs a full session over MCP on a temporary project.
