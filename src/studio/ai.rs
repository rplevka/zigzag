//! Whether ZigZag has its AI features (Settings › General › AI): the Agent
//! panel, with its chats, comments and versions, and the server other
//! agents connect to. Turned off, none of it shows, and none of it runs:
//! agents at work stop, no agent's program is looked for, and nothing
//! listens for one. What was kept (chats, each agent's settings, where
//! the panel was) is there again when it's turned back on.

use crate::app::Studio;
use crate::dock::PanelId;
use eframe::egui;
use zigzag::{i18n::tr, tr};

/// What agents that start ZigZag themselves (`--mcp-stdio`) are told.
pub const OFF: &str =
    "ZigZag's AI features are turned off. They're turned on in its Settings, under General.";

/// What turning them off does: said in Settings, and in the Agent panel
/// where they can be turned off too.
pub fn about_off() -> &'static str {
    tr("Off, everything for AI agents is hidden, any at work stop, and none can connect. Your chats and agent settings are kept.")
}

impl Studio {
    /// Whether the AI features are on (and this kind of device has them:
    /// see `platform`).
    pub(crate) fn ai(&self) -> bool {
        crate::platform::PROGRAMS && self.prefs.ai
    }

    /// Turn the AI features off from the Agent panel, which goes too:
    /// where they're turned on again is said in the status bar.
    pub(crate) fn turn_off_ai(&mut self, ctx: &egui::Context) {
        self.prefs.ai = false;
        self.prefs.save();
        self.apply_ai(ctx);
        self.ws.status = tr("AI features are off. Turn them on in Settings › General.").into();
    }

    /// Start the server agents connect to, if there's to be one.
    pub(crate) fn start_mcp(&mut self, ctx: &egui::Context) {
        self.mcp_ui.start_error = None;
        let Some(port) = self.mcp_ui.port.filter(|_| self.ai()) else {
            return;
        };
        let ctx = ctx.clone();
        // (Where to connect, and who has, is under the MCP chip in the
        // status bar.)
        match crate::mcp::start(
            port,
            crate::tools::cached_tool_specs().clone(),
            crate::tools::INSTRUCTIONS.into(),
            move || ctx.request_repaint(),
        ) {
            Ok(server) => self.mcp = Some(server),
            Err(e) => {
                self.ws.status = format!(
                    "{} · {}",
                    self.ws.status,
                    tr!(
                        "MCP server couldn't start on port {port}: {error}",
                        port = port,
                        error = e
                    )
                );
                self.mcp_ui.start_error = Some(e.to_string());
            }
        }
    }

    /// The AI features were turned on or off in Settings: at once.
    pub(crate) fn apply_ai(&mut self, ctx: &egui::Context) {
        let on = self.ai();
        self.dock.without_agent = !on;
        if on {
            // (As Settings now has it, unless this launch was told which
            // port, or to have no server.)
            if self.mcp_ui.from_settings {
                self.mcp_ui.port = self.prefs.agent_port();
            }
            if self.mcp.is_none() {
                // (Just turned off, its last server may still be letting
                // go of the port: a moment for it.)
                for _ in 0..20 {
                    let Some(port) = self.mcp_ui.port else { break };
                    if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                self.start_mcp(ctx);
            }
        } else {
            self.stop_ai();
        }
        self.remake_native_menu();
        ctx.request_repaint();
    }

    /// Stop everything of the agents', in every document.
    fn stop_ai(&mut self) {
        // No more calls first: one waiting for its answer is told it
        // failed as what it would be sent on goes.
        self.mcp = None;
        self.remote = None;
        self.mcp_waiting = None;
        self.mcp_ui.start_error = None;
        self.agent.stop();
        for k in 0..self.tabs.list.len() {
            let mut chat = std::mem::take(&mut self.tabs.list[k].chat);
            if chat.running() {
                self.agent.stop_parked(&mut chat);
            }
            self.tabs.list[k].chat = chat;
        }
        // The turns under way end here: what's changed from now on is the
        // person's, not the agent's.
        for k in 0..self.tab_count() {
            self.visit(k, |s| {
                s.end_turn();
                s.keep_chat();
                s.agent.rest();
            });
        }
        self.agent.stopped = false;
        self.agent.follow = None;
        self.agent.unread = false;
        self.agent.panel_rect = None;
        self.agent.drop_over = false;
        self.agent.drop_icons.clear();
        self.agent.drop_icon = None;
        self.agent.setup.cancel();
        self.review.queued = None;
        self.set_annotating(false);
        self.leave_review();
        if self.dock_ui.flyout == Some(PanelId::Agent) {
            self.dock_ui.flyout = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::Place;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::io::{Read, Write};

    fn studio() -> Harness<'static, Studio> {
        let path =
            std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/badge.svg"));
        let mut s = Studio::with_file(Some(path), None);
        s.agent.config = None;
        let mut h = Harness::builder()
            .with_size(egui::Vec2::new(1400.0, 900.0))
            .build_ui_state(|ui, s: &mut Studio| s.frame(ui), s);
        h.run_steps(4);
        h
    }

    fn set(h: &mut Harness<'static, Studio>, on: bool) {
        let ctx = h.ctx.clone();
        h.state_mut().prefs.ai = on;
        h.state_mut().apply_ai(&ctx);
        h.run_steps(6);
    }

    #[test]
    fn without_ai_nothing_of_the_agents_shows_and_its_keys_do_nothing() {
        let mut h = studio();
        h.state_mut().dock.reveal(PanelId::Agent);
        let ctx = h.ctx.clone();
        h.state_mut().add_note(zigzag::geom::P::new(0.0, 0.0), None);
        h.state_mut().review.notes[0].text = "longer rays".into();
        h.state_mut().set_annotating(true);
        h.run_steps(6);
        for label in ["Agent panel", "MCP status"] {
            assert!(h.query_by_label(label).is_some(), "{label}, to begin with");
        }
        set(&mut h, false);
        for label in ["Agent panel", "MCP status", "Agent", "Prompt"] {
            assert_eq!(h.query_all_by_label(label).count(), 0, "{label}");
        }
        assert!(!h.state().review.annotating && h.state().review.editing.is_none());
        // ⌘K, N, and the ways its panel is opened.
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.key_press(egui::Key::N);
        h.run_steps(4);
        assert!(!h.state().review.annotating, "N doesn't pin comments");
        h.state_mut().toggle_agent();
        h.state_mut().run_action(crate::commands::Action::Panel(PanelId::Agent));
        h.state_mut().dock.reset_layout();
        h.state_mut().fix_issues_with_agent(&ctx);
        h.run_steps(6);
        assert_eq!(h.query_all_by_label("Agent panel").count(), 0);
        assert!(!h.state().agent.running());
        // Nor in the menus, or Settings, which opens on General instead.
        for (title, entries) in h.state().menus() {
            for e in entries {
                if let crate::commands::Entry::Item(a, ..) = e {
                    assert!(!crate::commands::of_ai(a), "{title}");
                }
            }
        }
        h.state_mut().open_settings(crate::settings::Section::Agent);
        h.run_steps(6);
        assert_eq!(h.state().settings_ui.section, crate::settings::Section::General);
        assert_eq!(h.query_all_by_label("Agent").count(), 0, "no section for them");
        // Turned on again, the panel is where it was, with its comment.
        h.get_by_label("Use AI features").scroll_to_me();
        h.run_steps(20);
        h.get_by_label("Use AI features").click();
        h.run_steps(6);
        assert!(h.state().ai());
        h.state_mut().settings_ui.open = false;
        h.run_steps(6);
        assert!(h.query_by_label("Agent panel").is_some());
        assert_eq!(h.state().review.notes.len(), 1);
    }

    #[test]
    fn the_agent_panel_turns_ai_off_and_says_where_its_turned_on() {
        // From its menu, with an agent chosen, and from its Setup page; as
        // it floats, and docked.
        for (setup, place) in [
            (false, Place::Float),
            (false, Place::Left),
            (true, Place::Float),
            (true, Place::Left),
        ] {
            let mut h = studio();
            let s = h.state_mut();
            s.agent.found = std::array::from_fn(|_| Some(Some("/usr/local/bin/agent".into())));
            s.agent.on_setup = setup;
            s.dock.move_panel(PanelId::Agent, place, None);
            s.dock.reveal(PanelId::Agent);
            if !setup {
                s.dock_ui.peek_menu = Some(PanelId::Agent);
            }
            h.run_steps(8);
            if setup {
                // At the panel's foot, all of it showing, with the terminal
                // steps (which don't fit) open too.
                let mut foot = None;
                for open in [false, true] {
                    if open {
                        h.get_by_label_contains("Install from a terminal instead").click();
                        h.run_steps(20);
                    }
                    let off = h.get_by_label("Turn Off AI Features").rect();
                    if !open {
                        let by_hand = h.get_by_label_contains("Install from a terminal instead");
                        assert!(off.top() >= by_hand.rect().bottom(), "{off:?}");
                    }
                    assert!(off.height() > 12.0 && off.bottom() < 900.0 - 28.0, "{off:?}");
                    assert_eq!(*foot.get_or_insert(off), off, "it doesn't scroll");
                }
            }
            h.get_by_label("Turn Off AI Features").click();
            h.run_steps(8);
            assert!(!h.state().prefs.ai, "setup {setup}, {place:?}");
            assert_eq!(h.query_all_by_label("Agent panel").count(), 0);
            assert!(h.state().ws.status.contains("Settings › General"));
            assert!(h.state().agent.panel_rect.is_none());
            // As Settings has it.
            h.state_mut().open_settings(crate::settings::Section::General);
            h.run_steps(4);
            h.get_by_label("Use AI features").scroll_to_me();
            h.run_steps(20);
            h.get_by_label("Use AI features").click();
            h.run_steps(8);
            assert!(h.state().ai() && h.state().dock.visible(PanelId::Agent));
        }
    }

    #[test]
    fn a_dock_with_only_the_agent_in_it_goes_with_it() {
        let mut h = studio();
        h.state_mut().dock.move_panel(PanelId::Agent, Place::Left, None);
        h.run_steps(6);
        let was = h.state().ws.canvas_rect.left();
        set(&mut h, false);
        assert!(h.state().ws.canvas_rect.left() < was - 100.0);
        set(&mut h, true);
        assert_eq!(h.state().ws.canvas_rect.left(), was);
    }

    #[test]
    fn turning_ai_off_stops_agents_in_every_document() {
        // (Only where there's a `sleep` to stand in for an agent.)
        if cfg!(windows) {
            return;
        }
        for elsewhere in [false, true] {
            let mut h = studio();
            h.state_mut().agent.log.push(crate::agent::Entry::You("round it off".into()));
            h.state_mut().begin_turn("round it off".into(), 0);
            h.state_mut().agent.start_fake_run();
            h.state_mut().agent.queued.push("then this".into());
            if elsewhere {
                h.state_mut().run_action(crate::commands::Action::New);
            }
            h.run_steps(4);
            assert!(h.state().agent_tab().is_some());
            set(&mut h, false);
            assert_eq!(h.state().agent_tab(), None, "stopped, elsewhere {elsewhere}");
            assert!(
                h.state().review.turns.iter().all(|t| t.end.is_some()),
                "its turn ended there"
            );
            // Nothing that was waiting goes when it's turned on again.
            set(&mut h, true);
            assert_eq!(h.state().agent_tab(), None);
            assert!(!h.state().agent.running());
        }
    }

    /// What the server at `port` answers a ping (`None`: nothing's there).
    fn ping(port: u16) -> Option<String> {
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
        s.set_read_timeout(Some(std::time::Duration::from_secs(5))).ok()?;
        write!(
            s,
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        Some(out).filter(|o| !o.is_empty())
    }

    #[test]
    fn the_server_gives_up_its_port_and_comes_back_as_settings_has_it() {
        let mut h = studio();
        let free = || {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        let port = free();
        let ctx = h.ctx.clone();
        h.state_mut().prefs.agent_port = port;
        h.state_mut().mcp_ui.port = Some(port);
        h.state_mut().mcp_ui.from_settings = true;
        h.state_mut().start_mcp(&ctx);
        assert!(ping(port).is_some_and(|r| r.contains("200 OK")));
        // Off and straight back on, a few times over: the same port.
        for _ in 0..3 {
            let s = h.state_mut();
            s.prefs.ai = false;
            s.apply_ai(&ctx);
            s.prefs.ai = true;
            s.apply_ai(&ctx);
            assert_eq!(s.mcp_ui.start_error, None);
            assert!(ping(port).is_some_and(|r| r.contains("200 OK")));
        }
        set(&mut h, false);
        assert!(h.state().mcp.is_none());
        let gone = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
        });
        assert!(gone, "nothing listens");
        assert_eq!(ping(port), None);
        // Agents not let connect since: no server.
        h.state_mut().prefs.agent_server = false;
        set(&mut h, true);
        assert!(h.state().mcp.is_none());
        // Nor is there one when ZigZag was started without (--no-mcp).
        h.state_mut().prefs.agent_server = true;
        h.state_mut().mcp_ui.port = None;
        h.state_mut().mcp_ui.from_settings = false;
        set(&mut h, false);
        set(&mut h, true);
        assert!(h.state().mcp.is_none());
        // A port it was given stays, whatever Settings says.
        let given = free();
        h.state_mut().mcp_ui.port = Some(given);
        set(&mut h, false);
        assert!(h.state().mcp.is_none());
        set(&mut h, true);
        assert_eq!(h.state().mcp.as_ref().map(|m| m.addr.port()), Some(given));
    }
}
