use super::browser::{BrowserHit, BrowserRect, BrowserTarget};
use super::{cells, Overlay, OverlayView};
use crate::{paint, palette::{self, Style}};
use lib_terminal_io::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

impl Overlay {
    pub(crate) fn new_flow(&self) -> bool {
        self.session_setup() || self.new_runtime_setup()
    }

    pub(crate) fn open_at(&mut self, row: Option<usize>) {
        self.setup_origin = row.map(|y| (y, self.index));
    }

    pub(crate) fn cancel_setup_press(&mut self) {
        self.setup_press = None;
    }

    pub(crate) fn setup_mouse(&mut self, kind: MouseEventKind, target: Option<BrowserTarget>) -> Option<KeyEvent> {
        use MouseEventKind::*;
        match kind {
            Down(MouseButton::Left) => self.setup_press = target,
            Drag(MouseButton::Left) | Moved => {
                if target != self.setup_press { self.cancel_setup_press(); }
            }
            Up(MouseButton::Left) => {
                let pressed = self.setup_press.take()?;
                if Some(&pressed) != target.as_ref() { return None; }
                match pressed {
                    BrowserTarget::Outside => return Some(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
                    BrowserTarget::Key(key) => return Some(key),
                    BrowserTarget::Field(index) => self.setup_field(index),
                    BrowserTarget::Row(value) | BrowserTarget::Apply(value) if self.browser.is_none() => {
                        self.select_value(&value);
                        return Some(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                    }
                    _ => return self.browser_pointer(&pressed, true),
                }
            }
            ScrollUp | ScrollDown => {
                self.cancel_setup_press();
                return Some(KeyEvent::new(if kind == ScrollUp { KeyCode::Up } else { KeyCode::Down }, KeyModifiers::NONE));
            }
            _ => self.cancel_setup_press(),
        }
        None
    }

    pub(super) fn setup_rows(&self, view: &mut OverlayView, width: usize) {
        if view.items.is_empty() { return; }
        let rows = self.filtered();
        if let Some(row) = rows.get(self.index) { view.setup_primary(&row.value); }
        for &(y, index) in &view.items {
            if let Some(row) = rows.get(index).filter(|row| !row.value.is_empty()) {
                view.browser_hits.push(BrowserHit {
                    rect: BrowserRect { x: 0, y, width, height: 1 },
                    target: BrowserTarget::Row(row.value.clone()),
                });
            }
        }
    }
}

impl OverlayView {
    pub(super) fn paint_setup_bar(&mut self) {
        if !palette::colour_allowed() { return; }
        let Some(y) = self.lines.len().checked_sub(1) else { return; };
        let text = paint::strip_ansi(&self.lines[y]);
        let mut line = String::new();
        for hit in self.browser_hits.iter().filter(|hit| hit.rect.y == y) {
            let x = hit.rect.x;
            line.push_str(&" ".repeat(x.saturating_sub(cells(&line))));
            let button = paint::truncate_cells(&paint::skip_cells(&text, x), hit.rect.width);
            let primary = matches!(&hit.target, BrowserTarget::Apply(_))
                || matches!(&hit.target, BrowserTarget::Key(key) if key.code == KeyCode::Enter);
            if primary { line.push_str(&palette::styled_on(&button, Style::Accent, None, true)); }
            else { line.push_str(&palette::styled(&button, Style::Normal)); }
        }
        if !line.is_empty() { self.lines[y] = line; }
    }

    pub(super) fn setup_primary(&mut self, value: &str) {
        for hit in &mut self.browser_hits {
            if matches!(&hit.target, BrowserTarget::Key(key) if key.code == KeyCode::Enter) {
                hit.target = BrowserTarget::Apply(value.to_owned());
            }
        }
    }

    pub(super) fn field_target(&mut self, y: usize, width: usize, index: usize) {
        self.browser_hits.push(BrowserHit {
            rect: BrowserRect { x: 0, y, width, height: 1 },
            target: BrowserTarget::Field(index),
        });
    }

    pub(super) fn setup_bar(&mut self, width: usize, height: usize, action: &str, back: &str, tools: &[(KeyCode, &str)]) {
        if height < 2 || width == 0 { return; }
        let y = height - 1;
        self.lines.resize(height, String::new());
        let mut line = String::new();
        let mut button = |x: usize, code: KeyCode, text: &str| {
            let modifiers = match code {
                KeyCode::Char('u' | 'd' | 'b' | 'x') => KeyModifiers::CONTROL,
                KeyCode::Char('f') => KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                _ => KeyModifiers::NONE,
            };
            line.push_str(&" ".repeat(x.saturating_sub(cells(&line))));
            line.push_str(text);
            self.browser_hits.push(BrowserHit {
                rect: BrowserRect { x, y, width: cells(text), height: 1 },
                target: BrowserTarget::Key(KeyEvent::new(code, modifiers)),
            });
        };
        let enter = if action.is_empty() { String::new() } else { format!("[Enter {action}]") };
        let leave = format!("[Esc {back}]");
        let leave = if cells(&leave) + cells(&enter) + 1 <= width { leave.as_str() }
            else if width >= 5 { "[Esc]" } else { "Esc" };
        let right = width.saturating_sub(cells(leave));
        let mut x = 0;
        if !enter.is_empty() {
            let text = if cells(&enter) < right { enter.as_str() } else { "[Enter]" };
            if cells(text) < right {
                button(0, KeyCode::Enter, text);
                x = cells(text) + 1;
            }
        }
        if width >= 38 && !enter.is_empty() { x = x.max(18); }
        for &(code, label) in tools {
            let mut text = format!("[{label}]");
            if x + cells(&text) >= right {
                if let Some((short, _)) = label.split_once(' ') { text = format!("[{short}]"); }
            }
            let size = cells(&text);
            if x + size < right {
                button(x, code, &text);
                x += size + 1;
            }
        }
        if width >= cells(leave) { button(right, KeyCode::Esc, leave); }
        self.lines[y] = line;
    }
}
