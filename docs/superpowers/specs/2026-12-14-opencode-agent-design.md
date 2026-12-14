# OpenCode as an Agent panel agent

Date: 2026-12-14
Status: proposed

## Intent

Let the Agent panel run OpenCode, including an OpenCode server on another
computer, and let the person pick any model that server offers (for example
`opencode-go/deepseek-v4.1-flash`).

Claude Code, Codex and Antigravity are already run as local command-line
agents connected to the studio's own MCP server. OpenCode is added the same
way, with two differences: it has a server of its own, and its models are
named `provider/model`.

## Goals

- Add OpenCode to the Agent panel, its header switch, `/agent`, setup, and
  Settings › Agent, alongside the existing agents.
- Let the person point ZigZag at an OpenCode server: empty for the one on
  this computer, or a URL (with an optional password) for a self-hosted one.
- List the models that server has, and accept any `provider/model` name.
- Keep the promise the other agents keep: only ZigZag's design tools. No
  shell, no file edits, no browsing, automatic approval only for those tools.
- Continue an OpenCode session across turns, and keep it in the design's
  chat history like the other agents' sessions.
- Send attached images with the prompt.

## Non-goals

- Do not start, stop, install, sign in to, or configure the OpenCode server.
- Do not register ZigZag's MCP server with OpenCode automatically. Option A,
  chosen for the first version, leaves that configuration on the OpenCode
  side and documents it.
- Do not implement OpenCode's client-MCP WebSocket bridge (option B) or a
  native HTTP/SSE integration (option C).
- Do not translate provider or model names.

## Approaches considered

1. **CLI adapter (chosen).** Run `opencode run --format json` as the existing
   panel runs `claude`, `codex` and `agy`, with `--server` when configured.
   Create the session once through `opencode api post /api/session`, with a
   permission ruleset that allows only `zigzag_*`. Least new machinery, uses
   the same transcript and process control as the other agents.
2. **Client-MCP bridge.** The same CLI adapter plus a bridge that attaches
   ZigZag as a WebSocket-hosted MCP server to the remote OpenCode. Removes
   the server-side MCP configuration and inbound reachability requirement,
   but needs a WebSocket client and a new dependency. Deferred.
3. **Native server API.** ZigZag speaks OpenCode's HTTP API and event stream
   directly, with no local `opencode` binary. Avoids the CLI, but reproduces
   session, streaming, permission and image handling. Too large for this
   change.

The local CLI is required in options 1 and 2. Option 1 is the smallest patch
that meets the request and keeps the existing architecture.

## Design

### Agent kind

Add `AgentKind::OpenCode`:

- name `OpenCode`, key `opencode`, program `opencode`, brand OpenCode.
- Last in `AgentKind::ALL`, so the existing menu order is unchanged.
- No sign-in: the server owns provider credentials. `needs_sign_in` treats it
  as ready once the program is installed.
- Installer: the official script
  `curl -fsSL https://opencode.ai/v2/install | bash` on macOS and Linux, with
  Homebrew or npm as alternatives. On Windows, `npm install -g @opencode/cli`
  (OpenCode's official npm package), with the standalone ZIP linked in the
  manual steps.
- `locate` also looks in `~/.opencode/bin`, where the official installer puts
  it.

### Server settings

`AgentState` (saved in `agent.json`) gains:

- `opencode_server: Option<String>`. Empty means the OpenCode background
  service on this computer; otherwise passed as `--server`.
- `opencode_password: Option<String>`, optional. When set it is passed to
  the child as `OPENCODE_PASSWORD`; when empty, an inherited
  `OPENCODE_PASSWORD` is left alone.

Settings › Agent › OpenCode shows the server and password while OpenCode is
the chosen agent, plus a copyable command for adding ZigZag's MCP server.
The password field is masked. `agent.json` is written owner-only where the
platform supports it. A server change starts a new chat, because sessions
belong to one server.

### Session creation and permissions

Before the first turn, and before every later turn, a short-lived
`opencode api` process makes sure the session exists and is restricted:

- `PATCH /api/session/{id}` with the permission ruleset. If it succeeds, the
  session is current.
- If it fails (most often 404), `POST /api/session` creates a new one with the
  same permissions and ZigZag replaces the saved session id.
- The ruleset is:
  `deny *`, `allow zigzag_*`.

That hides every built-in OpenCode tool and leaves only ZigZag's MCP tools,
which is what the other agents get. It makes `--auto` safe: it only approves
the design tools. This was verified against OpenCode 2.2.0, including that a
nonexistent session would otherwise be created with no permissions and full
tool access.

The check runs off the UI thread; the prompt waits for it, shown as working.
A 15-second limit ends a server that does not answer, with an error in the
transcript. Stop also ends the check.

### Command and stream

One turn runs:

```text
opencode run --format json --auto
  [--server URL] [--session ID] [--model provider/model]
  [--file PATH]...
```

with the prompt on stdin. `OPENCODE_PASSWORD` is set when configured.
`--model` is passed every turn, so a model change applies to the existing
session.

OpenCode's stream is one JSON object per line. The parser handles:

- `text`: a delta per message part. Deltas accumulate and are flushed at a
  tool call, step end, idle, error, and when the process ends. They become
  one `Entry::Said`.
- `tool_use`: the completed or failed call. The tool name loses its
  `zigzag_` prefix, the arguments are the short input summary, and the state
  becomes the transcript's tick or warning. A failed call also adds an
  `Entry::Error` with its message.
- `error`: `Entry::Error` with the server's message (bad password, missing
  model, unreachable server).
- `idle`: succeeded becomes `Entry::Done`; failed or interrupted becomes an
  error.
- `step_start`, `step_finish`, `reasoning`: no transcript line.

The session id in every event is saved. The process exit code remains the
fallback for a line-less failure, as with the other agents.

The first prompt of a new session has the agent's brief prepended, as Codex's
does. A resumed chat already has it.

### Models

`models()` runs `opencode models` (with `--server` and the password) off the
UI thread, once per server/password pair, and parses the `provider/model`
lines into `ModelInfo`. The names are the ids, because that is what the
person and OpenCode use. No effort levels are offered; `/effort` shows only
Default. `/model` already accepts a name that is not in the list, so any
model the server can route can still be typed.

If the list cannot be fetched, the panel still works with the server's
default model, and `/model provider/model` remains available.

### MCP on the OpenCode side

The OpenCode server must reach ZigZag's MCP endpoint. This version does not
open the endpoint to the network. Documentation covers the two supported
cases:

- Same computer: `opencode mcp add zigzag --global --url
  http://127.0.0.1:7878/mcp`.
- Another computer: an SSH reverse tunnel from the OpenCode server to this
  computer, for example `ssh -R 7878:127.0.0.1:7878 user@this-computer`,
  then the same `--url http://127.0.0.1:7878/mcp` on the server.

The Settings note says the command runs where the OpenCode server runs and
that the server needs a route to ZigZag.

## What the person sees

- Setup lists OpenCode with its mark, Install or Use, and its install
  commands.
- Settings › Agent › OpenCode: Server (empty means this computer), Password,
  and the MCP command.
- `/agent` lists OpenCode; `/model` lists the server's models, such as
  `opencode-go/deepseek-v4.1-flash`.
- The transcript streams OpenCode's words and ZigZag tool calls like the
  other agents; Stop ends the run; the chat continues next time.

## Testing

- Command construction: server, session, model and image arguments; no
  `--server` when empty; password in the environment.
- Session preflight: patch body, create body, 404 fallback, timeout.
- Stream parser: text deltas across tool calls, completed and failed tools,
  error events, idle outcomes, session id capture.
- Model parser: provider/model lines, junk and error output ignored.
- Installer and locate: the official script, `~/.opencode/bin`, Windows npm.
- Setup: no sign-in page for OpenCode.
- Existing agent tests updated for four agents.
- i18n: new strings added to every `.po`, layout tests pass.
- Manual: local OpenCode server with the real studio MCP server, then a
  remote server reached by SSH tunnel, with a Go model
  (`opencode-go/deepseek-v4.1-flash`), verifying that shell and file tools are
  absent and that the design tools work.

## Documentation

README's Agents section gets an OpenCode block: install, configure the server
in Settings, add the MCP server where OpenCode runs, remote tunnel note, and
`/model provider/model`. Mention OpenCode 2.2 or newer.

## Risks

- `opencode api`, `--format json` and the session permission shape are part of
  OpenCode V2. An older CLI will fail; the error is shown in the transcript,
  and the README states the version.
- The server-side MCP configuration is a manual step in option A. Without it,
  OpenCode runs but has no design tools; the brief tells it to use them, and
  the transcript shows the failure.
- A remote OpenCode server cannot reach a localhost-only MCP server without a
  tunnel. This is documented, not worked around.

## Builder's calls

- Empty server setting means the local OpenCode service, so OpenCode works
  without a self-hosted server too.
- Permissions are checked before every turn, not only at session creation, so
  a deleted session cannot silently become an unrestricted one.
- `opencode api` is used instead of `curl` for server calls, so one program
  owns the URL, password and error handling.
- The server password is stored in `agent.json`, owner-only, because ZigZag
  has no keychain integration.
