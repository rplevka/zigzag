# OpenCode Agent Support Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run OpenCode from the Agent panel, including a self-hosted OpenCode server, with any model that server offers and only ZigZag's design tools.

**Architecture:** A fourth `AgentKind::OpenCode` spawns `opencode run --format json` like the existing local agents. A short `opencode api` preflight creates or repairs a session restricted to `zigzag_*` tools; a pure parser in a new `agent_opencode` module turns its JSON stream into transcript entries. Settings store an optional server URL and password; models are listed with `opencode models`.

**Tech Stack:** Rust 2024, serde_json, eframe/egui, std::process, existing tiny_http MCP server.

**Spec:** `docs/superpowers/specs/2026-12-14-opencode-agent-design.md`

## Global Constraints

- OpenCode V2.2 or newer (`opencode api`, `run --format json`, `--auto`).
- Session permission ruleset is always `[{"action":"*","resource":"*","effect":"deny"},{"action":"zigzag_*","resource":"*","effect":"allow"}]`.
- MCP server name on the OpenCode side is `zigzag`; screen tool names lose the `zigzag_` prefix.
- No new Cargo dependencies.
- No new network listener, no change to ZigZag's localhost-only MCP binding.
- No automatic MCP registration.
- User-facing strings use `tr!`/`tr`; product names `OpenCode` are not translated.
- `agent.json` is written owner-only on Unix.
- All tests run offline; OpenCode stand-ins are shell scripts via `ZIGZAG_OPENCODE` and `AGENT_ENV`.

## Review Focus

1. Wrong server password, unreachable server, or an `opencode api` hang: prompt must end with a visible error, never freeze or start an unrestricted run.
2. A session deleted on the server: preflight must recreate it with the restricted ruleset, never let `opencode run --session` create an unrestricted one.
3. Text split into deltas around tool calls: transcript must show each assistant text once, in order, without duplication or truncation.
4. Stop pressed while preflight runs: child process must end and no run may start afterward.
5. Model list fails or is stale: panel still runs on the default model, and `/model provider/model` still works.

---

### Task 1: OpenCode protocol module

**Files:**
- Create: `src/studio/agent_opencode.rs`
- Modify: `src/studio/main.rs` (declare `mod agent_opencode;` next to `mod agent;`)
- Modify: `src/studio/agent.rs` (make `end_run` `pub(crate)`)
- Test: unit tests inside `src/studio/agent_opencode.rs`

**Interfaces:**
- Consumes: `crate::agent::{Entry, ModelInfo, short, tool_name, end_run}`.
- Produces:
```rust
pub(crate) fn permissions() -> serde_json::Value;
pub(crate) fn session_create_body() -> serde_json::Value;
pub(crate) fn session_patch_body() -> serde_json::Value;
pub(crate) fn parse_session_id(stdout: &str) -> Option<String>;
pub(crate) fn parse_models(stdout: &str) -> Vec<ModelInfo>;
pub(crate) fn server_url(raw: &str) -> Option<String>;
pub(crate) fn run_args(
    server: Option<&str>,
    session: Option<&str>,
    model: Option<&str>,
    images: &[PathBuf],
) -> Vec<String>;
pub(crate) struct Stream { /* private parts + said flag */ }
impl Stream {
    pub(crate) fn new() -> Stream;
    pub(crate) fn event(
        &mut self,
        v: &serde_json::Value,
        session: &mut Option<String>,
    ) -> Vec<(Option<String>, Entry)>;
    pub(crate) fn finish(&mut self) -> Vec<(Option<String>, Entry)>;
}
pub(crate) struct Preflight {
    pub(crate) rx: Receiver<Result<(String, bool), String>>,
    child: Arc<Mutex<Child>>,
    cancel: Arc<AtomicBool>,
    pub(crate) at: Instant,
}
impl Preflight {
    pub(crate) fn stop(&self);
    pub(crate) fn expired(&self) -> bool;
}
pub(crate) const PREFLIGHT_TIMEOUT: Duration;
pub(crate) fn start_preflight(
    program: &Path,
    server: Option<&str>,
    password: Option<&str>,
    path: Option<&str>,
    session: Option<&str>,
    wake: impl Fn() + Send + 'static,
) -> std::io::Result<Preflight>;
pub(crate) fn list_models(
    program: &Path,
    server: Option<&str>,
    password: Option<&str>,
    path: Option<&str>,
) -> Vec<ModelInfo>;
```

- [ ] **Step 1: Write failing tests in `agent_opencode.rs`**

Test names and key assertions:
```rust
#[test] fn session_permissions_allow_only_zigzag_tools()
// assert_eq!(permissions(), json!([...deny *, allow zigzag_*...]))

#[test] fn reads_a_created_session_id()
// parse {"data":{"id":"ses_1"}} => Some("ses_1"); "not json", "{}" => None

#[test] fn parses_provider_models_and_ignores_noise()
// "opencode-go/deepseek-v4.1-flash\nError: ...\n\nopencode-go/deepseek-v4.1-flash\n" => 1 ModelInfo, id/name equal, efforts empty

#[test] fn server_url_keeps_http_and_adds_it_when_missing()
// "nas:4096" => Some("http://nas:4096"); "https://x/" stays; "  " => None

#[test] fn run_arguments_cover_options_and_images()
// ["run","--format","json","--session","ses_1","--server","http://nas:4096",
//  "--model","opencode-go/deepseek-v4.1-flash","--file","/tmp/a.png","--auto"]
// with no server/session/model/images: exactly ["run","--format","json","--auto"]

#[test] fn stream_accumulates_text_deltas_and_flushes_before_tools()
// text part id a "Hel", text a "lo", tool_use zigzag_get_design completed,
// step_finish => [Said("Hello"), Tool("get_design", "width_mm: 40", Some(true))]

#[test] fn stream_reports_failed_tools_and_server_errors()
// tool_use state status error error.message "denied" => Tool(...Some(false)) + Error("get_design: denied")
// {"type":"error","error":{"message":"Server ... rejected the password"}} => Error(same)

#[test] fn stream_idle_success_and_failure_and_session_capture()
// event sessionID "ses_9"; idle succeeded => Done(""); idle failed error.message "boom" => Error("boom");
// interrupted => Error(tr("Stopped."))

#[test] fn preflight_recreates_a_missing_session_with_permissions()
// temp shell script: "api patch ..." exits 1; "api post /api/session ..." writes its -d arg
// to a file and prints {"data":{"id":"ses_new"}}.
// start_preflight(..., Some("ses_old")) => Ok(("ses_new", true));
// captured create JSON contains deny * and allow zigzag_*.

#[test] fn preflight_keeps_an_existing_restricted_session()
// script: "api patch ..." exits 0 => Ok(("ses_old", false)); no post call.

#[test] fn preflight_surfaces_server_errors_and_stops()
// script exiting 1 with stderr "Server at ... rejected the password" => Err contains that line.
// script running `sleep 30`; preflight.stop(); rx.recv_timeout(2s) ends (Err or error).
// preflight.expired() is false, then set at = Instant::now() - PREFLIGHT_TIMEOUT - 1s; true.
```

- [ ] **Step 2: Run tests, verify failure**

Run: `cargo test --features gui --bin zigzag-studio agent_opencode::tests:: -- --nocapture`
Expected: module/function not found.

- [ ] **Step 3: Implement `agent_opencode.rs`**

Rules fixed by the spec:
- `permissions()` returns the exact ruleset in Global Constraints.
- `run_args` order as asserted; server passed through `server_url`.
- `Stream` stores text parts in arrival order; a repeated part id appends. Flush (`finish` and before `tool_use`/`error`/`idle`/`step_finish`) trims each accumulated text, drops empty, emits `Entry::Said` in part order. Ignore `step_start`, `reasoning`, and unknown event types.
- `tool_use`: name is `part.tool` with leading `zigzag_` removed, then `tool_name`; args `short(&part.state.input)` or empty; status `completed` => `Some(true)`, otherwise `Some(false)` plus `Entry::Error` from `state.error.message` (`"{name}: {msg}"`, or existing `tr!("{tool} failed.", tool = name)` when empty).
- `error`: `Error` from `error.message` (string or object message); fallback existing `tr!("Stopped: {why}", why = "error")`.
- `idle`: `succeeded` => `Done(String::new())`; `failed` => error message or existing `tr!("Stopped: {why}", why = "failed")`; `interrupted` => existing `tr("Stopped.")`.
- `start_preflight`: run `opencode api patch /api/session/{id} --server? -d PATCH` if `session` is valid (`[A-Za-z0-9_-]+`), else create. PATCH non-zero falls through to `POST /api/session --server? -d CREATE`. Spawn with `stdin(null)`, piped stdout/stderr, process group on Unix, `crate::no_console`, `PATH` and `OPENCODE_PASSWORD` when given. Poll `try_wait` every 20 ms; share the current `Child` in the returned `Preflight` so `stop()` sets the cancel flag and calls `crate::agent::end_run` (change `fn end_run` to `pub(crate) fn end_run` in `agent.rs`). `expired()` compares `at.elapsed() > PREFLIGHT_TIMEOUT` (15 s). Error is first non-empty stderr line, else stdout line, else `format!("opencode exited with {status}")`.
- `list_models`: spawn `opencode models [--server]` with the same env/no-console settings, return `parse_models(stdout)`. Errors yield empty.

- [ ] **Step 4: Run tests and verify pass**

Run: `cargo test --features gui --bin zigzag-studio agent_opencode::tests::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/studio/agent_opencode.rs src/studio/main.rs src/studio/agent.rs
git commit -m "feat: add OpenCode protocol helpers"
```

---

### Task 2: OpenCode agent kind, brand, setup and locate

**Files:**
- Modify: `src/studio/agent.rs:49-253` (`AgentKind`), `install_dirs`, `brief`/`role` matches; tests `found_only` at `~7982` and install tests
- Modify: `src/studio/agent_setup.rs` (`installer`, `sign_in`, `needs_sign_in`, `signed_in`, `status_says`)
- Modify: `src/studio/brands.rs`; Create: `src/studio/brands/opencode.svg`
- Modify: `src/studio/slash.rs` (`COMMANDS` "agent" description and the "Type /agent ..." reply)
- Test: existing tests in these files

**Interfaces:**
- Produces: `AgentKind::OpenCode` (`COUNT = 4`, last in `ALL`), `Brand::OpenCode`; all exhaustive matches updated.
- Consumes: nothing from Task 1.

- [ ] **Step 1: Add tests/assertions first**

- `brands.rs` test loop includes `Brand::OpenCode`.
- `agent.rs` `found_only` uses `std::array::from_fn(|_| Some(None))` instead of three literals; any other `[Option<_>; 3]` test literals use `std::array::from_fn` or `Default::default()` with the intended value.
- `install_steps_fit_the_platform` asserts:
  - Mac: `["curl -fsSL https://opencode.ai/v2/install | bash", "brew install anomalyco/tap/opencode-v2"]`
  - Linux: `["curl -fsSL https://opencode.ai/v2/install | bash", "npm install -g @opencode/cli"]`
  - Windows: `["npm install -g @opencode/cli"]`
- Add test `opencode_has_no_sign_in_page`: `status_says(AgentKind::OpenCode, false, "") == Some(true)`; `Setup::needs_sign_in` returns false for OpenCode (set test program; existing test helper style).
- `slash.rs` test after `/agent codex` adds `/agent opencode` => `s.agent.kind == AgentKind::OpenCode`.
- Add `opencode` to the locate directory test if present (or a small test asserting `~/.opencode/bin/opencode` is found for a temp home; follow `install_dirs` existing tests).

- [ ] **Step 2: Run targeted tests to see failures**

Run: `cargo test --features gui --bin zigzag-studio brands::tests:: slash::tests:: agent::tests::install_steps_fit_the_platform`
Expected: compile errors for missing variants/arms.

- [ ] **Step 3: Implement**

- `AgentKind`:
  - `ALL = [Codex, Claude, Antigravity, OpenCode]`, `COUNT = 4`.
  - name `"OpenCode"`, key `"opencode"`, program `"opencode"`, brand `Brand::OpenCode`, maker `"Anomaly"`, account `"OpenCode"`, `pastes_code` false.
  - Install steps as above; sign-in sentence: `"Then run \`opencode auth login\` where its server runs, or choose a model in its own app."` (one new translatable string; same on all OSes).
  - `brief`: add `OpenCode` to the `(Role::Work, AgentKind::Claude | AgentKind::Antigravity | AgentKind::OpenCode) => BRIEF.to_string()` arm; its teacher falls through to the existing `(Role::Teacher, _)` arm with `crate::teach::TEACHER_BRIEF` and `TEACHER_PICTURES`.
  - `install_dirs`: add `".opencode/bin"`.
- `agent_setup.rs`:
  - `needs_sign_in`: return `false` immediately for `AgentKind::OpenCode`.
  - `sign_in`: return early for OpenCode.
  - `installer`: Unix `("https://opencode.ai/v2/install", "bash")`; Windows PowerShell `-Command "npm install -g @opencode/cli"`.
  - `signed_in`/`status_says`: OpenCode returns `Some(true)`.
- `brands.rs`: add variant + `opencode.svg` with white fill path `M22 24H2V0h20zM17 4.8H7v14.4h10z` (Simple Icons CC0).
- `slash.rs`: "agent" command `takes: Some("name")`, `about: "Switch the agent (a new chat)"`; missing-arg reply `"Type /agent and an agent's name."`.
- Update any exhaustive match compile errors.

- [ ] **Step 4: Run tests**

Run: `cargo test --features gui --bin zigzag-studio brands::tests:: slash::tests:: agent::tests::`
Expected: PASS (i18n tests excluded until Task 6).

- [ ] **Step 5: Commit**

```bash
git add src/studio/agent.rs src/studio/agent_setup.rs src/studio/brands.rs src/studio/brands/opencode.svg src/studio/slash.rs
git commit -m "feat: add OpenCode agent kind and setup"
```

---

### Task 3: Server settings, models and command construction

**Files:**
- Modify: `src/studio/agent.rs` (`AgentState` fields, `load_from`, `save`, `models`, `efforts`, `run_settings`, `command`, `warm_up`)
- Modify: `src/studio/agent.rs` tests; `src/studio/agent_opencode.rs` if a helper is needed
- Test: inline tests

**Interfaces:**
- Consumes: Task 1 `run_args`, `list_models`, `parse_models`, `server_url`; Task 2 `AgentKind::OpenCode`.
- Produces:
```rust
impl AgentState {
    pub fn opencode_server(&self) -> Option<&str>;
    pub fn set_opencode_server(&mut self, raw: Option<String>);
    pub fn opencode_password(&self) -> Option<&str>;
    pub fn set_opencode_password(&mut self, raw: Option<String>);
    pub(crate) fn opencode_key(&self) -> String;
}
```

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn opencode_server_and_password_are_remembered()
// temp agent.json: set server "nas:4096" then password "pw"
// reload => server Some("http://nas:4096"), password Some("pw");
// set server Some("  ") => None; password Some("") => None.
// On unix: mode & 0o077 == 0.

#[test] fn changing_the_opencode_server_starts_a_new_session()
// session Some("ses_1"), session_kind Some(OpenCode), set server different => session None, session_kind None.

#[test] fn opencode_command_carries_server_session_model_and_images()
// kind OpenCode, model "opencode-go/deepseek-v4.1-flash", server "http://nas:4096",
// session "ses_1", sending_images [/tmp/a.png], password "pw"
// command args contain:
//   "run --format json --session ses_1 --server http://nas:4096 --model opencode-go/deepseek-v4.1-flash --file /tmp/a.png --auto"
// env OPENCODE_PASSWORD == "pw"; no "--model"/"--server" when unset.
// Current dir is work_dir() (existing behavior).

#[test] fn opencode_models_come_from_the_server_lookup()
// cache key mismatch/empty: models() returns empty; cache set for current key: returns ids;
// efforts() returns empty; run_settings() gives (None, None) for teacher (no quick override).
```

- [ ] **Step 2: Run tests, verify failure**

Run: `cargo test --features gui --bin zigzag-studio agent::tests::opencode_`
Expected: compile errors / missing methods.

- [ ] **Step 3: Implement**

- `AgentState` fields (and `Chat` swap/add where chat-scoped: `new_session`, `session_start` belong to Task 4, but add `opencode` fields now):
  - `opencode_server: Option<String>`, `opencode_password: Option<String>`, `pub(crate) opencode_editing: bool`, `opencode_info: Option<(String, Vec<ModelInfo>)>`, `opencode_rx: Option<Receiver<(String, Vec<ModelInfo>)>>`.
- `load_from`: read `"opencode_server"` / `"opencode_password"` strings (empty => None).
- `save`: write `opencode_server`/`opencode_password` when present; after writing, on Unix set mode `0o600` via `std::os::unix::fs::PermissionsExt` (ignore error).
- `set_opencode_server`: normalize with `agent_opencode::server_url`; if changed, set, clear `session`, `aside_session`, `session_kind`, `opencode_info`, `opencode_rx`, then `save`.
- `set_opencode_password`: empty/whitespace-only => None; set, clear `opencode_info`/`opencode_rx`, `save`.
- `opencode_lookup(ctx)`: if `self.opencode_editing`, only drain the receiver; otherwise drain and start a thread running `agent_opencode::list_models` with `find(OpenCode)` and `shell_path()`, keyed by `opencode_key()`. If cache key matches current key, return; drop stale cache. Repaint via ctx.
- `models()` OpenCode arm: call lookup, return cached models when key matches, else empty.
- `warm_up`: when kind OpenCode and found installed, call lookup.
- `efforts()` OpenCode arm: empty vec. `run_settings()` OpenCode arm: `(None, None)` (teacher uses server default).
- `command()` OpenCode arm: `cmd.args(agent_opencode::run_args(server, session, model, &sending_images))`; set `OPENCODE_PASSWORD` if password present. Keep existing `PATH`, `work_dir` and process setup.
- `models()` for OpenCode cache fields and `AgentKind::OpenCode` in `models()` match exhaustive.
- Ensure `ModelInfo` names are ids, efforts empty.

- [ ] **Step 4: Run tests**

Run: `cargo test --features gui --bin zigzag-studio agent::tests::opencode_ agent_opencode::tests::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/studio/agent.rs src/studio/agent_opencode.rs
git commit -m "feat: store OpenCode server and build model commands"
```

---

### Task 4: Session preflight and stream runtime

**Files:**
- Modify: `src/studio/agent.rs` (`Run`, `Chat`, `AgentState`, `launch`, `poll`, `stop`, `interrupt`, `swap_chat`, `resume`, `new_chat`, `start_fake_run`, tests)
- Modify: `src/studio/agent_opencode.rs` (`end_run` visibility only if needed)
- Test: inline tests in `agent.rs` and `agent_opencode.rs`

**Interfaces:**
- Consumes: Task 1 `Stream`, `Preflight`, `start_preflight`, `PREFLIGHT_TIMEOUT`; Task 3 server/session accessors and `opencode_key`.
- Produces: working OpenCode turns; `pub(crate) fn end_run(child: &mut Child)`.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn opencode_turn_creates_patch_checks_restricts_and_streams()
// ZIGZAG_OPENCODE points at a temp shell script:
//   api patch ... -> exit 1
//   api post /api/session ... -> echo '{"data":{"id":"ses_new"}}'
//   run ... -> cat stdin to a log file; echo text event with sessionID ses_new; echo tool_use
//             zigzag_get_design completed; echo idle succeeded; exit 0
// AgentState: kind OpenCode, opencode server None, model Some("opencode-go/x"), config temp.
// send(Some(addr), ctx); poll until !running() (bounded loop).
// assert session Some("ses_new"), log contains Said, Tool("get_design", .., Some(true)), Done.
// assert run args include --session ses_new --model opencode-go/x --auto;
// assert stdin log starts with the work brief; second send does not prepend the brief.
// assert the api post body contains deny * and allow zigzag_*.
// assert second turn calls api patch (restricted) before run.

#[test] fn opencode_preflight_failure_shows_the_error_and_does_not_run()
// script: api exit 1 with stderr "Server at http://x rejected the password"; run would touch a file.
// send; poll; assert Error contains that text, no run marker file, session None, !running().

#[test] fn stopping_during_opencode_preflight_kills_the_check()
// script: api sleeps 30; send; wait for marker file created by script; stop();
// assert !running(), log has Error("Stopped."), script pid gone within 2s (or marker for cleanup).

#[test] fn opencode_stream_flushes_trailing_text_at_exit()
// feed text event; process exits 0 with no idle; poll => Said text then Done.
```

- [ ] **Step 2: Run tests, verify failure**

Run: `cargo test --features gui --bin zigzag-studio agent::tests::opencode_`
Expected: fails on missing fields/preflight behavior.

- [ ] **Step 3: Implement**

- `Run` gains `opencode: agent_opencode::Stream`; add `opencode: Stream::default()` (or `new`) to all four `Run` constructors (search `Run {`).
- `Chat` and `AgentState` gain `session_start: Option<agent_opencode::Preflight>` and `new_session: bool`; swap both in `swap_chat`; `new_chat` clears `session_start` (via `stop`) and `new_session`; `resume` sets `new_session = false`; `send_with` when resetting kind sets `new_session = false`.
- Split existing `launch` into:
  - `launch(...)`: for OpenCode, find program; start `agent_opencode::start_preflight(program, server, password, path, session, wake)`; store `deferred = Some(Deferred{...})`, `session_start = Some(preflight)`, push Error on spawn failure and return; all other kinds call `launch_now(...)`.
  - `launch_now(...)`: existing launch body, but for OpenCode `first = std::mem::take(&mut self.new_session)`; prepend `self.kind.brief(self.role)` to the prompt for Codex first or OpenCode first (Claude keeps `--append-system-prompt`; Antigravity keeps its workspace file). Keep stdin prompt and `--file` image args.
- `poll` at the top:
  - If `session_start` exists: on `expired()` -> `stop()` the preflight, clear `deferred`, push Error `tr!("OpenCode didn't answer in time.")` (new string), settle. On `rx.try_recv()`:
    - `Ok(Ok((sid, fresh)))`: take preflight, save `session = Some(sid)`, `session_kind = Some(OpenCode)`, `new_session = fresh`; if `fresh && was_resumed` push existing session_gone Info; take `deferred` and call `launch_now`; continue.
    - `Ok(Err(msg))`: clear deferred, push `Entry::Error(format!("OpenCode: {msg}"))`.
  - While `session_start` is still Some, return before the generic deferred handling so the prompt is not launched twice.
- `stop`/`interrupt`: stop `session_start` (kill child, clear), push the same Stopped entries as existing paths, clear deferred.
- `poll` line loop: take `run.opencode`, call `Stream::event(&v, &mut self.session)` for each line, push entries; store back. On `ended`, call `finish()` and push its entries before `settle`.
- In `poll`, lines for OpenCode must not feed `claude_event`/`codex_event`/`agy_event`.
- Add the new translatable string `OpenCode didn't answer in time.` only if not already present.

- [ ] **Step 4: Run tests**

Run: `cargo test --features gui --bin zigzag-studio agent::tests:: agent_opencode::tests::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/studio/agent.rs src/studio/agent_opencode.rs
git commit -m "feat: run OpenCode turns through restricted sessions"
```

---

### Task 5: Settings UI

**Files:**
- Modify: `src/studio/settings.rs` (`settings_agent`, around line 2144 after the model/effort note)
- Modify: `src/studio/language.rs` (`screens()` list)
- Test: `src/studio/language.rs` render tests; Task 3 state tests cover persistence

**Interfaces:**
- Consumes: Task 3 `AgentState` accessors/`opencode_editing`, `crate::mcp_chip::copy_block`.
- Produces: Settings rows for Server, Password, and the MCP command.

- [ ] **Step 1: Add the OpenCode settings screen to the render coverage**

In `src/studio/language.rs::screens()`, add a screen after `Settings › Agent`:
```rust
("Settings › Agent (OpenCode)", |s| {
    s.agent.kind = crate::agent::AgentKind::OpenCode;
    s.open_settings(Section::Agent);
}),
```
Run `cargo test --features gui --bin zigzag-studio language::tests::english_fits` before the UI exists to confirm the screen renders without the group (it passes; after implementation the same test covers the group's labels and fit).

- [ ] **Step 2: Implement**

While `kind == AgentKind::OpenCode` (detected before/after applying the segmented choice; use local `kind`), after the model/effort note:
- `group(ui, "OpenCode", false)` (product name not translated).
- Server row: `row(ui, tr("Server"), ...)` with `TextEdit::singleline` bound to `self.agent.opencode_server().unwrap_or("").to_string()`, `.hint_text(tr("This computer"))`, `.desired_width(220.0)`; on `changed()` call `self.agent.set_opencode_server(Some(text))`; track `r.has_focus()`.
- Note: `tr("The OpenCode server ZigZag runs on. Leave empty to use the one on this computer.")`.
- Password row: masked `TextEdit::singleline(...).password(true)`; on `changed()` call `self.agent.set_opencode_password(Some(text))`; track focus.
- Note: `tr("The server's password, if it has one. OPENCODE_PASSWORD on this computer works too.")`.
- MCP command: `let cmd = format!("opencode mcp add zigzag --global --url http://127.0.0.1:{}/mcp", prefs.agent_port); crate::mcp_chip::copy_block(ui, tr("Add ZigZag to OpenCode"), &cmd);`
- Note: `tr("Run it where OpenCode's server runs. The server must be able to reach ZigZag, for example through an SSH tunnel.")`.
- After drawing both fields, set `self.agent.opencode_editing = focused_server || focused_password`; when kind is not OpenCode set it false.
- Ensure `prefs.agent_port` is read before prefs mutation; no other prefs changes.

- [ ] **Step 3: Run build and render tests**

Run: `cargo check --features gui --bin zigzag-studio`
Expected: no errors.
Run: `cargo test --features gui --bin zigzag-studio language::tests::each_translation_fits language::tests::translated_text_fits`
Expected: PASS after Task 6 translations (run again there).

- [ ] **Step 4: Commit**

```bash
git add src/studio/settings.rs
git commit -m "feat: configure OpenCode server in Settings"
```

---

### Task 6: Documentation, translations and full verification

**Files:**
- Modify: `README.md` (Agent bullet line ~255, Settings bullet ~295, Agents (MCP) section ~308-334)
- Regenerate: `po/zigzag.pot`; Modify: `po/*.po`
- Test: run full studio test suite

**Interfaces:**
- Consumes: all strings added in Tasks 2-5.

- [ ] **Step 1: Update README**

- Agent bullet: list OpenCode with Claude Code, Codex and Antigravity; mention `opencode` and a server URL.
- Settings bullet: mention Server and Password under Agent.
- Agents (MCP) section add **OpenCode** block:
  - Install: `curl -fsSL https://opencode.ai/v2/install | bash` (or Homebrew/npm), OpenCode 2.2+.
  - In ZigZag: Settings › Agent › Runs: OpenCode; set Server (empty = this computer, or `http://host:port`) and Password (`OPENCODE_PASSWORD` on the server).
  - On the machine where OpenCode's server runs: `opencode mcp add zigzag --global --url http://127.0.0.1:7878/mcp`.
  - Remote server: `ssh -R 7878:127.0.0.1:7878 user@this-computer` from the server, then the same MCP URL; must reach ZigZag's MCP endpoint.
  - Choose model with `/model provider/model`, e.g. `opencode-go/deepseek-v4.1-flash`; `opencode models` lists what the server offers.

- [ ] **Step 2: Update translation template**

Run: `ZIGZAG_UPDATE_PO=1 cargo test --features gui --bin zigzag-studio language::tests::translation_files_are_current -- --nocapture`
Expected: `zigzag.pot` and `po/*.po` get the new empty entries; `english-only.txt` unchanged or lower.

- [ ] **Step 3: Translate every new msgid in all 11 `.po` files**

Fill empty `msgstr` entries in `de, es, fr, it, ja, ko, nl, pl, pt_BR, tr, zh_Hans` using the glossary and terse-label rules in `po/README.md`. Keep labels/buttons short. Do not translate `OpenCode`, `ZigZag`, `OPENCODE_PASSWORD`, command text, or `opencode` names.

- [ ] **Step 4: Run translation and layout tests**

Run: `cargo test --features gui --bin zigzag-studio language::tests::`
Expected: PASS, including every string translated and translated text fits.

- [ ] **Step 5: Run the full relevant suite and manual smoke**

Run: `cargo test --features gui --bin zigzag-studio`
Expected: PASS.
Run: `cargo test`
Expected: PASS.

Manual smoke against a local server (already validated during design; repeat after implementation):
1. `opencode serve --hostname 127.0.0.1 --port 4400` with a password and an MCP config containing a tool server named `zigzag` (or real ZigZag MCP).
2. Build/run studio, Settings › Agent: OpenCode, server URL, password, choose `opencode-go/deepseek-v4.1-flash`.
3. Ask for a design change: transcript streams text/tool rows; shell/file tools are unavailable; Stop works; second turn continues.
4. Kill the server or use a wrong password: error appears in transcript, no hang.

- [ ] **Step 6: Commit**

```bash
git add README.md po/
git commit -m "docs: document OpenCode and translate its strings"
```

---

## Self-Review

- Spec coverage: agent kind/brand/setup (Task 2), server settings/password/models/command (Tasks 3, 5), session permissions/preflight/stream/stop/timeout/history (Task 4), MCP docs/remote tunnel (Task 6), tests and translations (Tasks 1-6).
- Type consistency: `AgentState` accessors, `Stream`, `Preflight`, `start_preflight`, `run_args`, `parse_models` signatures are shared by Tasks 1-5.
- Review Focus tests: timeout/error no-run (Task 4 tests, Task 1 preflight error), deleted-session restricted recreation (Task 1 + Task 4), text deltas ordering (Task 1 + Task 4), stop during preflight (Task 1 + Task 4), model failure fallback (Task 3 + `parse_models` Task 1).
- No new dependencies, no listener changes, no automatic MCP config.
