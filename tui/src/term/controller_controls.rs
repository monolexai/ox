use super::*;
use crate::terminal_source::ChatCommandFailure;
use crate::sdk_output::{ControlAssociation, ControlState, CanonicalSource};
use canonical_core::controls::{Catalog, Control, Input, Invocation, Receipt, Role, Status};
use canonical_core::session_control::{self as canonical, Availability, Snapshot};
use std::collections::{BTreeMap, BTreeSet};
#[path="native_settings.rs"]
mod native_settings;
#[path="model_list.rs"]
mod model_list;
pub(super) use model_list::SCOPE as MODEL_LIST;

pub(super) const CHANGE_UNKNOWN: &str = "It is not known whether the change took effect; /control-status looks again";
const DISCOVERY_STANDS: Duration = Duration::from_secs(365 * 24 * 3600);
const LIST_WITHIN: Duration = Duration::from_millis(2500);
const LIST_AGAIN: Duration = Duration::from_millis(500);
const LEVEL_WITHIN: Duration = Duration::from_secs(10);
const LOOK_AFTER_TYPING: Duration = Duration::from_millis(1500);
const OPEN: &str = "\u{1e}runtime-open:";
const INVOKE: &str = "\u{1e}runtime-invoke:";
const TEXT: &str = "\u{1e}runtime-text:";
const RELATED: &str = "\u{1e}runtime-related:";
const NOTICES: &str = "\u{1e}runtime-notices";
const OPERATION: &str = "\u{1e}runtime-operation:";
const ORIGINAL_RELATED: &str = "\u{1e}runtime-original-related:";
const SETTINGS_FIELD: &str = "\u{1e}runtime-settings-field:";
const SETTINGS_PICK: &str = "\u{1e}runtime-settings-pick:";
const SETTINGS_APPLY: &str = "\u{1e}runtime-settings-apply:";
const SEPARATOR: char = '\u{1f}';

#[derive(Default)]
pub(super) struct State {
    settings: Option<native_settings::Form>,
    supported: Option<bool>,
    sdk: ControlState,
    catalog: Option<Catalog>,
    asked: Option<(u64, Instant)>,
    refresh: Option<Instant>,
    looked: bool,
    since: Option<Instant>,
    unavailable: Option<String>,
    wanted: Option<Wanted>,
    named: std::collections::VecDeque<(Option<u64>, Wanted)>,
    pending: BTreeMap<u64, Pending>,
    next: Vec<Next>,
    follow: Option<Follow>,
    modal: Option<String>,
    origin: Option<Draft>,
    last: Option<(String, Receipt)>,
    canonical: Option<Snapshot>,
    unsupported_requests: Vec<String>,
    automatic: Option<(canonical::BindingRef, Option<String>)>,
    automatic_closed: bool,
    originals: BTreeMap<String, crate::terminal_source::RetainedControlOperation>,
    resolved: std::collections::VecDeque<String>,
    original_related: Option<(String, Vec<canonical::RelatedSession>)>,
    history: std::collections::VecDeque<String>,
}
#[derive(Clone)]
pub(super) struct Draft { revision: u64, editor: LineEditor }

impl Draft {
    pub(super) fn of(input: &LineEditor) -> Self {
        Self { revision: input.content_revision, editor: input.draft_copy() }
    }

    pub(super) fn sent(self, input: &mut LineEditor, history: &mut History) -> Self {
        if input.content_revision == self.revision && input.as_str() == self.editor.as_str() { input.clear(); }
        history.push_owned(self.editor.submission_text().trim(), &self.editor);
        Self { revision: input.content_revision, editor: self.editor }
    }

    pub(super) fn give_back(self, input: &mut LineEditor) -> Self {
        if input.is_empty() && input.content_revision == self.revision { input.restore_draft(self.editor.clone()); }
        Self { revision: input.content_revision, editor: self.editor }
    }
}

enum Ask { Panel, Line(String), Setting(Role) }

struct Wanted { ask: Ask, origin: Option<Draft>, until: Option<Instant> }

struct Level { value: String, title: String, picked: bool }

struct Follow { model: String, level: Level, default: String, until: Instant }

struct Next { control: Control, invocation: Invocation, chosen: Option<String>, origin: Option<Draft>, after: Option<u64>,
    level: Option<Level>, model: Option<String> }

struct Pending { id: u64, invocation: Invocation, title: String, chosen: Option<String>, role: Role,
    origin: Option<Draft>, at: Instant, unknown: bool, given_up: bool, declined: bool,
    selection: crate::sidebar::SessionId, selector: String, level: Option<Level>, model: Option<String> }
impl Pending {
    fn explained(&self, result: Result<Receipt, ChatCommandFailure>) -> Result<Receipt, ChatCommandFailure> {
        let Some(model) = self.model.as_ref().filter(|_| !self.declined) else { return result };
        let said = |reason: &str| format!("{model} is set, its effort is not. {reason}");
        match result {
            Ok(mut receipt) if receipt.status != Status::Success => { receipt.text = said(&receipt.text); Ok(receipt) },
            Err(ChatCommandFailure::Refused(reason)) => Err(ChatCommandFailure::Refused(said(&reason))),
            other => other,
        }
    }
}
pub(super) struct ReviewedCancel {
    pub target: canonical::CancelTarget,
    pub options_revision: String,
}

fn attention<'a>(snapshot: &'a Snapshot, unsupported: &[String]) -> Option<&'a canonical::PendingRequest> {
    let pending = snapshot.parts.pending.value.as_ref()?;
    pending.iter().find(|request| !request.complete || request.affinity == canonical::ResponseAffinity::ExternalOnly
        || unsupported.contains(&request.instance_id))
        .or_else(|| pending.first())
}

impl State {
    fn asks(&self) -> bool {
        self.canonical.as_ref().and_then(|snapshot| snapshot.parts.input.value.as_ref()).is_some_and(|input|
            input.observation.state == canonical_core::terminal::InputState::Native
                && matches!(input.observation.native_kind, Some(canonical_core::terminal::NativeKind::Approval
                    | canonical_core::terminal::NativeKind::Question)))
    }
    fn unsettled(&self) -> Option<&Pending> {
        self.pending.values().rev().find(|pending| !pending.given_up || self.asks())
    }
    pub(super) fn settling(&self) -> bool {
        !self.named.is_empty() || !self.next.is_empty() || self.follow.is_some() || self.unsettled().is_some()
    }
    pub(super) fn waits_for_prompt(&self) -> Option<u64> {
        if self.follow.is_some() || self.unsettled().is_some() { return None; }
        self.next.first().map(|next| next.after).or_else(|| self.named.front().map(|(after, _)| *after)).flatten()
    }
    fn changing(&self) -> Option<String> {
        let waiting: Vec<_> = self.next.iter().filter_map(|next| next.chosen.as_deref()).collect();
        if !waiting.is_empty() { return Some(waiting.join(" · ")); }
        if let Some(follow) = &self.follow { return Some(both(&follow.model, &follow.level.title)); }
        self.unsettled()?.chosen.clone()
    }
    fn listing(&self) -> bool {
        self.canonical.as_ref().is_some_and(|snapshot| snapshot.parts.catalog.source == "runtime_model_catalog_reading")
    }
    fn names_no_list(&self) -> bool {
        self.canonical.as_ref().is_some_and(|snapshot| snapshot.parts.catalog.source == "runtime_model_catalog_none")
    }
    fn names_levels(&self) -> bool {
        self.canonical.as_ref().is_some_and(|snapshot| snapshot.parts.model_levels.is_some())
    }
    fn levels_of(&self, model: &str) -> Option<Vec<canonical::ModelLevel>> {
        if let Some(known) = self.canonical.as_ref().and_then(|snapshot| snapshot.parts.model_levels.as_ref()) {
            return Some(known.get(model).cloned().unwrap_or_default());
        }
        let control = self.catalog.as_ref()?.role(Role::Reasoning)?;
        let Input::Choice { options, .. } = &control.input else { return None };
        if control.disabled.is_some() { return Some(Vec::new()); }
        Some(options.iter().filter(|option| option.disabled.is_none())
            .map(|option| canonical::ModelLevel { value: option.value.clone(), title: option.title.clone() }).collect())
    }
    fn level_hidden(&self) -> Option<String> {
        let reason = self.catalog.as_ref()?.role(Role::Reasoning)?.disabled.as_ref()?;
        Some(format!("{reason} Then open the TTY once: the program takes the new width there."))
    }
    fn level_now(&self) -> Option<Level> {
        let control = self.catalog.as_ref()?.role(Role::Reasoning).filter(|control| control.disabled.is_none())?;
        let Input::Choice { current: Some(now), .. } = &control.input else { return None };
        Some(Level { value: now.clone(), title: option_title(control, now), picked: false })
    }
    fn keeps(&self, control: &Control) -> Option<Level> {
        let next_message_only = self.canonical.as_ref().and_then(|snapshot| snapshot.descriptor(&control.id))
            .is_some_and(|descriptor| descriptor.capability.effects.iter().any(|effect|
                effect.scope == canonical::Scope::Turn && effect.role == canonical::EffectRole::Primary));
        if control.role != Role::Model || next_message_only || self.combined().is_some() { return None; }
        let saves = |id: &str| model_list::sets_default(self.canonical.as_ref(), id).is_some();
        let reasoning = self.catalog.as_ref()?.role(Role::Reasoning)?;
        if saves(&reasoning.id) && !saves(&control.id) { return None; }
        self.level_now()
    }
    fn wait_for(&mut self, next: Next) {
        let model = next.control.role == Role::Model;
        self.next.retain(|waiting| waiting.after != next.after ||
            (waiting.control.id != next.control.id && !(model && waiting.control.role == Role::Reasoning)));
        let at = self.next.iter().position(|waiting| model && waiting.after == next.after).unwrap_or(self.next.len());
        self.next.insert(at, next);
    }
    pub(super) fn leave(&mut self) -> bool {
        let waited = self.wanted.is_some() || !self.named.is_empty() || !self.next.is_empty() || self.follow.is_some();
        self.wanted = None;
        self.named.clear();
        self.next.clear();
        self.follow = None;
        self.catalog = None;
        self.canonical = None;
        self.modal = None;
        self.origin = None;
        waited
    }
    pub(super) fn unobserved(&mut self) { self.canonical = None; }
    pub(super) fn settle_overdue(&mut self, now: Instant) -> bool {
        let asks = self.asks();
        let mut overdue = false;
        for pending in self.pending.values_mut() {
            if asks { pending.at = now; }
            else if !pending.given_up && now.saturating_duration_since(pending.at) >= Duration::from_secs(30) {
                pending.given_up = true;
                pending.unknown = true;
                overdue = true;
            }
        }
        overdue
    }
    pub(super) fn declines(&self, request: &str, option: usize) -> bool {
        self.canonical.as_ref().and_then(|snapshot| snapshot.known_request(request)).and_then(|request| request.options.get(option))
            .is_some_and(|option| option.decision == Some(canonical_core::interaction::Decision::Rejected))
    }
    pub(super) fn declined(&mut self) {
        for pending in self.pending.values_mut() { pending.declined = true; }
    }
    pub(super) fn list_parked(&mut self, catalog: Result<Option<Catalog>, String>) {
        self.asked = None;
        if let Ok(Some(catalog)) = catalog { self.catalog = Some(catalog); }
    }
    pub(super) fn read_parked(&mut self, selector: &str, snapshot: Snapshot) {
        if !selector.is_empty() && !snapshot.binding.native_session_id.as_deref().is_some_and(|native| canonical::selected_selector_matches_native(
            selector, &format!("{}/{}:{native}", snapshot.binding.provider, snapshot.binding.flavor))) { return; }
        if let Some(catalog) = snapshot.known_catalog() { self.catalog = Some(catalog.clone()); }
        self.canonical = Some(snapshot);
    }
    fn resolved(&mut self, operation_id: &str) {
        self.originals.remove(operation_id);
        if !self.resolved.iter().any(|id| id == operation_id) {
            if self.resolved.len() >= 256 { self.resolved.pop_front(); }
            self.resolved.push_back(operation_id.into());
        }
    }
    fn bound_history(&mut self) {
        self.history.retain(|id| self.originals.get(id).is_some_and(|original| original.request_resolution.is_some()));
        for id in self.originals.iter().filter(|(_, original)| original.request_resolution.is_some()).map(|(id, _)| id) {
            if !self.history.contains(id) { self.history.push_back(id.clone()); }
        }
        while self.history.len() > 64 {
            if let Some(id) = self.history.pop_front() { self.originals.remove(&id); }
        }
    }
    pub(super) fn reviewed_cancel(&self) -> Option<ReviewedCancel> {
        let snapshot = self.canonical.as_ref()?;
        let capability = snapshot.capability(canonical::ActionId::Cancel)?;
        let turn = snapshot.parts.activity.value.as_ref().filter(|_| snapshot.parts.activity.ready())
            .and_then(|activity| activity.turn.clone())
            .filter(|_| capability.cancel_targets.contains(&canonical::CancelTargetKind::Turn));
        let target = match turn {
            Some(handle) => canonical::CancelTarget::Turn { handle },
            None if capability.cancel_targets.contains(&canonical::CancelTargetKind::Session) =>
                canonical::CancelTarget::Session { handle: snapshot.binding.native_session_id.clone()? },
            None => return None,
        };
        Some(ReviewedCancel { target, options_revision: capability.descriptor_revision.clone() })
    }
    pub(super) fn has_originals(&self) -> bool { !self.originals.is_empty() }
    pub(super) fn read_again(&mut self) {
        if self.asked.is_none() { self.refresh = None; }
    }

    pub(super) fn reset_observation(&mut self) {
        if self.sdk.seen() {
            self.retire_sdk_observation();
            self.asked = None;
            return;
        }
        let originals = std::mem::take(&mut self.originals);
        let history = std::mem::take(&mut self.history);
        let resolved = std::mem::take(&mut self.resolved);
        let pending = std::mem::take(&mut self.pending);
        let next = std::mem::take(&mut self.next);
        let follow = self.follow.take();
        let wanted = self.wanted.take();
        let named = std::mem::take(&mut self.named);
        *self = Self { originals, history, resolved, pending, next, follow, wanted, named, ..Self::default() };
    }
    pub(super) fn named_first(&mut self) {
        if self.sdk.seen() { return self.reset_observation(); }
        let (canonical, catalog) = (self.canonical.take(), self.catalog.take());
        let (modal, origin, settings) = (self.modal.take(), self.origin.take(), self.settings.take());
        self.reset_observation();
        *self = Self { canonical, catalog, modal, origin, settings, ..std::mem::take(self) };
    }
    pub(super) fn retire_sdk_observation(&mut self) -> bool {
        if !self.sdk.seen() { return false; }
        self.sdk.retire();
        let overlay = self.modal.take().is_some();
        self.catalog = None;
        self.canonical = None;
        self.settings = None;
        self.origin = None;
        self.refresh = None;
        self.unavailable = Some("SDK control binding is unavailable; refresh this session's controls".into());
        for pending in self.pending.values_mut() { pending.unknown = true; }
        overlay
    }
    pub(super) fn canonical(&self) -> bool { self.canonical.is_some() }
    pub(super) fn typed(&self) -> bool {
        self.canonical.as_ref().is_some_and(|snapshot| snapshot.binding.mode == canonical::BindingMode::PtyOnly)
    }
    pub(super) fn typed_by_hand(&mut self) {
        if self.refresh.is_some() { self.refresh = Some(Instant::now() + LOOK_AFTER_TYPING); }
    }
    pub(super) fn fallback(&mut self) {
        self.automatic_closed = false;
        self.automatic = self.canonical.as_ref().map(|snapshot| {
            let local = snapshot.parts.input.value.as_ref().is_some_and(|input|
                input.observation.state == canonical_core::terminal::InputState::Unrecognized
                    || matches!(input.observation.native_kind, Some(canonical_core::terminal::NativeKind::Authentication
                        | canonical_core::terminal::NativeKind::Update | canonical_core::terminal::NativeKind::Picker
                        | canonical_core::terminal::NativeKind::Draft)));
            (snapshot.binding.reference.clone(), (!local).then(|| attention(snapshot, &self.unsupported_requests))
                .flatten().map(|pending| pending.instance_id.clone()))
        });
    }
    pub(super) fn awaiting(&self) -> bool {
        self.asked.is_some() || self.wanted.is_some() || self.settling()
    }
    pub(super) fn has_overlay(&self) -> bool { self.modal.is_some() }
    fn combined(&self) -> Option<&Control> {
        let snapshot = self.canonical.as_ref()?;
        snapshot.parts.catalog.value.as_ref()?.controls.iter().find(|control| native_settings::advertised(snapshot, &control.id))
    }
    fn models(&self) -> Vec<(Invocation, bool)> {
        if let (Some(control), Some(snapshot)) = (self.combined(), self.canonical.as_ref()) {
            return native_settings::Form::open(snapshot, control).map(|form| form.profile_choices()).unwrap_or_default().into_iter()
                .map(|(invocation, _, current)| (invocation, current)).collect();
        }
        let Some(control) = self.catalog.as_ref().and_then(|catalog| catalog.role(Role::Model)) else { return Vec::new() };
        let Input::Choice { options, current, .. } = &control.input else { return Vec::new() };
        options.iter().filter(|option| option.disabled.is_none())
            .map(|option| (control.invocation(option.value.clone()), current.as_ref() == Some(&option.value))).collect()
    }
    fn current(&self, role: Role) -> Option<String> {
        let control = self.catalog.as_ref().filter(|_| self.unavailable.is_none())?.role(role)?;
        let Input::Choice { current: Some(current), options, .. } = &control.input else { return None; };
        Some(options.iter().find(|option| &option.value == current).map_or(current, |option| &option.title).clone())
    }
    pub(super) fn settings_now(&self) -> Option<(String, Option<String>)> {
        let told = self.canonical.as_ref().and_then(|snapshot| snapshot.parts.current_settings.as_ref())
            .filter(|told| told.model.ready());
        let Some((model, told)) = told.and_then(|told| Some((told.model.value.as_ref()?, told))) else {
            return Some((self.current(Role::Model)?, self.current(Role::Reasoning)));
        };
        let effort = told.reasoning.value.as_ref().filter(|_| told.reasoning.ready())
            .map(|effort| effort.label.clone().unwrap_or_else(|| self.catalog.as_ref().and_then(|catalog| catalog.role(Role::Reasoning))
                .map_or_else(|| effort.value.clone(), |control| option_title(control, &effort.value))));
        Some((model.label.clone(), effort))
    }
    fn help(&self, control: &Control) -> String {
        let mut help = control.description.clone();
        if self.sdk.seen() && control.role == Role::Model {
            help.push_str("\nSession model setting. Assistant execution metadata is reported separately.");
        }
        if let Some(descriptor) = self.canonical.as_ref().and_then(|snapshot| snapshot.descriptor(&control.id)) {
            for effect in &descriptor.capability.effects {
                if !effect.description.is_empty() {
                    if !help.is_empty() { help.push('\n'); }
                    help.push_str(&effect.description);
                }
            }
            if descriptor.capability.availability != Availability::Supported {
                if !help.is_empty() { help.push('\n'); }
                help.push_str(&descriptor.capability.reason);
            }
        }
        help
    }
}

fn open_token(id: &str) -> String { format!("{OPEN}{}", serde_json::to_string(id).expect("string encoding")) }
fn invoke_token(invocation: &Invocation) -> String {
    format!("{INVOKE}{}", serde_json::to_string(invocation).expect("invocation encoding"))
}
fn option_title(control: &Control, argument: &str) -> String {
    let Input::Choice { options, .. } = &control.input else { return argument.to_owned() };
    options.iter().find(|option| option.value == argument).map_or(argument, |option| &option.title).to_owned()
}
fn chosen(control: &Control, argument: &str) -> Option<String> {
    let Input::Choice { .. } = &control.input else { return None };
    Some(format!("{}: {}", control.title, option_title(control, argument)))
}
fn both(model: &str, effort: &str) -> String { format!("Model: {model} · Effort: {effort}") }
fn named<'a>(options: &'a [canonical_core::controls::Choice], wanted: &'a str) -> &'a str {
    let mut titled = options.iter().filter(|option| option.title.eq_ignore_ascii_case(wanted));
    options.iter().find(|option| option.value == wanted).or_else(|| titled.next().filter(|_| titled.next().is_none()))
        .map_or(wanted, |option| &option.value)
}
fn setting_role(name: &str) -> Option<Role> {
    match name {
        "model" => Some(Role::Model),
        "effort" | "reasoning" | "thinking" => Some(Role::Reasoning),
        _ => None,
    }
}
fn control_named<'a>(catalog: &'a Catalog, name: &str) -> Option<&'a Control> {
    catalog.named(name).or_else(|| setting_role(name).and_then(|role| catalog.role(role)))
}
fn named_control(catalog: &Catalog, line: &str) -> Option<(Control, Invocation)> {
    let (name, argument) = line.trim().strip_prefix('/')?.split_once(char::is_whitespace)?;
    let control = control_named(catalog, name)?.clone();
    let invocation = match &control.input {
        Input::Choice { options, .. } => control.invocation(named(options, argument.trim())),
        _ => control.invocation(argument),
    };
    Some((control, invocation))
}
impl super::bound_controller::Bound {
    pub(super) fn settle_parked(&mut self, id: u64, selector: &str, result: Result<Receipt, ChatCommandFailure>) -> Option<String> {
        let mut pending = self.commands.native.pending.remove(&id).filter(|pending| pending.selector == selector)?;
        let failed = match pending.explained(result) {
            Err(ChatCommandFailure::Unconfirmed(_)) => { pending.unknown = true; self.commands.native.pending.insert(id, pending); return None; },
            Ok(receipt) => {
                let failed = (receipt.status != Status::Success).then(|| receipt.text.clone());
                if failed.is_none() { self.level_follows(&mut pending); }
                self.commands.native.last = Some((pending.title, receipt));
                failed
            },
            Err(ChatCommandFailure::Refused(reason)) => Some(reason),
        };
        failed.filter(|_| !pending.declined && !matches!(pending.role, Role::Command | Role::Fork))
    }

    fn level_follows(&mut self, pending: &mut Pending) -> bool {
        let state = &mut self.commands.native;
        for control in state.catalog.iter_mut().flat_map(|catalog| &mut catalog.controls) {
            let Input::Choice { current, .. } = &mut control.input else { continue };
            if control.id == pending.invocation.control_id { *current = Some(pending.invocation.argument.clone()); }
            else if pending.role == Role::Model && control.role == Role::Reasoning { *current = None; }
        }
        let Some(level) = pending.level.take().filter(|_| !pending.declined) else { return false };
        if let Some(model) = state.next.iter_mut().find(|next| next.control.role == Role::Model) {
            model.level.get_or_insert(level);
            return false;
        }
        if state.next.iter().any(|next| next.control.role == Role::Reasoning) { return false; }
        let model = state.catalog.as_ref().and_then(|catalog| catalog.control(&pending.invocation.control_id))
            .map_or_else(|| pending.invocation.argument.clone(), |control| option_title(control, &pending.invocation.argument));
        let default = model_list::sets_default(state.canonical.as_ref(), &pending.invocation.control_id)
            .map(|default| format!(" · {default}")).unwrap_or_default();
        let now = Instant::now();
        state.asked = None;
        state.follow = Some(Follow { model, level, default, until: now + LEVEL_WITHIN });
        if let Some(id) = self.commands.next.checked_add(1).filter(|id| matches!(self.chat.controls(*id), Ok(true))) {
            self.commands.next = id;
            self.commands.native.asked = Some((id, now));
        }
        true
    }

    fn send_level(&mut self) -> Option<Result<String, (String, Option<Draft>)>> {
        let state = &mut self.commands.native;
        if state.asked.is_some() && state.follow.as_ref().is_some_and(|follow| Instant::now() < follow.until) { return None; }
        let Follow { model, level, default, .. } = state.follow.take()?;
        let said = both(&model, &level.title);
        let control = state.catalog.as_ref().and_then(|catalog| catalog.role(Role::Reasoning)).cloned();
        let offered = control.as_ref().is_some_and(|control| control.disabled.is_none() && matches!(&control.input, Input::Choice { options, .. }
            if options.iter().any(|option| option.value == level.value && option.disabled.is_none())));
        let Some(control) = control.filter(|_| offered) else {
            if !level.picked { return Some(Ok(format!("Model: {model} · it does not offer effort {}{default}", level.title))); }
            let why = state.level_hidden().unwrap_or_else(|| format!("It does not offer effort {}; Shift+Tab shows its efforts", level.title));
            return Some(Err((format!("{model} is set. {why}"), None)));
        };
        if matches!(&control.input, Input::Choice { current: Some(now), .. } if *now == level.value) { return Some(Ok(format!("{said}{default}"))); }
        let invocation = control.invocation(level.value);
        Some(self.dispatch_control(Next { control, invocation, chosen: Some(said.clone()), origin: None, after: None, level: None, model: Some(model) })
            .map(|()| format!("{said}…")))
    }

    fn dispatch_control(&mut self, next: Next) -> Result<(), (String, Option<Draft>)> {
        let Next { control, invocation, chosen, origin, level, model, .. } = next;
        let level = level.or_else(|| self.commands.native.keeps(&control));
        let Some(id) = self.commands.next.checked_add(1) else {
            return Err(("Control sequence exhausted; reopen this Chat".into(), origin));
        };
        let sent = match self.commands.native.sdk.current().cloned() {
            Some(association) => self.chat.sdk_control(id, association, invocation.clone()),
            None => self.chat.control(id, invocation.clone()),
        };
        if let Err(reason) = sent { return Err((reason, origin)); }
        let selection = self.session.clone();
        let selector = self.link.as_ref().and_then(|link| link.control_selector()).map_or_else(|| selection.selector(), str::to_owned);
        self.commands.next = id;
        self.commands.native.pending.insert(id, Pending { id, invocation, title: control.title, chosen, role: control.role,
            origin, at: Instant::now(), unknown: false, given_up: false, declined: false, selection, selector, level, model });
        Ok(())
    }

    pub(super) fn send_named_controls(&mut self, now: Instant) -> Vec<(String, Option<Draft>)> {
        let linked = match &self.link {
            Some(link) if link.has_controls() => true,
            Some(link) if link.state != "awaiting" => false,
            _ => return Vec::new(),
        };
        let state = &mut self.commands.native;
        let (listing, none) = (state.listing(), state.names_no_list());
        let Some((_, first)) = state.named.front_mut() else { return Vec::new() };
        let since = *state.since.get_or_insert(now);
        let overdue = none || !listing && now >= *first.until.get_or_insert((since + LIST_WITHIN).max(now + LIST_AGAIN));
        if linked && state.catalog.is_none() && !overdue && state.supported != Some(false) { return Vec::new(); }
        let mut others = Vec::new();
        for (after, Wanted { ask, origin, .. }) in std::mem::take(&mut state.named) {
            let Ask::Line(line) = ask else { continue };
            match state.catalog.as_ref().and_then(|catalog| named_control(catalog, &line)) {
                Some((control, invocation)) => {
                    let chosen = chosen(&control, &invocation.argument);
                    state.wait_for(Next { control, invocation, chosen, origin, after, level: None, model: None });
                },
                None => others.push((line, origin)),
            }
        }
        others
    }

    pub(super) fn send_next_control(&mut self) -> Option<Result<String, (String, Option<Draft>)>> {
        if !self.link.as_ref().is_some_and(|link| link.has_controls()) { return None; }
        if self.commands.native.follow.is_some() { return self.send_level(); }
        let state = &self.commands.native;
        let next = state.next.first()?;
        if state.unsettled().is_some() || next.after.is_some() && (self.submitted.is_some() || self.prompts_before_change() > 0) {
            return None;
        }
        let next = self.commands.native.next.remove(0);
        let said = next.chosen.clone().unwrap_or_else(|| next.control.title.clone());
        Some(self.dispatch_control(next).map(|()| format!("{said}…")))
    }
}
fn info_overlay(title: &str, text: &str) -> Overlay {
    let source: std::sync::Arc<str> = format!("# {title}\n\n{text}").into();
    Overlay::detail_history(source.clone(), vec![source])
}
fn phase_label(phase: canonical::Phase) -> &'static str {
    match phase { canonical::Phase::Prepared => "Prepared", canonical::Phase::Dispatched => "Sent; awaiting result",
        canonical::Phase::Settled => "Result received", canonical::Phase::Indeterminate => "Outcome unconfirmed" }
}
fn evidence_label(evidence: canonical::Evidence) -> &'static str {
    match evidence { canonical::Evidence::None => "No native acknowledgement",
        canonical::Evidence::TransportWritten => "Sent; native acceptance unconfirmed",
        canonical::Evidence::NativeAccepted => "Accepted by native owner",
        canonical::Evidence::EffectConfirmed => "Native effect confirmed" }
}
fn discovery_error(reason: &str) -> &str {
    if reason.trim().is_empty() { "Runtime control discovery failed." } else { reason }
}
fn show_discovery_error(transcript: &mut crate::paint::Transcript, reason: &str) {
    let reason = discovery_error(reason);
    transcript.show_error(reason);
    transcript.show_status(reason);
}
fn show_control_error(transcript: &mut crate::paint::Transcript, reason: &str) {
    transcript.show_error(reason);
    transcript.show_status(reason.lines().next().unwrap_or(reason));
}
fn item(control: &Control, state: &State) -> Item {
    let current = match &control.input {
        Input::Choice { options, current: Some(current), .. } => options.iter()
            .find(|option| &option.value == current).map(|option| option.title.clone()).unwrap_or_else(|| current.clone()),
        Input::Group { controls } => format!("{} items", controls.len()),
        _ => String::new(),
    };
    Item { value: open_token(&control.id), label: control.title.clone(),
        description: control.disabled.clone().unwrap_or(current), help: state.help(control),
        search: format!("{} {} {}", control.title, control.description, control.aliases.join(" ")), ..Default::default() }
}

impl UiLoop {
    pub(super) fn native_control_overlay_closed(&mut self) {
        if let Some(bound) = self.bound.as_mut() {
            bound.commands.native.modal = None;
            bound.commands.native.origin = None;
            bound.commands.native.settings = None;
            bound.commands.native.wanted = None;
        }
    }
    pub(super) fn on_control_operations(&mut self, selector: &str, operations: Vec<crate::terminal_source::RetainedControlOperation>) {
        let Some(bound) = self.bound.as_mut().filter(|bound|
            bound.link.as_ref().and_then(|link| link.selector.as_deref()) == Some(selector)
                || bound.session.selector() == selector) else { return };
        if bound.commands.selector.is_none() { bound.commands.selector = Some(selector.into()); }
        let state = &mut bound.commands.native;
        if operations.iter().any(|operation| operation.detail.chars().any(|c| c.is_control() && c != '\n')) { return; }
        let incoming: BTreeMap<_, _> = operations.into_iter().filter(|operation| !state.resolved.contains(&operation.id))
            .map(|operation| (operation.id.clone(), operation)).collect();
        for (id, operation) in incoming {
            if state.originals.get(&id).is_some_and(|old| old.request_resolution.is_some() && operation.request_resolution.is_none()) { continue; }
            state.originals.insert(id, operation);
        }
        state.bound_history();
        self.refresh_palette(); self.dirty = true;
    }

    pub(super) fn on_control_operation(&mut self, selector: &str, id: &str,
        result: Result<canonical::OperationReceipt, ChatCommandFailure>) {
        let Some(bound) = self.bound.as_mut().filter(|bound|
            (bound.link.as_ref().and_then(|link| link.selector.as_deref()) == Some(selector)
                || bound.session.selector() == selector)
            && (bound.commands.native.originals.contains_key(id) || bound.interactions.has_original(id))) else { return };
        match result {
            Ok(receipt) => {
                if let Some(resolution) = &receipt.request_resolution {
                    let state = &mut bound.commands.native;
                    let exact = state.automatic.as_ref().is_some_and(|(binding, instance)|
                        instance.as_deref() == Some(resolution.instance_id.as_str())
                            && (binding == &receipt.binding || state.canonical.as_ref().and_then(|snapshot| snapshot.known_request(&resolution.instance_id))
                                .and_then(|request| request.response_reservation.as_ref()).is_some_and(|reservation|
                                    reservation.operation_id == receipt.operation_id && reservation.binding == receipt.binding)));
                    if exact { state.automatic_closed = true; }
                    state.originals.entry(id.into()).or_insert_with(|| crate::terminal_source::RetainedControlOperation {
                        id: id.into(), phase: receipt.phase, detail: "Question closed; original winning response remains unknown".into(),
                        request_resolution: receipt.request_resolution.clone(),
                    });
                }
                bound.interactions.original_receipt(&receipt);
                let mut text = format!("{}\n\nOriginal operation: {}\nOriginal binding: {} @ {}\nView session: {selector}\n{}\n{}\nEffect: {:?}",
                    receipt.detail, receipt.operation_id, receipt.binding.id, receipt.binding.epoch.get(),
                    phase_label(receipt.phase), evidence_label(receipt.evidence), receipt.effect_status);
                if let Some(resolution) = &receipt.request_resolution {
                    text.push_str(&format!("\nNative question {}: closed\nWinning response: unknown", resolution.instance_id));
                }
                for effect in &receipt.effects { text.push_str(&format!("\n{}: {:?} · {}", effect.id, effect.status, effect.detail)); }
                if receipt.request_resolution.is_none() && receipt.phase == canonical::Phase::Settled
                    && (receipt.outcome == Some(canonical::Outcome::Refused)
                        || (receipt.outcome == Some(canonical::Outcome::Failed) && receipt.effect_status == canonical::EffectStatus::Rejected
                            && receipt.effects.iter().all(|effect| effect.status == canonical::EffectStatus::Rejected))
                        || (receipt.outcome == Some(canonical::Outcome::Succeeded) && receipt.evidence >= canonical::Evidence::NativeAccepted)) {
                    bound.commands.native.resolved(id);
                }
                else if let Some(original) = bound.commands.native.originals.get_mut(id) {
                    original.phase = receipt.phase;
                    if receipt.request_resolution.is_some() { original.request_resolution.clone_from(&receipt.request_resolution); }
                    original.detail = if receipt.request_resolution.is_some() { "Question closed; the original winning response remains unknown".into() }
                        else { "The original native result remains unconfirmed".into() };
                }
                if receipt.phase == canonical::Phase::Settled && receipt.outcome == Some(canonical::Outcome::Succeeded)
                    && receipt.evidence >= canonical::Evidence::NativeAccepted && !receipt.related_sessions.is_empty() {
                    let related: Vec<_> = receipt.related_sessions.iter().filter(|related|
                        related.relation == canonical::SessionRelation::Fork
                            && canonical::selected_selector_matches_native(selector, &related.source_selector)
                            && crate::sidebar::SessionId::from_selector(&related.selector).is_some()).cloned().collect();
                    if related.is_empty() { self.overlay = Some(info_overlay("Original operation result", &text)); }
                    else {
                        let items = related.iter().map(|related| Item {
                            value: format!("{ORIGINAL_RELATED}{}", serde_json::to_string(&(id, &related.selector)).expect("related result encoding")),
                            label: "Open forked session".into(), description: related.selector.clone(), help: text.clone(), ..Default::default()
                        }).collect();
                        bound.commands.native.original_related = Some((id.into(), related));
                        self.overlay = Some(Overlay::value_menu("Original fork result", items));
                    }
                } else { self.overlay = Some(info_overlay("Original operation result", &text)); }
            },
            Err(failure) => {
                let message = match failure { ChatCommandFailure::Refused(reason) | ChatCommandFailure::Unconfirmed(reason) => reason };
                bound.interactions.original_failed(id, &message);
                show_control_error(&mut self.transcript,&format!("{message}; the original reference is kept, and no input was retried"));
            },
        }
        bound.commands.native.bound_history();
        self.dirty = true;
    }

    pub(super) fn on_control_operation_resolved(&mut self, selector: &str, operation_id: &str) {
        let Some(bound) = self.bound.as_mut() else { return };
        if !(bound.commands.native.originals.contains_key(operation_id)
            || bound.session.selector() == selector
            || bound.link.as_ref().and_then(|link| link.selector.as_deref()) == Some(selector)) {
            return;
        }
        bound.commands.native.resolved(operation_id);
        self.dirty = true;
    }

    pub(super) fn on_cancellation(&mut self, selector: &str, operation_id: Option<&str>,
        result: Result<canonical::OperationReceipt, ChatCommandFailure>) {
        let Some(bound) = self.bound.as_mut().filter(|bound|
            bound.link.as_ref().and_then(|link| link.selector.as_deref()) == Some(selector)) else { return };
        let (phase, message) = match result {
            Ok(receipt) if bound.commands.native.canonical.as_ref().is_some_and(|snapshot| snapshot.binding.reference != receipt.binding) => {
                let phase = receipt.phase;
                if phase == canonical::Phase::Settled && receipt.outcome == Some(canonical::Outcome::Succeeded)
                    && receipt.evidence >= canonical::Evidence::NativeAccepted {
                    bound.commands.native.resolved(&receipt.operation_id);
                    self.transcript.show_status("Original source cancellation result received");
                    self.dirty = true;
                    return;
                }
                (phase, format!("Original source cancellation · {}", receipt.detail))
            },
            Ok(receipt) => match (receipt.phase, receipt.outcome, receipt.evidence, receipt.effect_status) {
                (canonical::Phase::Settled, Some(canonical::Outcome::Succeeded), canonical::Evidence::EffectConfirmed,
                    canonical::EffectStatus::Confirmed) => {
                    bound.commands.native.resolved(&receipt.operation_id);
                    self.transcript.show_status("Stopped");
                    self.dirty = true;
                    return;
                },
                (canonical::Phase::Settled, Some(canonical::Outcome::Succeeded), evidence, _) if evidence >= canonical::Evidence::NativeAccepted => {
                    self.transcript.show_status("Cancellation accepted · waiting for native stop");
                    self.dirty = true;
                    return;
                },
                (canonical::Phase::Settled, Some(canonical::Outcome::Refused), _, _)
                | (canonical::Phase::Settled, Some(canonical::Outcome::Failed), _, canonical::EffectStatus::Rejected)
                    if receipt.effects.iter().all(|effect| effect.status == canonical::EffectStatus::Rejected) => {
                    bound.commands.native.resolved(&receipt.operation_id);
                    show_control_error(&mut self.transcript, &receipt.detail);
                    self.dirty = true;
                    return;
                },
                (phase, _, evidence, _) if evidence >= canonical::Evidence::TransportWritten =>
                    (phase, format!("Cancellation sent; stop unconfirmed · {}", receipt.detail)),
                (phase, _, _, _) => (phase, format!("Cancellation unconfirmed · {}", receipt.detail)),
            },
            Err(ChatCommandFailure::Refused(reason)) => {
                show_control_error(&mut self.transcript, &reason);
                self.dirty = true;
                return;
            },
            Err(ChatCommandFailure::Unconfirmed(reason)) =>
                (canonical::Phase::Indeterminate, format!("Cancellation unconfirmed · {reason}")),
        };
        if let Some(id) = operation_id {
            let originals = &mut bound.commands.native.originals;
            originals.insert(id.into(), crate::terminal_source::RetainedControlOperation {
                id: id.into(), phase, detail: message.clone(), request_resolution: None,
            });
            show_control_error(&mut self.transcript, &format!("{message}; /control-status queries the original result"));
        } else {
            show_control_error(&mut self.transcript, &message);
        }
        self.refresh_palette();
        self.dirty = true;
    }

    fn original_controls_panel(&mut self) {
        let Some(bound) = self.bound.as_ref() else { return };
        let items = bound.commands.native.originals.values().map(|operation| Item {
            value: format!("{OPERATION}{}", serde_json::to_string(&operation.id).expect("operation encoding")),
            label: operation.id.clone(), description: if operation.request_resolution.is_some() { "Question closed; winning response unknown · query original receipt".into() }
                else { format!("{} · query original receipt", phase_label(operation.phase)) },
            help: operation.detail.clone(), ..Default::default()
        }).collect();
        self.overlay = Some(Overlay::value_menu("Retained original operations", items));
        self.palette = None; self.dirty = true;
    }
    pub(super) fn on_session_control_coverage(&mut self, selector: &str, snapshot: Snapshot, unsupported_requests: Vec<String>) {
        if self.bound.as_ref().is_some_and(|bound| bound.commands.native.sdk.seen()) { return; }
        if !selector.is_empty() && !snapshot.binding.native_session_id.as_deref().is_some_and(|native| canonical::selected_selector_matches_native(
            selector, &format!("{}/{}:{native}", snapshot.binding.provider, snapshot.binding.flavor))) { return; }
        if !self.bound.as_ref().is_some_and(|bound| !bound.stored
            && bound.link.as_ref().and_then(|link| link.control_selector()) == Some(selector)) { return; }
        if !selector.is_empty() && snapshot.parts.catalog.value.as_ref().is_some_and(|catalog|
            !canonical::selected_selector_matches_native(selector, &catalog.selector)) { return; }
        self.apply_session_control_coverage(selector, snapshot, unsupported_requests, false);
    }

    fn apply_session_control_coverage(&mut self, selector: &str, snapshot: Snapshot,
        unsupported_requests: Vec<String>, sdk: bool) {
        let Some(bound) = self.bound.as_mut().filter(|bound| !bound.stored
            && bound.link.as_ref().and_then(|link| link.control_selector()) == Some(selector)) else { return; };
        let typed_here = bound.typed_here(snapshot.parts.input.value.as_ref().and_then(|input| input.observation.native_kind));
        let state = &mut bound.commands.native;
        let moved = state.canonical.as_ref().is_some_and(|old| old.binding.provider != snapshot.binding.provider
            || old.binding.native_session_id.is_some() && old.binding.native_session_id != snapshot.binding.native_session_id);
        if moved {
            let owned_overlay = state.modal.is_some();
            state.modal = None;
            state.origin = None;
            state.catalog = None;
            if owned_overlay { self.overlay = None; }
        }
        state.canonical = Some(snapshot);
        state.unsupported_requests = unsupported_requests;
        if sdk {
            let snapshot = state.canonical.as_ref().expect("validated SDK coverage");
            if let Some(catalog) = snapshot.known_catalog() { state.catalog = Some(catalog.clone()); }
            state.supported = Some(true);
            state.unavailable = state.catalog.is_none().then(||
                "This SDK runtime does not currently provide a control catalog".into());
            self.refresh_palette();
            self.refresh_model_list();
            self.answer_wanted();
            self.dirty = true;
            return;
        }
        let snapshot = state.canonical.as_ref().expect("stored validated snapshot");
        let listed = snapshot.known_catalog().cloned();
        let news = listed.is_some() && listed != state.catalog;
        if listed.is_some() {
            state.catalog = listed;
            state.supported = Some(true);
            state.unavailable = None;
        }
        if state.automatic.is_none() && bound.handoff.automatic() && self.native.is_some()
            && !self.explicit_tty.contains(&bound.session.selector()) && self.auto_chat {
            state.automatic = state.canonical.as_ref().map(|snapshot| (snapshot.binding.reference.clone(), None));
            state.automatic_closed = false;
        }
        let snapshot = state.canonical.as_ref().expect("stored validated snapshot");
        bound.interactions.observe_binding(&snapshot.binding.reference);
        if let Some(pending) = snapshot.known_pending() {
            bound.interactions.canonical_pending(pending, snapshot.parts.pending.complete);
            for request in pending {
                    if let Some(reservation) = &request.response_reservation {
                        if state.resolved.contains(&reservation.operation_id) { continue; }
                        state.originals.entry(reservation.operation_id.clone()).or_insert_with(|| crate::terminal_source::RetainedControlOperation {
                            id: reservation.operation_id.clone(), phase: canonical::Phase::Indeterminate,
                            detail: "A response to this request already has a reserved original operation".into(),
                            request_resolution: None,
                        });
                    }
            }
        }
        if bound.link.as_ref().is_some_and(|link| link.state == crate::terminal_source::LINK_RECORDED_HISTORY) {
            state.automatic = None; state.automatic_closed = false;
            bound.handoff.manual();
            self.dirty = true;
            return;
        }
        let request_closed = state.automatic.as_ref().is_some_and(|(_, request)| match request {
            Some(instance) => state.automatic_closed || (snapshot.parts.pending.ready() && snapshot.parts.pending.value.as_ref()
                .is_some_and(|requests| requests.iter().all(|request| &request.instance_id != instance))),
            None => snapshot.parts.input.ready(),
        });
        let local = canonical::LocalViewState {
            current: if self.native.is_some() { canonical::View::Terminal } else { canonical::View::Chat },
            manual: self.explicit_tty.contains(&bound.session.selector()) || !self.auto_chat,
            automatic_binding: state.automatic.as_ref().map(|(binding, _)| binding.clone()),
            request_closed, draft: !self.input.is_empty() || typed_here,
            selection: self.select.bounds().is_some(),
            ime: false, explicit: false, grant: false,
        };
        let ui = canonical::UiCapabilities { shapes: vec![canonical::Shape::Approval, canonical::Shape::Questions],
            command_palette: true, unsupported_requests: state.unsupported_requests.clone() };
        let context = snapshot.presentation_context(&canonical::PresentationIntent::Observe, &ui, &local);
        let resolution = canonical::resolve_presentation(&context);
        if self.native.is_none() && context.frame == canonical::FrameState::Prompt {
            let _ = bound.handoff.observe(canonical_core::terminal::InputState::Prompt, false);
        }
        if self.native.is_some() && context.native && !typed_here {
            let _ = bound.handoff.observe(canonical_core::terminal::InputState::Native, true);
        }
        let next = match resolution.view {
            canonical::View::Terminal if self.native.is_none() => {
                let next = bound.handoff.observe(canonical_core::terminal::InputState::Native, false);
                if next.is_some() { state.fallback(); }
                next
            },
            canonical::View::Chat if self.native.is_some() && !local.manual => {
                let next = bound.handoff.observe(canonical_core::terminal::InputState::Prompt, true);
                if next.is_some() { state.automatic = None; state.automatic_closed = false; }
                next
            },
            _ => None,
        };
        match next {
            Some(canonical_core::terminal::Presentation::Terminal) => self.open_bound_tty(),
            Some(canonical_core::terminal::Presentation::Chat) => { self.close_native(); self.request_bound_window(); },
            _ => {},
        }
        if resolution.view == canonical::View::Unavailable {
            self.transcript.show_status("This request needs a native interface; this session has no connected terminal route");
        } else if resolution.view == canonical::View::External {
            self.transcript.show_status("Continue this request through its external authentication route");
        }
        if news { self.refresh_palette(); }
        self.refresh_model_list();
        self.answer_wanted();
        self.dirty = true;
    }
    pub(super) fn on_sdk_session_control(&mut self, association: ControlAssociation,
        snapshot: Snapshot, unsupported_requests: Vec<String>) {
        if snapshot.parts.catalog.value.as_ref().is_some_and(|catalog| catalog.selector != association.native_selector) {
            return;
        }
        let Some(bound) = self.bound.as_mut().filter(|bound|
            bound.sdk_link_matches(&association.logical_selector)) else { return; };
        if bound.commands.native.sdk.candidate(&association).is_err() { return; }
        let moved = bound.commands.native.sdk.current().is_some_and(|old|
            old.logical_selector != association.logical_selector || old.native_selector != association.native_selector);
        let close = moved && bound.commands.native.retire_sdk_observation();
        bound.commands.native.sdk.install(association.clone());
        if bound.commands.selector.as_deref() != Some(association.logical_selector.as_str()) {
            bound.commands.catalog = None;
            bound.commands.selector = Some(association.logical_selector.clone());
        }
        if close { self.overlay = None; }
        self.apply_session_control_coverage(&association.logical_selector, snapshot, unsupported_requests, true);
    }

    pub(super) fn on_sdk_control_withdraw(&mut self, logical: &str, source: CanonicalSource) {
        let Some(bound) = self.bound.as_mut().filter(|bound| !bound.stored) else { return; };
        if !bound.commands.native.sdk.withdraw(logical, &source) { return; }
        let close = bound.commands.native.retire_sdk_observation();
        if close { self.overlay = None; }
        self.refresh_palette();
        self.dirty = true;
    }

    pub(super) fn native_controls_active(&self) -> bool {
        self.bound.as_ref().is_some_and(|bound| !bound.stored && (bound.commands.native.supported == Some(true) || bound.commands.native.sdk.seen()
            || bound.commands.native.canonical.as_ref().is_some_and(|snapshot| snapshot.parts.catalog.value.is_some())))
    }

    pub(super) fn request_native_controls(&mut self) -> bool {
        self.request_native_controls_at(Instant::now())
    }

    pub(super) fn request_native_controls_at(&mut self, now: Instant) -> bool {
        let Some(bound) = self.bound.as_mut() else { return false };
        let state = &mut bound.commands.native;
        let since = *state.since.get_or_insert(now);
        let (listing, none) = (state.listing(), state.names_no_list());
        let overdue = state.wanted.as_mut().is_some_and(|wanted| none
            || !listing && now >= *wanted.until.get_or_insert((since + LIST_WITHIN).max(now + LIST_AGAIN)));
        let listed = state.catalog.is_some();
        if overdue && !listed { self.without_list(); }
        else if listed && state.wanted.is_some() {
            self.answer_wanted();
            if overdue { self.bound.as_mut().expect("bound native controls").commands.native.wanted = None; }
        }
        let Some(bound) = self.bound.as_mut() else { return false };
        let state = &mut bound.commands.native;
        let looked = state.modal.is_some();
        if looked && !state.looked && state.asked.is_none() { state.refresh = None; }
        state.looked = looked;
        if state.supported == Some(false) && !state.sdk.seen() { return false; }
        if state.asked.is_some_and(|(_, at)| now.saturating_duration_since(at) >= Duration::from_secs(30)) {
            state.asked = None;
            state.unavailable = Some("Runtime control discovery timed out".into());
            state.refresh = Some(now + Duration::from_secs(5));
        }
        if state.asked.is_some() || state.refresh.is_some_and(|at| now < at) {
            return state.supported == Some(true) || state.sdk.seen();
        }
        let Some(id) = bound.commands.next.checked_add(1) else { return true };
        match bound.chat.controls(id) {
            Ok(true) => { bound.commands.next = id; state.supported = Some(true); state.asked = Some((id, now)); },
            Ok(false) => {
                state.supported = Some(false);
                if state.sdk.seen() {
                    state.catalog = None;
                    state.unavailable = Some("This SDK source does not currently offer canonical controls".into());
                }
                let seen = state.sdk.seen();
                self.without_list();
                return seen;
            },
            Err(reason) => {
                state.supported = Some(true); state.unavailable = Some(discovery_error(&reason).to_owned());
                state.refresh = Some(now + if state.wanted.is_some() { LIST_AGAIN } else { Duration::from_secs(5) });
            },
        }
        true
    }

    pub(super) fn send_waiting_controls(&mut self) {
        let now = Instant::now();
        if self.bound.as_mut().is_some_and(|bound| bound.commands.native.settle_overdue(now)) {
            show_control_error(&mut self.transcript, CHANGE_UNKNOWN);
            self.return_queued(CHANGE_UNKNOWN);
            self.dirty = true;
        }
        let others = self.bound.as_mut().map(|bound| bound.send_named_controls(now)).unwrap_or_default();
        for (line, origin) in others { self.provider_command(&line, origin); }
        match self.bound.as_mut().and_then(super::bound_controller::Bound::send_next_control) {
            Some(Ok(said)) => { self.transcript.show_status(&said); self.dirty = true; },
            Some(Err((reason, origin))) => {
                if let Some(draft) = origin { draft.give_back(&mut self.input); }
                show_control_error(&mut self.transcript, &reason);
                self.return_queued(&reason);
                self.dirty = true;
            },
            None => {},
        }
    }

    fn want(&mut self, ask: Ask, origin: Option<Draft>) {
        let origin = origin.map(|draft| draft.sent(&mut self.input, &mut self.history));
        let bound = self.bound.as_mut().expect("bound native controls");
        let after = bound.last_waiting_prompt();
        let state = &mut bound.commands.native;
        let title = match &ask {
            Ask::Line(line) if line.split_whitespace().nth(1).is_some() => None,
            Ask::Panel => Some("Session controls"),
            Ask::Setting(Role::Model) => Some("Model"),
            Ask::Line(line) if setting_role(line.trim_start_matches('/')) == Some(Role::Model) => Some("Model"),
            _ => Some("Effort"),
        };
        if title.is_some() {
            let until = state.wanted.take().and_then(|wanted| wanted.until);
            state.wanted = Some(Wanted { ask, origin, until });
        } else { state.named.push_back((after, Wanted { ask, origin, until: None })); }
        if state.supported == Some(false) { state.supported = None; }
        if state.asked.is_none() { state.refresh = None; }
        self.transcript.show_status("Reading this runtime's controls…");
        if let Some(title) = title { self.show_waiting_list(title); }
        self.palette = None;
        self.dirty = true;
        self.request_bound_commands();
    }

    fn answer_wanted(&mut self) {
        if self.overlay.as_ref().is_some_and(|overlay| !overlay.in_scope(MODEL_LIST)) || self.native.is_some() { return; }
        let Some(wanted) = self.bound.as_mut().filter(|bound| bound.commands.native.catalog.is_some())
            .and_then(|bound| bound.commands.native.wanted.take()) else { return };
        self.transcript.show_status("Runtime controls ready");
        match wanted.ask {
            Ask::Panel => self.open_native_panel(wanted.origin),
            Ask::Setting(role) => { self.open_native_role(role, wanted.origin); },
            Ask::Line(line) => if !self.control_line(&line, wanted.origin.clone()) { self.provider_command(&line, wanted.origin); },
        }
        if !self.bound.as_ref().is_some_and(|bound| bound.commands.native.has_overlay())
            && self.overlay.as_ref().is_some_and(|overlay| overlay.in_scope(MODEL_LIST)) { self.overlay = None; }
    }

    pub(super) fn without_list(&mut self) {
        let Some(bound) = self.bound.as_mut() else { return };
        let Some(wanted) = bound.commands.native.wanted.take() else { return };
        if self.overlay.as_ref().is_some_and(|overlay| !overlay.in_scope(MODEL_LIST)) || self.native.is_some() { return; }
        let searched = self.overlay.take().and_then(|overlay| Some(overlay.browser_state()?.query.clone())).unwrap_or_default();
        let line = match wanted.ask {
            Ask::Line(line) => Some(line),
            Ask::Setting(Role::Model) => bound.chat.model_picker().filter(|_| self.terminals.can_observe_native(&bound.session)),
            _ => None,
        };
        if let Some(line) = line {
            self.provider_command(&line, wanted.origin);
            if let Some(bound) = self.bound.as_mut().filter(|bound| bound.commands.opens_picker()) { bound.commands.ahead = searched.into_bytes(); }
        } else {
            let reason = bound.commands.native.unavailable.clone().unwrap_or_else(|| "This runtime does not currently offer native controls".into());
            if let Some(draft) = wanted.origin { draft.give_back(&mut self.input); }
            show_discovery_error(&mut self.transcript, &reason);
        }
        self.dirty = true;
    }

    pub(super) fn on_native_controls(&mut self, id: u64, selector: &str, result: Result<Option<Catalog>, String>) {
        if result.is_ok() && self.bound.as_ref().is_some_and(|bound| bound.commands.native.sdk.seen()) { return; }
        self.finish_native_controls(id, selector, selector, result);
    }

    pub(super) fn on_sdk_controls(&mut self, id: u64, association: ControlAssociation,
        result: Result<Option<Catalog>, String>) {
        if !self.bound.as_ref().is_some_and(|bound|
            bound.sdk_link_matches(&association.logical_selector)) { return; }
        self.finish_native_controls(id, &association.logical_selector, &association.native_selector, result);
    }

    fn finish_native_controls(&mut self, id: u64, selector: &str, native_selector: &str,
        result: Result<Option<Catalog>, String>) {
        let model_unknown = self.model_unknown();
        let Some(bound) = self.bound.as_mut().filter(|bound| !bound.stored
            && bound.link.as_ref().is_some_and(|link| link.has_controls() && link.control_selector() == Some(selector))
            && bound.commands.native.asked.is_some_and(|(asked, _)| asked == id)) else { return };
        let state = &mut bound.commands.native;
        state.asked = None;
        let result = result.and_then(|catalog| {
            if let Some(catalog) = &catalog {
                if catalog.selector != native_selector { return Err("Controls belong to another session".into()); }
            }
            Ok(catalog)
        });
        let listed = matches!(result, Ok(Some(_)));
        let stands = listed && state.canonical.is_some() && state.modal.is_none() && state.wanted.is_none();
        state.refresh = Some(Instant::now() + if listed && model_unknown {
            if state.since.is_some_and(|since| since.elapsed() < LIST_WITHIN) { LIST_AGAIN } else { LIST_WITHIN }
        } else if stands { DISCOVERY_STANDS }
            else if !listed && state.wanted.is_some() { LIST_AGAIN } else { Duration::from_secs(15) });
        let available = match result {
            Ok(Some(catalog)) => { state.catalog = Some(catalog); state.unavailable = None; true },
            Ok(None) => {
                if state.sdk.seen() {
                    state.unavailable = Some("This SDK runtime does not currently provide a control catalog".into());
                } else if state.catalog.is_none() && state.wanted.is_none() { state.supported = Some(false); }
                false
            },
            Err(reason) => {
                state.unavailable = Some(discovery_error(&reason).to_owned());
                false },
        };
        self.refresh_palette();
        self.dirty = true;
        if available { self.refresh_model_list(); self.answer_wanted(); }
        if available && self.overlay.is_none() && self.native.is_none() {
            if let Some(line) = self.bound.as_mut().and_then(|bound| bound.commands.wanted.take()) { self.bound_command(&line, false); }
        }
    }

    pub(super) fn native_control_items(&self) -> Option<Vec<slash::SlashItem>> {
        if !self.native_controls_active() { return None; }
        let state = &self.bound.as_ref()?.commands.native;
        let mut items = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(catalog) = &state.catalog {
            for role in [Role::Model, Role::Reasoning, Role::Permission, Role::Agent] {
                if let Some(control) = catalog.role(role) {
                    if let Some(alias) = control.aliases.first().filter(|alias| seen.insert((*alias).clone())) {
                        items.push(slash::SlashItem { value: alias.clone(), label: format!("/{alias}"), description: control.description.clone() });
                    }
                }
            }
            if seen.insert("settings".into()) { items.push(slash::SlashItem { value: "settings".into(), label: "/settings".into(),
                description: "Model, reasoning, permissions and other session controls".into() }); }
            let ordered = catalog.roots.iter().filter_map(|id| catalog.control(id)).chain(catalog.controls.iter());
            for control in ordered {
                for alias in control.aliases.iter().take(1) {
                    if seen.insert(alias.clone()) { items.push(slash::SlashItem { value: alias.clone(), label: format!("/{alias}"),
                        description: if control.description.is_empty() { control.title.clone() } else { control.description.clone() } }); }
                }
            }
            for control in &catalog.controls {
                for alias in control.aliases.iter().skip(1) {
                    if seen.insert(alias.clone()) { items.push(slash::SlashItem { value: alias.clone(), label: format!("/{alias}"), description: control.description.clone() }); }
                }
            }
        }
        if let Some(bound) = self.bound.as_ref().filter(|bound| bound.chat.native_command_fallback()) {
            if let Some(catalog) = &bound.commands.catalog {
                for command in &catalog.commands {
                    if seen.insert(command.name.clone()) {
                        items.push(slash::SlashItem { value: command.name.clone(), label: format!("/{}", command.name),
                            description: command.description.clone() });
                    }
                }
            }
        }
        for (name, description) in [("settings", "Model, reasoning, permissions and other session controls"),
            ("controls", "All controls offered by this runtime"), ("ui-settings", "Local appearance and UI settings"),
            ("control-status", "Query the original native control receipt"),
            ("command-result", "Inspect the last native control result")] {
            if seen.insert(name.into()) { items.push(slash::SlashItem { value: name.into(), label: format!("/{name}"), description: description.into() }); }
        }
        items.extend(self.commands.iter().filter(|command| super::provider_commands::local(&command.value)
            && seen.insert(command.value.clone())).cloned());
        Some(items)
    }

    pub(super) fn native_control_suggestions(&self) -> Option<slash::SlashPalette> {
        let input = self.input.before_cursor();
        let Some(rest) = input.strip_prefix('/') else {
            return slash::suggestions_in(&input, &[], &[], &[], &self.completion_dir());
        };
        if let Some((name, query)) = rest.split_once(' ') {
            if super::setup_controller::command_role(name).is_some() { return None; }
            let control = control_named(self.bound.as_ref()?.commands.native.catalog.as_ref()?, name)?;
            if let Input::Choice { options, .. } = &control.input {
                let items: Vec<_> = options.iter().map(|option| slash::SlashItem { value: option.value.clone(), label: option.title.clone(),
                    description: option.disabled.clone().unwrap_or_else(|| option.description.clone()) }).collect();
                return slash::SlashPalette::owner_choices(query, &items);
            }
            return None;
        }
        slash::suggestions_in(&input, &self.command_items(), &[], &[], &self.completion_dir())
    }

    fn open_native_panel(&mut self, origin: Option<Draft>) {
        let Some(bound) = self.bound.as_mut() else { return };
        let Some(catalog) = bound.commands.native.catalog.as_ref() else {
            self.want(Ask::Panel, origin);
            return;
        };
        let mut items: Vec<_> = catalog.roots.iter().filter_map(|id| catalog.control(id))
            .map(|control| item(control, &bound.commands.native)).collect();
        if !self.terminals.offers().is_empty() {
            items.push(Item {value:"/change-harness".into(),label:"Change harness · New Chat".into(),
                description:"Choose the runtime for a new Chat in this workspace".into(),..Default::default()});
        }
        if !catalog.notices.is_empty() {
            items.push(Item { value: NOTICES.into(), label: "Runtime notices".into(),
                description: format!("{} discovery notices", catalog.notices.len()), ..Default::default() });
        }
        items.push(Item { value: "/ui-settings".into(), label: "Appearance and UI".into(), description: "Local settings".into(), ..Default::default() });
        let summary = bound.commands.native.canonical.as_ref().map_or_else(||"This session".into(),
            |snapshot|crate::sidebar::runtimes::Runtimes::new(self.terminals.runtime_display()).label(&crate::sidebar::RuntimeKey {
                provider:snapshot.binding.provider.clone(),flavor:snapshot.binding.flavor.clone()}));
        let view=crate::selector::browser_adapters::controls(summary,&items);
        self.overlay = Some(Overlay::value_menu("Session controls", items).with_browser(view));
        bound.commands.native.origin = origin.map(|draft| draft.sent(&mut self.input, &mut self.history));
        bound.commands.native.modal = Some(String::new());
        self.palette = None; self.dirty = true;
    }

    fn open_native_form(&mut self,control:&Control,origin:Option<Draft>)->bool {
        let state=&mut self.bound.as_mut().unwrap().commands.native;
        match native_settings::Form::open(state.canonical.as_ref().unwrap(),control) {
            Ok(form)=>{state.settings=Some(form);state.origin=origin.map(|draft|draft.sent(&mut self.input,&mut self.history));state.modal=Some(control.id.clone());true},
            Err(reason)=>{show_control_error(&mut self.transcript,&reason);self.dirty=true;false},
        }
    }

    fn open_native_control(&mut self, id: &str, origin: Option<Draft>) {
        let control = self.bound.as_ref().and_then(|bound| bound.commands.native.catalog.as_ref()).and_then(|catalog| catalog.control(id)).cloned();
        let Some(control) = control else { show_control_error(&mut self.transcript,"This runtime control changed; refresh and reopen it"); self.dirty = true; return; };
        let help = self.bound.as_ref().unwrap().commands.native.help(&control);
        if self.bound.as_ref().and_then(|b|b.commands.native.canonical.as_ref()).is_some_and(|s|native_settings::advertised(s,id)) {
            if self.open_native_form(&control,origin){self.show_native_settings();}
            return;
        }
        let origin = match &control.input {
            Input::Action => origin,
            _ => origin.map(|draft| draft.sent(&mut self.input, &mut self.history)),
        };
        if let Some(bound) = self.bound.as_mut() {
            bound.commands.native.origin = origin.clone();
            bound.commands.native.modal = Some(control.id.clone());
        }
        match &control.input {
            Input::Info { text } => self.overlay = Some(info_overlay(&control.title, text)),
            Input::Group { controls } => {
                let catalog = self.bound.as_ref().unwrap().commands.native.catalog.as_ref().unwrap();
                self.overlay = Some(Overlay::value_menu(&control.title, controls.iter().filter_map(|id| catalog.control(id))
                    .map(|control| item(control, &self.bound.as_ref().unwrap().commands.native)).collect()));
            },
            Input::Choice { .. } if matches!(control.role, Role::Model | Role::Reasoning) => { self.show_choices(&control); return; },
            Input::Choice { options, current, default } => {
                let items = options.iter().map(|option| Item {
                    value: invoke_token(&control.invocation(option.value.clone())), label: option.title.clone(),
                    description: option.disabled.as_ref().map(|reason| format!("Unavailable · {reason}")).unwrap_or_else(|| {
                        let state = if current.as_deref() == Some(&option.value) { "Current · " }
                            else if default.as_deref() == Some(&option.value) { "Default · " } else { "" };
                        format!("{state}{}", option.description)
                    }), help: help.clone(), search: format!("{} {} {}", option.title, option.value, option.description), ..Default::default()
                }).collect();
                let mut overlay = Overlay::value_menu(&control.title, items);
                if let Some(current) = current { overlay.select_value(&invoke_token(&control.invocation(current.clone()))); }
                self.overlay = Some(overlay);
            },
            Input::Text { hint, initial, allow_empty } => {
                let prefix = format!("{TEXT}{}{SEPARATOR}", serde_json::to_string(&control.invocation("")).expect("invocation encoding"));
                let mut overlay = Overlay::input(&control.title, &prefix, initial,
                    &format!("{hint} · {help} · Enter applies · Esc cancels")).native_input();
                if *allow_empty { overlay = overlay.allow_empty_input(); }
                self.overlay = Some(overlay);
            },
            Input::Action => { self.send_native_control(control.invocation(""), origin); return; },
        }
        self.palette = None; self.dirty = true;
    }

    fn show_native_settings(&mut self){
        let Some(state)=self.bound.as_ref().map(|b|&b.commands.native) else{return};
        let Some(form)=state.settings.as_ref() else{return};
        let help=state.catalog.as_ref().and_then(|c|c.control(form.id())).map(|c|state.help(c)).unwrap_or_default();
        let mut items:Vec<_>=["Model","Effort","Speed"].into_iter().enumerate()
            .filter(|(axis,_)| *axis == 0 || form.values(*axis).iter().any(Option::is_some)).map(|(axis,label)|Item{
            value:format!("{SETTINGS_FIELD}{axis}"),label:label.into(),description:form.current(axis),help:help.clone(),..Default::default()
        }).collect();
        if form.invocation().is_some(){items.push(Item{value:format!("{SETTINGS_APPLY}{}",form.token(3,None)),label:"Apply settings".into(),
            description:form.label(),help,..Default::default()});}
        self.overlay=Some(Overlay::value_menu("Model settings",items));self.palette=None;self.dirty=true;
    }

    fn native_settings_field(&mut self,axis:usize){
        if axis>2{return;}
        let Some(state)=self.bound.as_ref().map(|b|&b.commands.native) else{return};
        let Some(form)=state.settings.as_ref() else{return};
        let mut selected = None;
        let items=form.values(axis).into_iter().map(|value| {
            let token = format!("{SETTINGS_PICK}{}",form.token(axis,value.clone()));
            if value.as_deref() == Some(form.current(axis).as_str()) { selected = Some(token.clone()); }
            Item { value:token,label:value.unwrap_or_else(||"Model default".into()),..Default::default() }
        }).collect::<Vec<_>>();
        if items.is_empty(){self.transcript.show_status("Choose the preceding setting first");self.dirty=true;return;}
        let mut menu=Overlay::value_menu(&format!("{} · {}",form.current(0),["Model","Effort","Speed"][axis]),items);
        if let Some(current)=selected { menu.select_value(&current); }
        self.overlay=Some(menu);self.dirty=true;
    }

    pub(super) fn native_control_token(&mut self, token: &str) -> bool {
        if self.delivery_failure_action(token)||self.question_token(token){return true;}
        if self.tuple_model_token(token) { return true; }
        if let Some((invocation, value, title)) = token.strip_prefix(model_list::PAIR)
            .and_then(|payload| serde_json::from_str::<(Invocation, String, String)>(payload).ok()) {
            let origin = self.bound.as_ref().and_then(|bound| bound.commands.native.origin.clone());
            self.send_with_level(invocation, origin, Some(Level { value, title, picked: true }));
            return true;
        }
        if let Some(payload)=token.strip_prefix(SETTINGS_APPLY){
            let result=serde_json::from_str::<native_settings::Action>(payload).map_err(|_|"Invalid settings application".to_owned()).and_then(|action|{
                let state=&self.bound.as_ref().ok_or("Native session unavailable")?.commands.native;
                state.settings.as_ref().ok_or("Settings form closed")?.apply(action,state.canonical.as_ref().ok_or("Native observation unavailable")?)
            });
            match result{Ok(invocation)=>{
                let origin=self.bound.as_ref().and_then(|b|b.commands.native.origin.clone());self.send_native_control(invocation,origin);
            },Err(reason)=>{show_control_error(&mut self.transcript,&reason);self.dirty=true;}}
            return true;
        }
        if let Some(axis)=token.strip_prefix(SETTINGS_FIELD){
            if let Ok(axis)=axis.parse::<usize>(){self.native_settings_field(axis);}
            return true;
        }
        if let Some(payload)=token.strip_prefix(SETTINGS_PICK){
            let result=serde_json::from_str::<native_settings::Action>(payload).map_err(|_|"Invalid native settings selection".to_owned()).and_then(|action|{
                let state=&mut self.bound.as_mut().ok_or("Native session unavailable")?.commands.native;
                let snapshot=state.canonical.as_ref().ok_or("Native observation unavailable")?;
                state.settings.as_mut().ok_or("Settings form closed")?.choose(action,snapshot)
            });
            match result{Ok(())=>self.show_native_settings(),Err(reason)=>{show_control_error(&mut self.transcript,&reason);self.dirty=true;}}
            return true;
        }
        if token == NOTICES {
            if let Some(catalog) = self.bound.as_ref().and_then(|bound| bound.commands.native.catalog.as_ref()) {
                self.overlay = Some(info_overlay("Runtime notices", &catalog.notices.join("\n\n")));
            }
            self.dirty = true; return true;
        }
        if let Some(encoded) = token.strip_prefix(ORIGINAL_RELATED) {
            let choice = serde_json::from_str::<(String, String)>(encoded).ok();
            let session = self.bound.as_ref().and_then(|bound| {
                let (_, selector) = choice.as_ref()?;
                let (_, related) = bound.commands.native.original_related.as_ref()?;
                let current = bound.link.as_ref().and_then(|link| link.selector.as_deref());
                related.iter().find(|related| &related.selector == selector
                    && (current.is_some_and(|current| canonical::selected_selector_matches_native(current, &related.source_selector))
                        || canonical::selected_selector_matches_native(&bound.session.selector(), &related.source_selector)))
                    .and_then(|related| crate::sidebar::SessionId::from_selector(&related.selector))
            });
            if let Some(session) = session { self.overlay = None; self.begin_resume(session); }
            else { show_control_error(&mut self.transcript,"This fork result no longer belongs to the current session"); }
            self.dirty = true; return true;
        }
        if let Some(encoded) = token.strip_prefix(OPERATION) {
            let id = serde_json::from_str::<String>(encoded).ok();
            if let Some(bound) = self.bound.as_mut() {
                if let Some(id) = id {
                    match bound.chat.query_operation(id) {
                        Ok(()) => self.transcript.show_status("Querying the original operation; no input is being retried…"),
                        Err(reason) => show_control_error(&mut self.transcript,&reason),
                    }
                } else { show_control_error(&mut self.transcript,"This original operation reference is no longer available"); }
            }
            self.dirty = true; return true;
        }
        if let Some(encoded) = token.strip_prefix(RELATED) {
            let related = serde_json::from_str::<String>(encoded).ok();
            let allowed = self.bound.as_ref().filter(|bound| !bound.stored).and_then(|bound| {
                let state = &bound.commands.native;
                let (_, receipt) = state.last.as_ref()?;
                (bound.link.as_ref().and_then(|link| link.selector.as_deref()) == Some(receipt.selector.as_str()))
                    .then_some(())
            }).is_some();
            if allowed {
                if let Some(session) = related.as_deref().and_then(crate::sidebar::SessionId::from_selector) {
                    self.overlay = None; self.begin_resume(session);
                } else { show_control_error(&mut self.transcript,"The returned native session identity is invalid"); }
            } else { show_control_error(&mut self.transcript,"This fork result no longer belongs to the current session"); }
            self.dirty = true; return true;
        }
        if let Some(id) = token.strip_prefix(OPEN) {
            let origin = self.bound.as_ref().and_then(|bound| bound.commands.native.origin.clone());
            let role = |id: &str| self.bound.as_ref()?.commands.native.catalog.as_ref()?.control(id).map(|control| control.role);
            match serde_json::from_str::<String>(id) {
                Ok(id) if role(&id) == Some(Role::Model) => { self.open_native_role(Role::Model, origin); },
                Ok(id) => self.open_native_control(&id, origin),
                Err(_) => show_control_error(&mut self.transcript,"Invalid control selection"),
            }
            return true;
        }
        let invocation = if let Some(payload) = token.strip_prefix(INVOKE) { serde_json::from_str::<Invocation>(payload).ok() }
            else if let Some(payload) = token.strip_prefix(TEXT) {
                payload.split_once(SEPARATOR).and_then(|(context, argument)| serde_json::from_str::<Invocation>(context).ok()
                    .map(|mut invocation| { invocation.argument = argument.into(); invocation }))
            } else { return false };
        let origin = self.bound.as_ref().and_then(|bound| bound.commands.native.origin.clone());
        if let Some(invocation) = invocation { self.send_native_control(invocation, origin); }
        else { show_control_error(&mut self.transcript,"Invalid native control input"); self.dirty = true; }
        true
    }

    pub(super) fn native_control_line(&mut self, line: &str, editor: bool) -> bool {
        self.control_line(line, editor.then(|| Draft::of(&self.input)))
    }

    fn control_line(&mut self, line: &str, origin: Option<Draft>) -> bool {
        let retained = self.bound.as_ref().is_some_and(|bound| bound.commands.native.has_originals());
        if self.bound.is_none() || !line.trim_start().starts_with('/') { return false; }
        let rest = line.trim_start().strip_prefix('/').unwrap();
        let (name, argument) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if matches!(name, "model" | "effort" | "reasoning" | "thinking") && self.lists_settings()
            && self.bound.as_ref().is_some_and(|bound| bound.commands.native.catalog.is_none()) {
            self.want(Ask::Line(line.trim().into()), origin);
            return true;
        }
        if !self.native_controls_active() && !matches!(name, "command-result" | "control-status") { return false; }
        if name.is_empty() && argument.is_empty() {
            if self.bound.as_ref().is_some_and(|bound| bound.chat.native_command_fallback()) { return false; }
            self.open_native_panel(origin);
            return true;
        }
        if name == "ui-settings" {
            self.overlay = Some(crate::commands::settings_overlay(&self.transcript, &self.profile));
            self.palette = None; self.dirty = true; return true;
        }
        if matches!(name, "command-result" | "control-status") {
            if retained { self.original_controls_panel(); return true; }
            if let Some(bound) = self.bound.as_mut() {
                let selector = bound.link.as_ref().and_then(|link| link.selector.as_deref());
                if let Some(pending) = bound.commands.native.pending.values().rev()
                    .find(|pending| Some(pending.selector.as_str()) == selector) {
                    match bound.chat.query_control(pending.id) {
                        Ok(()) => self.transcript.show_status("Checking the original native control receipt…"),
                        Err(reason) => show_control_error(&mut self.transcript,&reason),
                    }
                    self.palette = None; self.dirty = true; return true;
                }
            }
            if let Some((title, receipt)) = self.bound.as_ref().and_then(|bound| bound.commands.native.last.as_ref()) {
                self.overlay = Some(info_overlay(title, &receipt.text));
            } else { show_control_error(&mut self.transcript,"This Chat has no confirmed control result yet"); }
            self.palette = None; self.dirty = true; return true;
        }
        if !self.native_controls_active() { return false; }
        let control = self.bound.as_ref().and_then(|bound| bound.commands.native.catalog.as_ref()).and_then(|catalog| control_named(catalog, name)).cloned();
        if let Some(role) = setting_role(name).filter(|_| control.is_some() && argument.trim().is_empty()) { return self.open_native_role(role, origin); }
        if control.is_none() && matches!(name, "settings" | "controls") {
            self.open_native_panel(origin);
            return true;
        }
        if control.is_none() && super::provider_commands::local(name) { return false; }
        if control.is_none() && self.bound.as_ref().is_some_and(|bound| bound.chat.native_command_fallback()) {
            return false;
        }
        let Some(control) = control else {
            let terminal = self.bound.as_ref().and_then(|bound| bound.commands.native.canonical.as_ref())
                .is_some_and(|snapshot| snapshot.parts.routes.ready()
                    && snapshot.parts.routes.value.as_ref().is_some_and(|routes| routes.terminal));
            if terminal {
                if let Some(bound) = self.bound.as_mut() { bound.handoff.fallback(); bound.commands.native.fallback(); }
                self.open_bound_tty();
                self.transcript.show_status("Complete this command in its terminal; your Chat draft is kept");
                self.palette = None; self.dirty = true;
                return true;
            }
            let state = &self.bound.as_ref().unwrap().commands.native;
            show_control_error(&mut self.transcript,state.unavailable.as_deref().unwrap_or("This command is unavailable for this runtime. Use /settings or /help."));
            self.dirty = true; return true;
        };
        if argument.trim().is_empty() {
            if matches!(control.role, Role::Model | Role::Reasoning) { return self.open_native_role(control.role, origin); }
            self.open_native_control(&control.id, origin);
        } else {
            let argument = if let Input::Choice { options, .. } = &control.input { named(options, argument.trim()) } else { argument };
            self.send_native_control(control.invocation(argument), origin);
        }
        true
    }

    fn send_native_control(&mut self, invocation: Invocation, origin: Option<Draft>) {
        self.send_with_level(invocation, origin, None);
    }

    fn send_with_level(&mut self, invocation: Invocation, origin: Option<Draft>, level: Option<Level>) {
        let Some(bound) = self.bound.as_mut().filter(|bound| !bound.stored
            && bound.link.as_ref().is_some_and(|link| link.has_controls())) else {
            show_control_error(&mut self.transcript,"Reconnect this exact session before changing native controls"); self.dirty = true; return;
        };
        if let Some(proof) = bound.commands.native.sdk.current() {
            if !bound.sdk_link_matches(&proof.logical_selector) {
                let close = bound.commands.native.retire_sdk_observation();
                if close { self.overlay = None; }
                show_control_error(&mut self.transcript,"The selected SDK surface changed; reopen its controls");
                self.dirty = true; return;
            }
        }
        let after = bound.last_waiting_prompt();
        let state = &mut bound.commands.native;
        if state.sdk.seen() && state.sdk.current().is_none() {
            show_control_error(&mut self.transcript,"SDK control binding is unavailable; refresh before applying a setting");
            self.dirty = true; return;
        }
        let control = state.catalog.as_ref().ok_or_else(|| "The runtime control directory is not ready".to_owned())
            .and_then(|catalog| catalog.validate_invocation(&invocation)).cloned();
        let control = match control { Ok(control) => control, Err(reason) => {
            show_control_error(&mut self.transcript,&reason); state.refresh = None; self.dirty = true; return;
        }};
        state.modal = None; self.palette = None; self.dirty = true;
        let origin = origin.map(|draft| draft.sent(&mut self.input, &mut self.history));
        let said = match &level {
            Some(level) => Some(both(&option_title(&control, &invocation.argument), &level.title)),
            None => chosen(&control, &invocation.argument),
        };
        let after = after.filter(|_| matches!(control.role, Role::Model | Role::Reasoning));
        let waits = state.settling() || after.is_some();
        if waits {
            let before = if after.is_some() { "message" } else { "change" };
            self.transcript.show_status(&format!("{} · after the {before} before it", said.as_deref().unwrap_or(&control.title)));
        }
        let next = Next { control, invocation, chosen: said.clone(), origin, after, level, model: None };
        if waits { return state.wait_for(next); }
        match bound.dispatch_control(next) {
            Ok(()) => self.transcript.show_status(&said.map_or_else(|| "Applying native control…".into(), |chosen| format!("{chosen}…"))),
            Err((reason, origin)) => {
                if let Some(draft) = origin { draft.give_back(&mut self.input); }
                show_control_error(&mut self.transcript,&reason);
            },
        }
    }

    pub(super) fn on_native_control(&mut self, id: u64, selector: &str, result: Result<Receipt, ChatCommandFailure>) {
        self.finish_native_control(id, selector, None, result);
    }

    pub(super) fn on_sdk_control(&mut self, id: u64, association: ControlAssociation,
        result: Result<Receipt, ChatCommandFailure>) {
        self.finish_native_control(id, &association.logical_selector, Some(&association), result);
    }

    fn finish_native_control(&mut self, id: u64, selector: &str,
        association: Option<&ControlAssociation>, result: Result<Receipt, ChatCommandFailure>) {
        let Some(bound) = self.bound.as_mut().filter(|bound| !bound.stored
            && bound.commands.native.pending.get(&id).is_some_and(|pending|
                pending.selection == bound.session && pending.selector == selector)) else { return };
        let state = &mut bound.commands.native;
        let mut pending = state.pending.remove(&id).expect("checked original control");
        let current = bound.link.as_ref().and_then(|link| link.control_selector()) == Some(selector);
        if !current {
            if matches!(&result, Err(ChatCommandFailure::Unconfirmed(_))) {
                pending.unknown = true;
                state.pending.insert(id, pending);
            }
            return;
        }
        let result = pending.explained(result);
        let follows = matches!(&result, Ok(receipt) if receipt.status == Status::Success)
            && association.is_none_or(|proof| state.sdk.current() == Some(proof)) && bound.level_follows(&mut pending);
        let state = &mut bound.commands.native;
        let failed = match &result {
            Ok(receipt) if receipt.status != Status::Success => Some(receipt.text.clone()),
            Err(ChatCommandFailure::Refused(reason)) => Some(reason.clone()),
            _ => None,
        }.filter(|_| !pending.declined && !matches!(pending.role, Role::Command | Role::Fork));
        if let Some(reason) = &failed {
            if matches!(pending.role, Role::Model | Role::Reasoning) && self.overlay.is_none() && self.native.is_none()
                && (reason.contains('\n') || crate::paint::cells(reason) > self.view.main_width()) {
                self.overlay = Some(info_overlay(&pending.title, reason));
            }
        }
        match result {
            Ok(receipt) => {
                if receipt.status != Status::Success { show_control_error(&mut self.transcript,&receipt.text); }
                else if !follows {
                    let original = association.is_some_and(|proof| state.sdk.current() != Some(proof));
                    let default = model_list::sets_default(state.canonical.as_ref(), &pending.invocation.control_id);
                    self.transcript.show_status(&if original { format!("Original control result: {}", receipt.text) }
                        else { match &pending.chosen {
                            Some(chosen) => default.map_or_else(|| chosen.clone(), |default| format!("{chosen} · {default}")),
                            None => if receipt.text.is_empty() { pending.title.clone() } else { receipt.text.clone() },
                        } });
                }
                if matches!(pending.role, Role::Command | Role::Fork) {
                    let title = if receipt.status == Status::Success { pending.title.clone() } else { format!("{} · {:?}", pending.title, receipt.status) };
                    let text = receipt.related_selector.as_ref().map(|related| format!("{}\n\nRelated native session: {related}", receipt.text)).unwrap_or_else(|| receipt.text.clone());
                    self.overlay = Some(info_overlay(&title, &text));
                }
                if receipt.status == Status::Success && pending.role == Role::Fork {
                    if let Some(related) = &receipt.related_selector {
                        self.overlay = Some(Overlay::value_menu("Forked session", vec![Item {
                            value: format!("{RELATED}{}", serde_json::to_string(related).expect("selector encoding")),
                            label: "Open forked session".into(), description: related.clone(), help: receipt.text.clone(), ..Default::default()
                        }, Item { value: "/command-result".into(), label: "Inspect result".into(), ..Default::default() }]));
                    }
                }
                state.last = Some((pending.title, receipt));
                state.refresh = None;
            },
            Err(ChatCommandFailure::Refused(reason)) => {
                if let Some(draft) = pending.origin.take() { draft.give_back(&mut self.input); }
                show_control_error(&mut self.transcript,&reason); state.refresh = None;
            },
            Err(ChatCommandFailure::Unconfirmed(reason)) => {
                if pending.chosen.is_none() { self.transcript.show_status(&reason); }
                pending.unknown = true; state.pending.insert(id, pending);
            },
        }
        if let Some(reason) = failed { self.return_queued(&reason); }
        self.dirty = true;
    }

    pub(super) fn native_control_action(&mut self, action: &KeyAction) -> bool {
        let setting = match action {
            KeyAction::PickModel(_) => Some(Role::Model),
            KeyAction::PickThinking => Some(Role::Reasoning),
            _ => None,
        };
        if let Some(role) = setting.filter(|_| self.native.is_none() && self.lists_settings()) { return self.open_native_role(role, None); }
        if !self.native_controls_active() { return false; }
        match action {
            KeyAction::PickSettings | KeyAction::Menu => { self.open_native_panel(None); true },
            _ => setting.is_some_and(|role| self.open_native_role(role, None)),
        }
    }

    fn lists_settings(&self) -> bool {
        self.bound.as_ref().is_some_and(|bound| !bound.stored
            && bound.link.as_ref().is_none_or(|link| link.has_controls() || link.state == "awaiting"))
    }

    fn open_native_role(&mut self, role: Role, origin: Option<Draft>) -> bool {
        let Some(state) = self.bound.as_ref().map(|bound| &bound.commands.native) else { return false };
        if let Some(control) = state.combined().filter(|_| matches!(role, Role::Model | Role::Reasoning)).cloned() {
            if self.open_native_form(&control, origin) {
                if role == Role::Model { self.show_tuple_models(); }
                else if self.bound.as_ref().and_then(|bound| bound.commands.native.settings.as_ref())
                    .is_some_and(|form| form.values(1).iter().any(Option::is_some)) {
                    self.native_settings_field(1);
                } else { self.show_native_settings(); }
            }
            return true;
        }
        let Some(catalog) = state.catalog.as_ref() else { self.want(Ask::Setting(role), origin); return true; };
        let id = catalog.role(role).filter(|control| !matches!(&control.input, Input::Choice { options, .. } if options.is_empty()))
            .map(|control| control.id.clone());
        let picker = (role == Role::Model).then(|| self.bound.as_ref().and_then(|bound| bound.chat.model_picker())).flatten();
        match (id, picker) {
            (Some(id), _) => self.open_native_control(&id, origin),
            (None, Some(line)) => { self.native_terminal_command(&line, origin); },
            (None, None) => show_control_error(&mut self.transcript,"This runtime does not currently offer that control"),
        }
        self.dirty = true;
        true
    }

    pub(super) fn native_control_key(&mut self, key: KeyEvent) -> bool {
        if !self.lists_settings() && !self.native_controls_active() || self.native.is_some() || self.palette.is_some() { return false; }
        if key.code == KeyCode::BackTab { return self.open_native_role(Role::Reasoning, None); }
        if !key.modifiers.contains(lib_terminal_io::event::KeyModifiers::CONTROL) { return false; }
        if key.code == KeyCode::Char('l') { return self.open_native_role(Role::Model, None); }
        if key.code != KeyCode::Char('p') { return false; }
        let Some(state) = self.bound.as_ref().map(|bound| &bound.commands.native) else { return false };
        let rows = state.models();
        if rows.is_empty() { return self.open_native_role(Role::Model, None); }
        let asked = state.next.iter().map(|next| &next.invocation).chain(state.unsettled().map(|pending| &pending.invocation))
            .find(|asked| rows.iter().any(|(row, _)| row.control_id == asked.control_id));
        let at = asked.and_then(|asked| rows.iter().position(|(row, _)| row.argument == asked.argument))
            .or_else(|| rows.iter().position(|(_, current)| *current));
        let next = match at {
            Some(index) if key.modifiers.contains(lib_terminal_io::event::KeyModifiers::SHIFT) => (index + rows.len() - 1) % rows.len(),
            Some(index) => (index + 1) % rows.len(),
            None => 0,
        };
        self.send_native_control(rows[next].0.clone(), None);
        true
    }
}


#[cfg(test)]
mod control_integrity_tests {
    use super::*;

    #[test]
    fn resolving_a_control_clears_its_original_without_clearing_others() {
        let mut state = State::default();
        for id in ["first", "second"] {
            state.originals.insert(id.into(), crate::terminal_source::RetainedControlOperation {
                id: id.into(), phase: canonical::Phase::Indeterminate,
                detail: "Original outcome pending".into(), request_resolution: None,
            });
        }
        state.resolved("first");
        assert!(!state.originals.contains_key("first"));
        assert!(state.resolved.iter().any(|id| id == "first"));
        assert!(state.originals.contains_key("second"));
    }
}
