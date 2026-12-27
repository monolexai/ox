use super::{AnswerValue, Draft, QuestionKind};
use crate::management::{Action, ActionKind, Attention, Query};
use crate::palette::{styled, Style};
use lib_terminal_io::event::{KeyCode, KeyEvent};

#[derive(Debug)]
pub(crate) enum ModelQuestion {
    Pending,
    Reading(String, Query),
    Open(Box<Editor>),
    Sending(String, Box<Editor>),
}

pub(crate) struct Editor {
    attention: Attention,
    draft: Draft,
    folded: bool,
    following: bool,
    number: usize,
    notice: String,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor").field("request", &self.attention.request_id).finish_non_exhaustive()
    }
}

impl ModelQuestion {
    pub(crate) fn open(attention: Attention, folded: bool, following: bool) -> Option<Self> {
        let form = attention.response_form.clone()?;
        let id = format!("response-{}", uuid::Uuid::new_v4().simple());
        let draft = Draft::new(form, id, &attention.request_id).ok()?;
        Some(Self::Open(Box::new(Editor { attention, draft, folded, following, number: 0, notice: String::new() })))
    }

    pub(crate) fn rows(&self, width: usize, height: usize) -> Vec<String> {
        match self {
            Self::Open(editor) if editor.folded => vec![styled("A question waits · ↑ opens it", Style::Accent)],
            Self::Open(editor) => editor.rows(width, height),
            Self::Sending(..) => vec![styled("Sending answer…", Style::Dim)],
            _ => Vec::new(),
        }
    }
}

impl Editor {
    pub(crate) fn key(&mut self, key: KeyEvent, text: &str) -> bool {
        if !key.modifiers.is_empty() { return false; }
        if self.folded {
            if key.code != KeyCode::Up { return false; }
            self.folded = false;
            return true;
        }
        let draft = &mut self.draft;
        let q = &draft.form.questions[draft.question];
        let prefix = std::mem::take(&mut self.number);
        match key.code {
            KeyCode::Esc => self.folded = true,
            KeyCode::Up | KeyCode::Down if matches!(q.input, QuestionKind::Choices { .. }) => {
                draft.move_option(key.code);
            }
            KeyCode::Char(digit @ '0'..='9') if text.is_empty() => {
                let QuestionKind::Choices { options, .. } = &q.input else { return false };
                let digit = digit as usize - '0' as usize;
                let number = prefix * 10 + digit;
                let number = if number <= options.len() { number } else { digit };
                if number == 0 || number > options.len() { return false; }
                draft.option = number - 1;
                self.number = number;
            }
            KeyCode::Char(' ') if text.is_empty() && matches!(q.input, QuestionKind::Choices { multiple: true, .. }) => draft.select(),
            _ => return false,
        }
        self.notice.clear();
        true
    }

    pub(crate) fn accepts(&self, text: &str) -> bool {
        !self.folded && (text.is_empty() || !matches!(self.draft.form.questions[self.draft.question].input,
            QuestionKind::Choices { note: None, .. }))
    }

    pub(crate) fn enter(&mut self, text: &str, now: u64) -> Result<Option<Action>, String> {
        let draft = &mut self.draft;
        let q = &draft.form.questions[draft.question];
        self.notice.clear();
        self.number = 0;
        match &q.input {
            QuestionKind::Text { .. } => {
                if text.trim().is_empty() && q.required {
                    return Err("Type an answer".into());
                }
                if !text.trim().is_empty() {
                    draft.answers.insert(q.id.clone(), AnswerValue::Text { text: text.to_owned() });
                }
            }
            QuestionKind::Choices { multiple, .. } => {
                if *multiple && !matches!(draft.answers.get(&q.id), Some(AnswerValue::Choices { option_ids, .. }) if !option_ids.is_empty())
                    && (q.required || !text.trim().is_empty()) {
                    return Err("Space selects an option".into());
                }
                draft.text.insert(q.id.clone(), text.to_owned());
                if !multiple { draft.select(); }
            }
        }
        if draft.question + 1 < draft.form.questions.len() {
            draft.question += 1;
            draft.option = 0;
            return Ok(None);
        }
        Ok(Some(Action {
            request_id: draft.response_id.clone(),
            target: self.attention.target.clone(),
            action: ActionKind::Respond,
            expected_generation: Some(self.attention.connection_id.clone()),
            expected_turn_id: self.attention.turn_id.clone(),
            target_operation_id: None,
            continuation: None,
            attention: Some(self.attention.clone()),
            text: Some(draft.payload(now)?),
            role: None,
        }))
    }

    pub(crate) fn notice(&mut self, message: String) {
        self.notice = message;
    }

    fn rows(&self, width: usize, height: usize) -> Vec<String> {
        let draft = &self.draft;
        let q = &draft.form.questions[draft.question];
        let count = draft.form.questions.len();
        let mut prompt = String::new();
        if count > 1 { prompt.push_str(&format!("{}/{} · ", draft.question + 1, count)); }
        prompt.push_str(&q.prompt);
        let clean = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
        let mut rows = crate::paint::wrap_cols(&clean(&prompt), width.max(1));
        let mut hint = String::new();
        if let QuestionKind::Choices { options, multiple, note } = &q.input {
            rows.truncate(height.saturating_sub(2).max(1));
            let room = height.saturating_sub(rows.len() + 1).max(1);
            let start = draft.option.saturating_sub(room / 2).min(options.len().saturating_sub(room));
            for (i, option) in options.iter().enumerate().skip(start).take(room) {
                let marker = if i == draft.option { "›" } else { " " };
                let check = if !multiple { "" }
                    else if matches!(draft.answers.get(&q.id), Some(AnswerValue::Choices { option_ids, .. }) if option_ids.contains(&option.id)) { "[x] " }
                    else { "[ ] " };
                let line = format!("{marker} {}  {check}{}", i + 1, clean(&option.label));
                rows.push(if i == draft.option { styled(&line, Style::Accent) } else { line });
            }
            hint.push_str("↑↓ or number · ");
            if *multiple { hint.push_str("Space marks · "); }
            if note.is_some() { hint.push_str("Type a note · "); }
        } else {
            hint.push_str("Type an answer · ");
        }
        if self.following {
            hint = "Answer in the first window".into();
        } else {
            hint.push_str(if draft.question + 1 < count { "Enter next" } else { "Enter answers" });
        }
        hint.push_str(" · Esc hides");
        rows.push(if self.notice.is_empty() { styled(&hint, Style::Dim) } else { styled(&self.notice, Style::Accent) });
        rows
    }
}
