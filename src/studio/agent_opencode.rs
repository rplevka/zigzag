//! OpenCode's side of the Agent panel: permissions, session preflight,
//! model listing, command arguments and its `--format json` stream.

use crate::agent::{Entry, ModelInfo, short, tool_name};
use serde_json::{Value, json};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zigzag::{i18n::tr, tr};

/// How long a session preflight may take before the panel gives up.
pub(crate) const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(15);

/// The ruleset every ZigZag session gets: everything denied except
/// ZigZag's own MCP tools.
pub(crate) fn permissions() -> Value {
    json!([
        {"action": "*", "resource": "*", "effect": "deny"},
        {"action": "zigzag_*", "resource": "*", "effect": "allow"}
    ])
}

pub(crate) fn session_create_body() -> Value {
    json!({ "permissions": permissions() })
}

pub(crate) fn session_patch_body() -> Value {
    json!({ "permissions": permissions() })
}

/// The session id in `opencode api`'s JSON output, allowing warnings around it.
pub(crate) fn parse_session_id(stdout: &str) -> Option<String> {
    let start = stdout.find('{')?;
    let end = stdout.rfind('}')?;
    let v: Value = serde_json::from_str(&stdout[start..=end]).ok()?;
    v["data"]["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Lines of `opencode models`, which are `provider/model`.
pub(crate) fn parse_models(stdout: &str) -> Vec<ModelInfo> {
    let mut out: Vec<ModelInfo> = Vec::new();
    for line in stdout.lines().map(str::trim) {
        if line.is_empty() || !line.contains('/') || line.chars().any(char::is_whitespace) {
            continue;
        }
        if out.iter().any(|m| m.id == line) {
            continue;
        }
        out.push(ModelInfo {
            id: line.to_string(),
            name: line.to_string(),
            about: String::new(),
            efforts: Vec::new(),
        });
    }
    out
}

/// A server URL as OpenCode takes it; empty means this computer's service.
pub(crate) fn server_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.contains("://") {
        Some(s.to_string())
    } else {
        Some(format!("http://{s}"))
    }
}

/// Arguments after `opencode` for one turn.
pub(crate) fn run_args(
    server: Option<&str>,
    session: Option<&str>,
    model: Option<&str>,
    images: &[PathBuf],
) -> Vec<String> {
    let mut out: Vec<String> = vec!["run".into(), "--format".into(), "json".into()];
    if let Some(s) = session {
        out.push("--session".into());
        out.push(s.to_string());
    }
    if let Some(s) = server.and_then(server_url) {
        out.push("--server".into());
        out.push(s);
    }
    if let Some(m) = model {
        out.push("--model".into());
        out.push(m.to_string());
    }
    for p in images {
        out.push("--file".into());
        out.push(p.display().to_string());
    }
    out.push("--auto".into());
    out
}

fn valid_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn apply_env(cmd: &mut Command, password: Option<&str>, path: Option<&str>) {
    crate::no_console(cmd);
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    if let Some(p) = password {
        cmd.env("OPENCODE_PASSWORD", p);
    }
}

fn api_command(
    program: &Path,
    method: &str,
    route: &str,
    body: &Value,
    server: Option<&str>,
    password: Option<&str>,
    path: Option<&str>,
) -> Command {
    let mut cmd = Command::new(program);
    apply_env(&mut cmd, password, path);
    cmd.arg("api").arg(method).arg(route);
    if let Some(s) = server.and_then(server_url) {
        cmd.arg("--server").arg(s);
    }
    cmd.arg("-d").arg(body.to_string());
    cmd
}

fn spawn_api(mut cmd: Command) -> std::io::Result<(Child, ChildStdout, ChildStderr)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let out = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("no stdout"))?;
    let err = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("no stderr"))?;
    Ok((child, out, err))
}

fn error_text(out: &str, err: &str, status: Option<std::process::ExitStatus>) -> String {
    if let Some(line) = err
        .lines()
        .chain(out.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
    {
        return line.to_string();
    }
    match status.and_then(|s| s.code()) {
        Some(c) => format!("opencode exited with {c}"),
        None => "opencode exited".into(),
    }
}

fn wait_output(
    shared: &Arc<Mutex<Child>>,
    stdout: ChildStdout,
    stderr: ChildStderr,
) -> (Option<std::process::ExitStatus>, String, String) {
    let out_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stdout).read_to_string(&mut s);
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut s);
        s
    });
    let status = loop {
        let state = match shared.lock() {
            Ok(mut c) => match c.try_wait() {
                Ok(found) => found.map(Ok),
                Err(e) => Some(Err(e)),
            },
            Err(_) => Some(Err(std::io::Error::other("preflight process lock poisoned"))),
        };
        match state {
            Some(Ok(status)) => break Some(status),
            Some(Err(_)) => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    (
        status,
        out_thread.join().unwrap_or_default(),
        err_thread.join().unwrap_or_default(),
    )
}

/// A session check running off the UI thread.
pub(crate) struct Preflight {
    pub(crate) rx: Receiver<Result<(String, bool), String>>,
    child: Arc<Mutex<Child>>,
    cancel: Arc<AtomicBool>,
    pub(crate) at: Instant,
}

impl Preflight {
    /// End the check now (Stop, a new chat, or its time up).
    pub(crate) fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut child) = self.child.lock() {
            crate::agent::end_run(&mut child);
        }
    }

    pub(crate) fn expired(&self) -> bool {
        self.at.elapsed() > PREFLIGHT_TIMEOUT
    }
}

/// Check the session's permissions, or create a restricted session when it
/// is gone. `Ok((id, fresh))`, with `fresh` true when a new session was made.
pub(crate) fn start_preflight(
    program: &Path,
    server: Option<&str>,
    password: Option<&str>,
    path: Option<&str>,
    session: Option<&str>,
    wake: impl Fn() + Send + 'static,
) -> std::io::Result<Preflight> {
    let server = server.and_then(server_url);
    let patch_id = session.filter(|s| valid_session_id(s)).map(str::to_string);
    let first = match &patch_id {
        Some(id) => api_command(
            program,
            "patch",
            &format!("/api/session/{id}"),
            &session_patch_body(),
            server.as_deref(),
            password,
            path,
        ),
        None => api_command(
            program,
            "post",
            "/api/session",
            &session_create_body(),
            server.as_deref(),
            password,
            path,
        ),
    };
    let (child, stdout, stderr) = spawn_api(first)?;
    let shared = Arc::new(Mutex::new(child));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let program = program.to_path_buf();
    let password = password.map(str::to_string);
    let path = path.map(str::to_string);
    let shared2 = shared.clone();
    let cancel2 = cancel.clone();
    std::thread::Builder::new()
        .name("opencode-preflight".into())
        .spawn(move || {
            let result = (|| -> Result<(String, bool), String> {
                let (status, out, err) = wait_output(&shared2, stdout, stderr);
                let first_ok = status.is_some_and(|s| s.success());
                match &patch_id {
                    Some(id) => {
                        if first_ok {
                            return Ok((id.clone(), false));
                        }
                        if cancel2.load(Ordering::SeqCst) {
                            return Err(error_text(&out, &err, status));
                        }
                    }
                    None => {
                        if first_ok {
                            return parse_session_id(&out)
                                .map(|id| (id, true))
                                .ok_or_else(|| "OpenCode returned no session id".to_string());
                        }
                        return Err(error_text(&out, &err, status));
                    }
                }
                let cmd = api_command(
                    &program,
                    "post",
                    "/api/session",
                    &session_create_body(),
                    server.as_deref(),
                    password.as_deref(),
                    path.as_deref(),
                );
                let (child, stdout, stderr) = spawn_api(cmd).map_err(|e| e.to_string())?;
                if let Ok(mut slot) = shared2.lock() {
                    *slot = child;
                }
                let (status, out, err) = wait_output(&shared2, stdout, stderr);
                if status.is_some_and(|s| s.success()) {
                    parse_session_id(&out)
                        .map(|id| (id, true))
                        .ok_or_else(|| "OpenCode returned no session id".to_string())
                } else {
                    Err(error_text(&out, &err, status))
                }
            })();
            let _ = tx.send(result);
            wake();
        })
        .map_err(std::io::Error::other)?;
    Ok(Preflight {
        rx,
        child: shared,
        cancel,
        at: Instant::now(),
    })
}

/// The models an OpenCode server lists, or none if it can't be asked.
pub(crate) fn list_models(
    program: &Path,
    server: Option<&str>,
    password: Option<&str>,
    path: Option<&str>,
) -> Vec<ModelInfo> {
    let mut cmd = Command::new(program);
    apply_env(&mut cmd, password, path);
    cmd.arg("models");
    if let Some(s) = server.and_then(server_url) {
        cmd.arg("--server").arg(s);
    }
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_models(&String::from_utf8_lossy(&out.stdout))
}

/// What OpenCode has said so far in a turn: text comes in deltas, one part at
/// a time, and is flushed at the end of a part's step or before an action.
#[derive(Default)]
pub(crate) struct Stream {
    parts: Vec<(String, String)>,
}

impl Stream {
    pub(crate) fn new() -> Stream {
        Stream::default()
    }

    fn flush(&mut self, out: &mut Vec<(Option<String>, Entry)>) {
        for (_, mut text) in self.parts.drain(..) {
            let t = text.trim();
            if t.is_empty() {
                continue;
            }
            text = t.to_string();
            out.push((None, Entry::Said(text)));
        }
    }

    /// One `--format json` line's entries, in order.
    pub(crate) fn event(
        &mut self,
        v: &Value,
        session: &mut Option<String>,
    ) -> Vec<(Option<String>, Entry)> {
        if let Some(s) = v["sessionID"].as_str().filter(|s| !s.is_empty()) {
            *session = Some(s.to_string());
        }
        let mut out = Vec::new();
        match v["type"].as_str() {
            Some("text") => {
                let part = &v["part"];
                if let Some(t) = part["text"].as_str() {
                    let id = part["id"].as_str().unwrap_or("text").to_string();
                    match self.parts.iter_mut().find(|(k, _)| *k == id) {
                        Some((_, buf)) => buf.push_str(t),
                        None => self.parts.push((id, t.to_string())),
                    }
                }
            }
            Some("step_finish") => self.flush(&mut out),
            Some("tool_use") => {
                self.flush(&mut out);
                let part = &v["part"];
                let raw = part["tool"].as_str().unwrap_or("tool");
                let raw = raw.strip_prefix("zigzag_").unwrap_or(raw);
                let name = tool_name(raw);
                let state = &part["state"];
                let ok = state["status"] == "completed";
                let input = &state["input"];
                let args = if input.is_null() { String::new() } else { short(input) };
                out.push((None, Entry::Tool(name.clone(), args, Some(ok))));
                if !ok {
                    let msg = state["error"]["message"]
                        .as_str()
                        .or_else(|| state["error"].as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    let err = if msg.is_empty() {
                        tr!("{tool} failed.", tool = name)
                    } else {
                        format!("{name}: {msg}")
                    };
                    out.push((None, Entry::Error(err)));
                }
            }
            Some("error") => {
                self.flush(&mut out);
                let e = &v["error"];
                let msg = e["message"]
                    .as_str()
                    .or_else(|| e.as_str())
                    .map(str::trim)
                    .unwrap_or("");
                let err = if msg.is_empty() {
                    tr!("Stopped: {why}", why = "error")
                } else {
                    msg.to_string()
                };
                out.push((None, Entry::Error(err)));
            }
            Some("idle") => {
                self.flush(&mut out);
                match v["outcome"].as_str() {
                    Some("succeeded") => out.push((None, Entry::Done(String::new()))),
                    Some("failed") => {
                        let e = &v["error"];
                        let msg = e["message"]
                            .as_str()
                            .or_else(|| e.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let err = if msg.is_empty() {
                            tr!("Stopped: {why}", why = "failed")
                        } else {
                            msg.to_string()
                        };
                        out.push((None, Entry::Error(err)));
                    }
                    Some("interrupted") => {
                        out.push((None, Entry::Error(tr("Stopped.").to_string())))
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        out
    }

    /// Flush anything still being said when the process ends.
    pub(crate) fn finish(&mut self) -> Vec<(Option<String>, Entry)> {
        let mut out = Vec::new();
        self.flush(&mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Entry, ModelInfo};
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    #[test]
    fn session_permissions_allow_only_zigzag_tools() {
        assert_eq!(
            permissions(),
            json!([
                {"action": "*", "resource": "*", "effect": "deny"},
                {"action": "zigzag_*", "resource": "*", "effect": "allow"}
            ])
        );
        assert!(session_create_body()["permissions"].is_array());
        assert_eq!(session_patch_body()["permissions"], permissions());
    }

    #[test]
    fn reads_a_created_session_id() {
        assert_eq!(
            parse_session_id(r#"{"data":{"id":"ses_1"}}"#),
            Some("ses_1".into())
        );
        assert_eq!(parse_session_id("not json"), None);
        assert_eq!(parse_session_id("{}"), None);
        assert_eq!(
            parse_session_id("warning\n{\"data\":{\"id\":\"ses_2\"}}\n"),
            Some("ses_2".into())
        );
    }

    #[test]
    fn parses_provider_models_and_ignores_noise() {
        let models = parse_models(
            "opencode-go/deepseek-v4.1-flash\nError: Server down\n\nopencode-go/deepseek-v4.1-flash\n",
        );
        assert_eq!(
            models,
            vec![ModelInfo {
                id: "opencode-go/deepseek-v4.1-flash".into(),
                name: "opencode-go/deepseek-v4.1-flash".into(),
                about: String::new(),
                efforts: Vec::new(),
            }]
        );
        assert!(parse_models("No models\n").is_empty());
    }

    #[test]
    fn server_url_keeps_http_and_adds_it_when_missing() {
        assert_eq!(server_url("nas:4096"), Some("http://nas:4096".into()));
        assert_eq!(server_url("https://x/"), Some("https://x/".into()));
        assert_eq!(server_url("  "), None);
    }

    #[test]
    fn run_arguments_cover_options_and_images() {
        let images = vec![PathBuf::from("/tmp/a.png")];
        assert_eq!(
            run_args(
                Some("http://nas:4096"),
                Some("ses_1"),
                Some("opencode-go/deepseek-v4.1-flash"),
                &images
            ),
            vec![
                "run",
                "--format",
                "json",
                "--session",
                "ses_1",
                "--server",
                "http://nas:4096",
                "--model",
                "opencode-go/deepseek-v4.1-flash",
                "--file",
                "/tmp/a.png",
                "--auto"
            ]
        );
        assert_eq!(
            run_args(None, None, None, &[]),
            vec!["run", "--format", "json", "--auto"]
        );
    }

    #[test]
    fn stream_accumulates_text_deltas_and_flushes_before_tools() {
        let mut st = Stream::new();
        let mut session = None;
        assert!(st
            .event(
                &json!({
                    "type": "text", "sessionID": "ses_1",
                    "part": {"id": "a", "type": "text", "text": "Hel"}
                }),
                &mut session,
            )
            .is_empty());
        assert!(st
            .event(
                &json!({
                    "type": "text", "sessionID": "ses_1",
                    "part": {"id": "a", "type": "text", "text": "lo"}
                }),
                &mut session,
            )
            .is_empty());
        let entries = st.event(
            &json!({
                "type": "tool_use", "sessionID": "ses_1",
                "part": {
                    "partID": "p1", "tool": "zigzag_get_design",
                    "state": {"status": "completed", "input": {"width_mm": 40}}
                }
            }),
            &mut session,
        );
        assert_eq!(session.as_deref(), Some("ses_1"));
        assert_eq!(
            entries,
            vec![
                (None, Entry::Said("Hello".into())),
                (None, Entry::Tool("get_design".into(), "width_mm: 40".into(), Some(true))),
            ]
        );
        let entries = st.event(
            &json!({"type": "step_finish", "sessionID": "ses_1"}),
            &mut session,
        );
        assert!(entries.is_empty());
        assert!(st.finish().is_empty());
    }

    #[test]
    fn stream_reports_failed_tools_and_server_errors() {
        let mut st = Stream::new();
        let mut session = None;
        let entries = st.event(
            &json!({
                "type": "tool_use", "sessionID": "ses_1",
                "part": {
                    "partID": "p1", "tool": "zigzag_get_design",
                    "state": {"status": "error", "error": {"message": "denied"}}
                }
            }),
            &mut session,
        );
        assert_eq!(
            entries,
            vec![
                (None, Entry::Tool("get_design".into(), String::new(), Some(false))),
                (None, Entry::Error("get_design: denied".into())),
            ]
        );
        let entries = st.event(
            &json!({
                "type": "error", "sessionID": "ses_1",
                "error": {"type": "unknown", "message": "Server at http://x rejected the password"}
            }),
            &mut session,
        );
        assert_eq!(
            entries,
            vec![(None, Entry::Error("Server at http://x rejected the password".into()))]
        );
    }

    #[test]
    fn stream_idle_success_and_failure_and_session_capture() {
        let mut st = Stream::new();
        let mut session = None;
        let entries = st.event(
            &json!({"type": "idle", "sessionID": "ses_9", "outcome": "succeeded"}),
            &mut session,
        );
        assert_eq!(session.as_deref(), Some("ses_9"));
        assert_eq!(entries, vec![(None, Entry::Done(String::new()))]);
        let entries = st.event(
            &json!({"type": "idle", "sessionID": "ses_9", "outcome": "failed", "error": {"message": "boom"}}),
            &mut session,
        );
        assert_eq!(entries, vec![(None, Entry::Error("boom".into()))]);
        let entries = st.event(
            &json!({"type": "idle", "sessionID": "ses_9", "outcome": "interrupted"}),
            &mut session,
        );
        assert_eq!(entries, vec![(None, Entry::Error("Stopped.".into()))]);
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }

    #[cfg(unix)]
    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "zigzag-opencode-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    #[test]
    fn preflight_recreates_a_missing_session_with_permissions() {
        let dir = temp("preflight-new");
        let out = dir.join("body.json");
        let marker = dir.join("posted");
        let body = format!(
            r#"case "$*" in
  *"api patch"*) exit 1 ;;
  *"api post /api/session"*)
    touch "{marker}"
    prev=""
    for a in "$@"; do
      if [ "$prev" = "-d" ]; then printf '%s' "$a" > "{out}"; fi
      prev="$a"
    done
    echo '{{"data":{{"id":"ses_new"}}}}'
    ;;
esac"#,
            marker = marker.display(),
            out = out.display()
        );
        let p = script(&dir, "opencode", &body);
        let pre = start_preflight(&p, None, None, None, Some("ses_old"), || {})
            .expect("starts");
        let (id, fresh) = pre
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("answers")
            .expect("ok");
        assert_eq!((id.as_str(), fresh), ("ses_new", true));
        assert!(marker.exists(), "create was called");
        let body: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(body["permissions"], permissions());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn preflight_keeps_an_existing_restricted_session() {
        let dir = temp("preflight-old");
        let marker = dir.join("posted");
        let body = format!(
            r#"case "$*" in
  *"api patch"*) exit 0 ;;
  *"api post /api/session"*) touch "{}" ;;
esac"#,
            marker.display()
        );
        let p = script(&dir, "opencode", &body);
        let pre = start_preflight(&p, None, None, None, Some("ses_old"), || {})
            .expect("starts");
        let (id, fresh) = pre
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("answers")
            .expect("ok");
        assert_eq!((id.as_str(), fresh), ("ses_old", false));
        assert!(!marker.exists(), "no create when the patch works");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn preflight_surfaces_server_errors_and_stops() {
        let dir = temp("preflight-err");
        let body = r#"echo "Server at http://x rejected the password" >&2
exit 1"#;
        let p = script(&dir, "bad", body);
        let pre = start_preflight(&p, None, None, None, None, || {}).expect("starts");
        let err = pre
            .rx
            .recv_timeout(Duration::from_secs(5))
            .expect("answers")
            .expect_err("fails");
        assert!(err.contains("rejected the password"), "{err}");

        let sleep = script(&dir, "sleepy", "sleep 30");
        let pre = start_preflight(&sleep, None, None, None, None, || {}).expect("starts");
        assert!(!pre.expired());
        pre.stop();
        let ended = pre.rx.recv_timeout(Duration::from_secs(3));
        assert!(!matches!(ended, Ok(Ok(_))), "stopped preflight must not succeed");
        let mut child = pre.child.lock().unwrap();
        let mut gone = false;
        for _ in 0..50 {
            if child.try_wait().unwrap().is_some() {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(gone, "stopped child exits");
        drop(child);
        let mut pre = pre;
        pre.at = Instant::now() - PREFLIGHT_TIMEOUT - Duration::from_secs(1);
        assert!(pre.expired());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
