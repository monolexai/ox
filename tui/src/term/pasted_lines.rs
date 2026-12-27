use super::*;
use lib_terminal_io::event::KeyModifiers;

const BY_HAND: Duration = Duration::from_millis(25);
const MORE: Duration = Duration::from_millis(10);

fn typed(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char('j') | KeyCode::Enter if key.modifiers == KeyModifiers::CONTROL => Some('\n'),
        KeyCode::Char(ch) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => Some(ch),
        KeyCode::Enter if key.modifiers.is_empty() => Some('\r'),
        KeyCode::Tab if key.modifiers.is_empty() => Some('\t'),
        _ => None,
    }
}

impl UiLoop {
    pub(super) fn pasted_lines(&mut self, first: Event, there: bool) -> Event {
        let since = if there { self.keys_from } else { Instant::now() };
        let (mut events, mut text, mut keys) = (vec![first], String::new(), 0);
        let whole = loop {
            if let Some(Event::Key(key)) = events.last() {
                if key.kind != KeyEventKind::Release {
                    let Some(ch) = typed(key) else { break false };
                    keys += 1;
                    text.push(ch);
                }
            }
            let quick = keys > 2 && since.elapsed() < BY_HAND * keys;
            match event::poll(if quick { MORE } else { Duration::ZERO }) {
                Ok(true) => match event::read() {
                    Ok(event) => events.push(event),
                    Err(_) => break quick,
                },
                _ => break quick,
            }
        };
        self.keys_from = Instant::now();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if whole && text.trim_end().contains('\n') {
            events.retain(|event| !matches!(event, Event::Key(_)));
            self.pending.extend(events);
            return Event::Paste(text);
        }
        let first = events.remove(0);
        self.pending.extend(events);
        first
    }
}
