use super::*;
use crate::clipboard::{CopyOutcome, TERMINAL_SENT};
use crate::sidebar::{model::Shown, SessionId};
use crate::terminal_source::ShowAnswer;

pub(super) const SCOPE: &str = "show-to-somebody";

const SHOW: &str = "Show to somebody…";
const LINK: &str = "Copy the show link";
const STOP: &str = "Stop showing";
const GO: &str = "show";
const LEAVE: &str = "leave";

#[derive(Default)]
pub(super) struct Screen {
    asked: Option<SessionId>,
    title: String,
    ending: bool,
}

fn warning(conversation: bool) -> String {
    let seen = if conversation { "this conversation" } else { "this terminal and the conversation of an AI in it" };
    format!("Whoever has the link and signs in to Monolex sees {seen}, with the last part of what was said before. That includes command output and secret values. They cannot type and see nothing else of this machine. You see each other's e-mail address.")
}

impl UiLoop {
    fn shown(&self, session: &SessionId) -> Option<&Shown> {
        self.sidebar.as_ref()?.tree().session(session)?.shown.as_ref()
    }

    pub(super) fn shown_words(&self) -> Option<String> {
        let shown = self.shown(&self.active_session()?)?;
        Some(format!("{} · {} m {STOP}", shown.sentence(), self.leader.label()))
    }

    pub(super) fn showing_items(&self, session: &SessionId) -> Vec<Item> {
        let act = |label: &str, verb: &str| menu_row(label, &format!("/sidebar {verb} {}", session.selector()));
        match (self.shown(session).is_some(), self.terminals.shows(session)) {
            (true, true) => vec![act(LINK, "show"), act(STOP, "show-end")],
            (true, false) => vec![act(STOP, "show-end")],
            (false, true) => vec![act(SHOW, "show")],
            (false, false) => Vec::new(),
        }
    }

    pub(super) fn showing_verb(&mut self, verb: &str, selector: &str) -> bool {
        if !matches!(verb, "show" | "show-end") { return false; }
        let Some(session) = SessionId::from_selector(selector) else { return true };
        let title = self.sidebar.as_ref().and_then(|panel| panel.session_title(&session)).unwrap_or_else(|| session.native_id.clone());
        if verb == "show" { self.show_to_somebody(session, title); } else { self.begin_show(&session, title, true); }
        true
    }

    fn show_to_somebody(&mut self, session: SessionId, title: String) {
        if self.shown(&session).is_some() {
            self.begin_show(&session, title, false);
            return;
        }
        let help = warning(self.terminals.close_effect(&session) != CloseEffect::Terminate);
        let choice = |label: &str, value: &str| Item { value: value.to_owned(), label: label.to_owned(), help: help.clone(), ..Item::default() };
        self.overlay = Some(Overlay::value_menu(&format!("Show {title} to somebody?"),
            vec![choice("Copy the link and show it", GO), choice("Cancel", LEAVE)]).scoped_to(SCOPE));
        self.showing = Screen { asked: Some(session), title, ending: false };
        self.menu_object = None;
        self.sides.focus(None);
        self.dirty = true;
    }

    pub(super) fn pick_show(&mut self, value: &str) {
        self.overlay = None;
        self.dirty = true;
        let Some(session) = self.showing.asked.take().filter(|_| value == GO) else { return };
        let title = std::mem::take(&mut self.showing.title);
        self.begin_show(&session, title, false);
    }

    fn begin_show(&mut self, session: &SessionId, title: String, ending: bool) {
        self.showing = Screen { asked: None, title, ending };
        self.dirty = true;
        let begun = if ending { self.terminals.begin_show_end(session) } else { self.terminals.begin_show(session) };
        if let Err(why) = begun { self.show_failed(&why); }
    }

    fn show_failed(&mut self, why: &str) {
        let Screen { title, ending, .. } = &self.showing;
        let words = if *ending { format!("{title} is still shown: {why}") } else { format!("{title} is not shown: {why}") };
        self.transcript.show_warning(&words);
    }

    pub(super) fn poll_shown(&mut self) {
        let Some(answer) = self.terminals.poll_shown() else { return };
        self.dirty = true;
        let title = self.showing.title.clone();
        match answer {
            Ok(ShowAnswer::Link(link)) => match crate::commands::write_clipboard(&link).and_then(|request| self.device.copy(request)) {
                Ok(CopyOutcome::Native) => self.transcript.show_status(&format!("{title} is shown. The link is copied.")),
                Ok(CopyOutcome::TerminalSent) => self.transcript.show_status(&format!("{title} is shown. {TERMINAL_SENT}")),
                Err(error) => self.transcript.show_warning(&format!("{title} is shown. Not copied: {error}. The link: {link}")),
            },
            Ok(ShowAnswer::Ended) => self.transcript.show_status(&format!("{title} is no longer shown.")),
            Err(why) => self.show_failed(&why),
        }
    }
}
