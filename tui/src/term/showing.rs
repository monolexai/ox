use super::*;
use crate::clipboard::{CopyOutcome, TERMINAL_SENT};
use crate::sidebar::{model::Shown, SessionId};
use crate::terminal_source::{MessageAction, ShowAnswer};

pub(super) const SCOPE: &str = "show-to-somebody";

const SHOW: &str = "Show to somebody…";
const LINK: &str = "Copy the show link";
const STOP: &str = "Stop showing";
const GO: &str = "show";
const LEAVE: &str = "leave";
const PREVIEW: &str = "show-one-message";

#[derive(Default)]
pub(super) struct Screen {
    pub(super) texts: Vec<String>,
    message: Option<String>,
    asked: Option<SessionId>,
    title: String,
    ending: bool,
    deciding: bool,
    emails: String,
    approval: bool,
    password: bool,
    minutes: u32,
}

fn warning(conversation: bool) -> String {
    let seen = if conversation { "this conversation" } else { "this terminal and the conversation of an AI in it" };
    format!("Invited viewers see {seen} live, including recent history, command output and secret values. They cannot type. You see each other's email address.")
}

fn viewer_items(session: &SessionId, shown: &Shown, title: &str) -> Vec<Item> {
    let Some(invite) = &shown.invitation else { return Vec::new() };
    let mut rows = Vec::new();
    for viewer in &invite.viewers {
        let action = |label: &str, verb: &str| menu_row(&format!("{label} {} · {title}", viewer.name),
            &format!("/sidebar {verb} {} {} {}", invite.id, viewer.id, session.selector()));
        if viewer.waiting { rows.push(action("Allow", "viewer-allow")); }
        rows.push(action(if viewer.waiting { "Decline" } else { "Remove" }, "viewer-remove"));
    }
    rows
}

impl UiLoop {
    fn shown(&self, session: &SessionId) -> Option<&Shown> {
        self.sidebar.as_ref()?.tree().session(session)?.shown.as_ref()
    }

    pub(super) fn shown_words(&self) -> Option<String> {
        let session = self.active_session()?;
        let mut lines: Vec<String> = self.shown(&session).map(Shown::sentence).into_iter().collect();
        for message in self.terminals.shown_messages(&session) {
            lines.push(format!("Message · {}", message.shown.sentence()));
        }
        (!lines.is_empty()).then(|| format!("{} · {} m {STOP}", lines.join(" · "), self.leader.label()))
    }

    pub(super) fn message_items(&self, session: &SessionId) -> Vec<Item> {
        self.showing.texts.iter().enumerate().map(|(index, text)| {
            let label = if self.showing.texts.len() == 1 { "Show this text…".to_owned() } else { format!("Show text {}…", index + 1) };
            let mut row = menu_row(&label, &format!("/sidebar show-text {index} {}", session.selector()));
            row.help = text.lines().next().unwrap_or_default().to_owned();
            row
        }).collect()
    }

    fn preview_message(&mut self, session: SessionId, index: usize) {
        let Some(text) = std::mem::take(&mut self.showing.texts).into_iter().nth(index) else { return };
        self.overlay = Some(Overlay::appearance_detail("Show only this text? · Enter to continue", text.clone()).scoped_to(PREVIEW));
        self.showing = Screen { asked: Some(session), message: Some(text), title: "Message".into(), ..Screen::default() };
        self.menu_object = None;
        self.sides.focus(None);
        self.dirty = true;
    }

    pub(super) fn message_preview_key(&mut self, key: KeyEvent) -> bool {
        if !self.overlay.as_ref().is_some_and(|overlay| overlay.in_scope(PREVIEW)) { return false; }
        if key.code == KeyCode::Esc { self.showing = Screen::default(); }
        if key.code != KeyCode::Enter { return false; }
        self.showing.minutes = 60;
        self.invite_menu();
        true
    }

    pub(super) fn showing_items(&self, session: &SessionId) -> Vec<Item> {
        let act = |label: &str, verb: &str| menu_row(label, &format!("/sidebar {verb} {}", session.selector()));
        let can_show = self.terminals.shows(session);
        let mut items = match (self.shown(session).is_some(), can_show) {
            (true, true) => vec![act(LINK, "show"), act(STOP, "show-end")],
            (true, false) => vec![act(STOP, "show-end")],
            (false, true) => vec![act(SHOW, "show")],
            (false, false) => Vec::new(),
        };
        if let Some(live) = self.shown(session).filter(|_| can_show) {
            items.extend(viewer_items(session, live, "Live"));
        }
        for message in self.terminals.shown_messages(session) {
            let since = chrono::DateTime::from_timestamp_millis(message.since_ms)
                .map(|at| at.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S%.3f").to_string()).unwrap_or_default();
            let mut action = |label: &str, verb: &str| {
                let mut item = act(&format!("{label} · {since}"), &format!("{verb} {}", message.id));
                item.help = message.shown.sentence();
                items.push(item);
            };
            if can_show { action("Copy message link", "message-link"); }
            action("Stop showing message", "message-end");
            if can_show { items.extend(viewer_items(session, &message.shown, &format!("Message {since}"))); }
        }
        items
    }

    pub(super) fn showing_verb(&mut self, verb: &str, selector: &str) -> bool {
        if matches!(verb, "viewer-allow" | "viewer-remove") {
            let Some((id, rest)) = selector.split_once(' ') else { return true };
            let Some((viewer, selector)) = rest.split_once(' ') else { return true };
            if let Some(session) = SessionId::from_selector(selector) {
                self.begin_message(&session, MessageAction::Decide { id: id.into(), viewer: viewer.into(), allow: verb == "viewer-allow" });
            }
            return true;
        }
        if matches!(verb, "show-text" | "message-link" | "message-end") {
            let Some((id, selector)) = selector.split_once(' ') else { return true };
            let Some(session) = SessionId::from_selector(selector) else { return true };
            if verb == "show-text" {
                if let Ok(index) = id.parse() { self.preview_message(session, index); }
            } else {
                self.begin_message(&session, if verb == "message-end" { MessageAction::End(id.into()) } else { MessageAction::Link(id.into()) });
            }
            return true;
        }
        if !matches!(verb, "show" | "show-end") { return false; }
        let Some(session) = SessionId::from_selector(selector) else { return true };
        let title = self.sidebar.as_ref().and_then(|panel| panel.session_title(&session)).unwrap_or_else(|| session.native_id.clone());
        if verb == "show" { self.show_to_somebody(session, title); } else { self.begin_show(&session, title, true); }
        true
    }

    fn show_to_somebody(&mut self, session: SessionId, title: String) {
        if let Some(shown) = self.shown(&session) {
            if let Some(invite) = &shown.invitation {
                let action = MessageAction::InvitationLink(invite.id.clone());
                self.begin_message(&session, action);
            } else { self.begin_show(&session, title, false); }
            return;
        }
        self.showing = Screen { asked: Some(session), title, minutes: 60, approval: true, ..Screen::default() };
        self.menu_object = None;
        self.sides.focus(None);
        self.invite_menu();
    }

    fn invite_menu(&mut self) {
        let s = &self.showing;
        let Some(session) = &s.asked else { return };
        let help = if s.message.is_some() {
            "Only the previewed text is shown. You see each other's email address. Send the password separately.".into()
        } else { warning(self.terminals.close_effect(session) != CloseEffect::Terminate) };
        let choice = |label: &str, value: &str| Item { value: value.into(), label: label.into(), help: help.clone(), ..Item::default() };
        let on = |value| if value { "yes" } else { "no" };
        let mut choices = vec![
            choice(&format!("Invite by email · {}", if s.emails.is_empty() { "enter addresses…" } else { &s.emails }), "emails"),
            choice(&format!("Require my approval · {}", on(s.approval)), "approval"),
            choice(&format!("Separate password · {}", on(s.password)), "password"),
            choice(&format!("Stop after {} minutes", s.minutes), "time"),
        ];
        if !s.emails.is_empty() || s.approval || s.password {
            choices.push(choice("Copy the link and show it", GO));
        }
        choices.push(choice("Cancel", LEAVE));
        self.overlay = Some(Overlay::value_menu(&format!("Show {} · Who can watch after signing in?", s.title), choices).scoped_to(SCOPE));
        self.dirty = true;
    }

    pub(super) fn pick_show(&mut self, value: &str) {
        self.overlay = None;
        self.dirty = true;
        let s = &mut self.showing;
        match value {
            "emails" => {
                self.overlay = Some(Overlay::input("Invited email addresses", "addresses:", &s.emails, "Separate addresses with commas").scoped_to(SCOPE));
                return;
            }
            "approval" => s.approval = !s.approval,
            "password" => s.password = !s.password,
            "time" => s.minutes = match s.minutes { 60 => 1440, 1440 => 15, _ => 60 },
            GO => {
                let Some(session) = s.asked.take() else { return };
                let emails = s.emails.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect();
                let action = MessageAction::Invite { text: s.message.take(), emails, approval: s.approval, password: s.password, minutes: s.minutes };
                let title = std::mem::take(&mut s.title);
                self.begin_message(&session, action);
                self.showing.title = title;
                return;
            }
            text if text.starts_with("addresses:") => s.emails = text["addresses:".len()..].trim().into(),
            _ => { self.showing = Screen::default(); return; }
        }
        self.invite_menu();
    }

    fn begin_show(&mut self, session: &SessionId, title: String, ending: bool) {
        self.showing = Screen { title, ending, ..Screen::default() };
        self.dirty = true;
        let begun = if ending { self.terminals.begin_show_end(session) } else { self.terminals.begin_show(session) };
        if let Err(why) = begun { self.show_failed(&why); }
    }

    fn begin_message(&mut self, session: &SessionId, action: MessageAction) {
        let title = if matches!(action, MessageAction::InvitationLink(_) | MessageAction::Invite { text: None, .. }) { "Live view" } else { "Message" };
        self.showing = Screen { title: title.into(), ending: matches!(action, MessageAction::End(_)),
            deciding: matches!(action, MessageAction::Decide { .. }), ..Screen::default() };
        self.dirty = true;
        if let Err(why) = self.terminals.begin_message(session, action) { self.show_failed(&why); }
    }

    fn show_failed(&mut self, why: &str) {
        if self.showing.deciding {
            self.transcript.show_warning(&format!("Could not update viewer access: {why}"));
            return;
        }
        let Screen { title, ending, .. } = &self.showing;
        let words = if *ending { format!("{title} is still shown: {why}") } else { format!("{title} is not shown: {why}") };
        self.transcript.show_warning(&words);
    }

    pub(super) fn poll_shown(&mut self) {
        let Some(answer) = self.terminals.poll_shown() else { return };
        self.dirty = true;
        let title = self.showing.title.clone();
        match answer {
            Ok(ShowAnswer::Link(link, password)) => {
                if let Some(word) = password {
                    self.overlay = Some(Overlay::appearance_detail("Send this password separately · shown once", word));
                }
                match crate::commands::write_clipboard(&link).and_then(|request| self.device.copy(request)) {
                    Ok(CopyOutcome::Native) => self.transcript.show_status(&format!("{title} is shown. The link is copied.")),
                    Ok(CopyOutcome::TerminalSent) => self.transcript.show_status(&format!("{title} is shown. {TERMINAL_SENT}")),
                    Err(error) => self.transcript.show_warning(&format!("{title} is shown. Not copied: {error}. The link: {link}")),
                }
            }
            Ok(ShowAnswer::Updated) => self.transcript.show_status("Viewer decision sent"),
            Ok(ShowAnswer::Ended) => self.transcript.show_status(&format!("{title} is no longer shown.")),
            Err(why) => self.show_failed(&why),
        }
    }
}
