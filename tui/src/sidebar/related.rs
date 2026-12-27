use super::model::{self, Row, SessionId, Tree};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Write},
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

pub(super) struct Filter {
    child: Option<Child>,
    send: Sender<Value>,
    results: Receiver<Value>,
    frame: Value,
    result: Value,
}

impl Filter {
    pub(super) fn start() -> Self {
        let (send, input) = mpsc::channel::<Value>();
        let (output, results) = mpsc::channel();
        let mut child = crate::composer_notes::spawn("niia-agent", &["related".into(), "--sidebar".into()], Stdio::null).ok();
        if let Some(process) = child.as_mut() {
            if let (Some(mut stdin), Some(stdout)) = (process.stdin.take(), process.stdout.take()) {
                thread::spawn(move || {
                    for frame in input {
                        if writeln!(stdin, "{frame}").is_err() { break; }
                    }
                });
                thread::spawn(move || {
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        if let Ok(value) = serde_json::from_str(&line) {
                            if output.send(value).is_err() { break; }
                        }
                    }
                });
            }
        }
        Self { child, send, results, frame: Value::Null, result: Value::Null }
    }

    pub(super) fn refresh(&mut self) -> bool {
        if self.child.is_none() { return false; }
        let mut changed = false;
        loop {
            match self.results.try_recv() {
                Ok(next) if next["current"] == self.frame["current"] => {
                    changed |= next != self.result;
                    self.result = next;
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => return changed,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.stop();
                    return true;
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            thread::spawn(move || { let _ = child.wait(); });
        }
    }

    pub(super) fn project(
        &mut self,
        current: Option<&SessionId>,
        tree: &Tree,
        files: &BTreeMap<SessionId, &str>,
        rows: Vec<Row>,
        text: &str,
    ) -> Vec<Row> {
        let current = current.map(SessionId::selector).unwrap_or_default();
        let mut seen = BTreeSet::new();
        let mut sessions = Vec::new();
        let mut candidates = Vec::new();
        for row in rows {
            let Some(id) = row.session() else { continue };
            let Some(session) = tree.session(id) else { continue };
            let selector = id.selector();
            if selector != current && session.mark != model::Mark::Working { continue; }
            if !seen.insert(selector.clone()) { continue; }
            sessions.push(json!({"selector":selector, "title":session.title, "cwd":session.path, "file":files.get(id)}));
            if selector != current && (text.is_empty() || model::matches(tree, id, text)) {
                candidates.push((selector, row));
            }
        }
        let frame = json!({"current":current, "sessions":sessions});
        if frame != self.frame {
            if frame["current"] != self.frame["current"] { self.result = Value::Null; }
            let _ = self.send.send(frame.clone());
            self.frame = frame;
        }
        let mut found = BTreeMap::new();
        for entry in self.result["sessions"].as_array().into_iter().flatten() {
            if let Some(id) = entry["selector"].as_str() { found.insert(id, entry["duplicate"] == true); }
        }
        let mut duplicates = Vec::new();
        let mut related = Vec::new();
        for (id, row) in candidates {
            match found.get(id.as_str()) {
                Some(true) => duplicates.push(row),
                Some(false) => related.push(row),
                None => {}
            }
        }
        let mut shown = Vec::new();
        for (label, rows) in [("Possible duplicates", duplicates), ("Related", related)] {
            if !rows.is_empty() {
                shown.push(Row::Bracket { label: label.into() });
                shown.extend(rows);
            }
        }
        let notice = if self.child.is_none() { "niia-agent unavailable" }
            else if self.result.is_null() || self.result["ranking"] == true { "Finding related work…" }
            else if self.result["local_only"] == true { "Local evidence only" }
            else if shown.is_empty() { "No related sessions here" }
            else { "" };
        if !notice.is_empty() { shown.push(Row::Bracket { label: notice.into() }); }
        shown
    }
}

impl Drop for Filter {
    fn drop(&mut self) { self.stop(); }
}
