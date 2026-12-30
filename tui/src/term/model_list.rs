use super::*;
use crate::selector::browser::{BrowserCategory, BrowserColumn, BrowserFilter, BrowserRow, BrowserView};

const MODEL: &str = "\u{1e}runtime-settings-model:";
pub(super) const PAIR: &str = "\u{1e}runtime-model-effort:";
const DEFAULT_TOO: &str = "Also becomes the runtime's default for new sessions";
pub(in crate::term) const SCOPE: &str = "model-list";

pub(super) fn sets_default(snapshot: Option<&Snapshot>, control_id: &str) -> Option<String> {
    let effect = snapshot?.descriptor(control_id)?.capability.effects.iter()
        .find(|effect| matches!(effect.scope, canonical::Scope::ProviderDefault))?;
    Some(if effect.role == canonical::EffectRole::Primary || effect.description.is_empty() { DEFAULT_TOO.into() }
        else { effect.description.clone() })
}

impl UiLoop {
    pub(in crate::term) fn pick_model_effort(&mut self) -> bool {
        let Some(list) = self.overlay.as_ref().filter(|list| !list.is_detail()) else { return false };
        let selected = list.selected_value();
        if list.kind == Kind::Model {
            let Some(levels) = self.transcript.model_levels.get(&selected) else { return false };
            let items: Vec<_> = levels.iter().filter(|level| level.as_str() != "default").map(|level| Item {
                label: level.clone(), value: level.clone(), description: if *level == self.transcript.thinking {
                    "Keep current effort".into()
                } else { String::new() }, ..Default::default()
            }).collect();
            if items.is_empty() { return false; }
            let when = if self.transcript.streaming { "After reply" } else { "This chat" };
            let name = selected.split_once('/').map_or(selected.as_str(), |(_, name)| name);
            let mut picker = Overlay::value_menu(&format!("{when} · {name} · Effort"), items).scoped_to("ox-model-effort");
            picker.select_value(&self.transcript.thinking);
            if let Some(parent) = self.overlay.take() { picker.set_parent(parent); }
            self.overlay = Some(picker);
            self.dirty = true;
            return true;
        }
        if !list.in_scope(SCOPE) { return false; }
        let Some(state) = self.bound.as_mut().map(|b| &mut b.commands.native) else { return false };
        if let Some(payload) = selected.strip_prefix(MODEL) {
            let (Some(form), Some(snapshot)) = (state.settings.as_mut(), state.canonical.as_ref()) else { return false };
            let Ok(action) = serde_json::from_str(payload) else { return false };
            if let Err(reason) = form.choose(action, snapshot) {
                show_control_error(&mut self.transcript, &reason);
            } else if form.values(1).iter().any(Option::is_some) {
                self.native_settings_field(1);
            } else {
                self.show_native_settings();
            }
            self.dirty = true;
            return true;
        }
        let Some(invocation) = selected.strip_prefix(INVOKE).and_then(|token| serde_json::from_str::<Invocation>(token).ok()) else { return false };
        let Some(catalog) = state.catalog.as_ref() else { return false };
        let Some(control) = catalog.control(&invocation.control_id).filter(|control| control.role == Role::Model) else { return false };
        let Some(levels) = state.levels_of(&invocation.argument) else { return false };
        let reasoning = catalog.role(Role::Reasoning);
        if reasoning.is_some() && matches!(&control.input, Input::Choice { current: Some(now), .. } if *now == invocation.argument) {
            let origin = state.origin.take();
            self.overlay = None;
            return self.open_native_role(Role::Reasoning, origin);
        }
        let model = option_title(control, &invocation.argument);
        if levels.is_empty() {
            let said = state.level_hidden().unwrap_or_else(|| format!("{model} has no separate effort"));
            if let Some(list) = self.overlay.as_mut() { list.model_status(&said); }
            self.dirty = true;
            return true;
        }
        let current = state.level_now().map(|level| level.value);
        let default = reasoning.and_then(|reasoning| sets_default(state.canonical.as_ref(), &reasoning.id))
            .map(|default| format!(" {default}.")).unwrap_or_default();
        let offered = if state.names_levels() { "" } else { ", if it offers this effort" };
        let token = |level: &canonical::ModelLevel| format!("{PAIR}{}",
            serde_json::to_string(&(&invocation, &level.value, &level.title)).expect("model and effort encoding"));
        let items = levels.iter().map(|level| Item {
            value: token(level), label: level.title.clone(),
            description: if current.as_ref() == Some(&level.value) { "Keep current effort".into() } else { String::new() },
            help: format!("Applied together with {model}{offered}.{default}"), ..Default::default()
        }).collect();
        let mut picker = Overlay::value_menu(&format!("{model} · Effort"), items);
        if let Some(level) = levels.iter().find(|level| current.as_ref() == Some(&level.value)) { picker.select_value(&token(level)); }
        if let Some(list) = self.overlay.take() { picker.set_parent(list); }
        self.overlay = Some(picker);
        self.dirty = true;
        true
    }

    pub(in crate::term) fn model_unknown(&self) -> bool {
        let Some(snapshot) = self.bound.as_ref().and_then(|bound| bound.commands.native.canonical.as_ref()) else { return false; };
        if let Some(model) = snapshot.parts.current_settings.as_ref().map(|settings| &settings.model) {
            if model.value.is_some() { return !model.ready(); }
        }
        let Some(control) = snapshot.known_catalog().and_then(|catalog| catalog.role(Role::Model)) else { return false; };
        if native_settings::advertised(snapshot, &control.id) {
            return !native_settings::Form::open(snapshot, control).ok().is_some_and(|form| form.invocation().is_some());
        }
        match &control.input {
            Input::Choice { current, .. } => current.is_none(),
            Input::Text { initial, .. } => initial.is_empty(),
            _ => true,
        }
    }

    pub(in crate::term) fn model_label(&self, room: usize) -> Option<(String, Option<usize>)> {
        use crate::paint::{cells, truncate_cells};
        if self.native.is_some() { return None; }
        let state = &self.bound.as_ref()?.commands.native;
        if let Some(chosen) = state.changing() { return Some((format!("Changing to {chosen}…"), None)); }
        let snapshot = state.canonical.as_ref()?;
        let effort = state.catalog.as_ref().and_then(|catalog| catalog.role(Role::Reasoning)).is_some()
            || state.combined().and_then(|c| native_settings::Form::open(snapshot, c).ok())
                .is_some_and(|f| f.values(1).iter().any(Option::is_some));
        let choose = self.composer_keys.display(&["ctrl+l"]);
        if effort {
            let (name, level) = state.settings_now().unwrap_or_else(|| ("Model".into(), None));
            let key = format!("Model · {choose}  ");
            let hint = "Shift+Tab effort";
            let beside = room.saturating_sub(cells(&key) + cells(hint) + crate::term::compose::FOOTER_GAP);
            if self.bound_status().is_some_and(|status| status.tells_model(beside, crate::settings::status_line())) {
                return Some((format!("{key}{hint}"), Some(cells(&key))));
            }
            let level = level.as_deref().unwrap_or("Effort");
            let available = room.saturating_sub(cells(level) + 3);
            let model = if cells(&name) <= available { name } else {
                format!("{}…", truncate_cells(&name, available.saturating_sub(1)))
            };
            let at = cells(&model) + 3;
            return Some((format!("{model} · {level}"), Some(at)));
        }
        let shown = self.bound_status().filter(|status| crate::settings::status_line() != crate::statusline::Mode::Off
            && (status.told || status.availability != crate::statusline::Availability::Unavailable)).and_then(|status| status.model).unwrap_or_default();
        if let Some(label) = observed_settings_label(snapshot) {
            let known = state.settings_now().is_some_and(|(model, _)| shown == model);
            return Some((if known { format!("Model · {choose}") } else { format!("{label} · {choose}") }, None));
        }
        let control = snapshot.known_catalog()?.role(Role::Model)?;
        let model = if native_settings::advertised(snapshot, &control.id) {
            native_settings::Form::open(snapshot, control).ok().filter(|form| form.invocation().is_some()).map(|form| form.label())
        } else { match &control.input {
            Input::Choice { current, options, .. } => current.as_ref().map(|value| options.iter().find(|option| &option.value == value)
                .map(|option| option.title.clone()).unwrap_or_else(|| value.clone())),
            Input::Text { initial, .. } if !initial.is_empty() => Some(initial.clone()), _ => None,
        }};
        Some((match model {
            Some(model) if shown.contains(&model) => format!("Model · {choose}"),
            Some(model) => format!("Model: {model} · {choose}"),
            None => format!("Reading model… · {choose}"),
        }, None))
    }

    pub(super) fn show_choices(&mut self, control: &Control) {
        let Input::Choice { options, current, .. } = &control.input else { return };
        let category = self.runtime_category();
        let rows = options.iter().map(|option| {
            let now = current.as_deref() == Some(option.value.as_str());
            let status = option.disabled.as_ref().or(control.disabled.as_ref()).cloned()
                .unwrap_or_else(|| if now { "Current" } else { "Available" }.into());
            BrowserRow { id: format!("{}:{}", control.id, option.value), action: invoke_token(&control.invocation(option.value.clone())),
                label: option.title.clone(), description: option.description.clone(),
                search: format!("{} {} {}", option.value, option.title, option.description),
                facts: vec![("Value".into(), option.value.clone())], category: category.clone(),
                filters: if option.disabled.is_none() { vec!["available".into()] } else { vec![] },
                cells: vec![status], enabled: true, current: now, ..Default::default() }
        }).collect();
        self.show_model_browser(if control.role == Role::Model { "Model" } else { "Effort" }, category, rows, &control.id);
    }

    pub(super) fn show_tuple_models(&mut self) {
        let category = self.runtime_category();
        let Some(state) = self.bound.as_ref().map(|bound| &bound.commands.native) else { return; };
        let (Some(form), Some(snapshot)) = (state.settings.as_ref(), state.canonical.as_ref()) else { return; };
        let id = form.id().to_owned();
        let rows = if form.has_model_titles(snapshot) {
            form.values(0).into_iter().flatten().map(|model| {
                let label = native_settings::model_label(snapshot, &model);
                BrowserRow { id: model.clone(), action: format!("{MODEL}{}", form.token(0, Some(model.clone()))),
                    search: format!("{label} {model}"), label, category: category.clone(), filters: vec!["available".into()],
                    current: form.current(0) == model, enabled: true, ..Default::default() }
            }).collect()
        } else {
            form.profile_choices().into_iter().map(|(invocation, label, current)| BrowserRow {
                id: invocation.argument.clone(), action: invoke_token(&invocation),
                search: label.clone(), label, category: category.clone(), filters: vec!["available".into()],
                current, enabled: true, ..Default::default()
            }).collect()
        };
        self.show_model_browser("Model", category, rows, &id);
    }

    fn runtime_category(&self) -> String {
        self.bound.as_ref().and_then(|bound| bound.commands.native.canonical.as_ref())
            .map(|snapshot| self.runtimes().label(&crate::sidebar::RuntimeKey {
                provider: snapshot.binding.provider.clone(), flavor: snapshot.binding.flavor.clone() })).unwrap_or_default()
    }

    fn show_model_browser(&mut self, title: &str, category: String, mut rows: Vec<BrowserRow>, control_id: &str) {
        let snapshot = self.bound.as_ref().and_then(|bound| bound.commands.native.canonical.as_ref());
        let default = sets_default(snapshot, control_id);
        let state = &self.bound.as_ref().unwrap().commands.native;
        let combined = rows.iter().any(|row| row.action.starts_with(MODEL));
        let hidden = state.level_hidden();
        let paired = title == "Model" && !combined && state.combined().is_none() && hidden.is_none()
            && (state.names_levels() || state.catalog.as_ref().and_then(|c| c.role(Role::Reasoning)).is_some());
        let kept = state.catalog.as_ref().filter(|_| paired).and_then(|catalog| catalog.control(control_id)).and_then(|control| state.keeps(control));
        let current = rows.iter().find(|row| row.current).map(|row| row.action.clone());
        let observed = snapshot.and_then(observed_settings_label).unwrap_or_else(|| rows.iter().find(|row| row.current)
            .map_or_else(|| "Current setting unknown".into(), |row| format!("Now {}", row.label)));
        for row in &mut rows {
            if paired && state.names_levels() {
                let levels = row.facts.first().and_then(|(_, model)| state.levels_of(model)).unwrap_or_default();
                let lost = if levels.is_empty() { Some("effort") }
                    else { kept.as_ref().filter(|kept| levels.iter().all(|level| level.value != kept.value)).map(|kept| kept.title.as_str()) };
                if let Some(lost) = lost.filter(|_| !row.current) { row.cells = vec![format!("No {lost}")]; }
                if !levels.is_empty() { row.facts.push(("Effort".into(), levels.into_iter().map(|level| level.title).collect::<Vec<_>>().join(", "))); }
            }
            row.facts.push(("Runtime".into(), category.clone()));
            if let Some(default) = &default { row.facts.push(("New sessions".into(), default.clone())); }
        }
        let items = rows.iter().map(|row| Item { value: row.action.clone(), label: row.label.clone(), description: row.description.clone(),
            search: row.search.clone(), ..Default::default() }).collect();
        let owner = if category.is_empty() { self.active_session().map(|session| self.runtime_label(&session)).unwrap_or_default() }
            else { category.clone() };
        let impact = default.unwrap_or_else(|| "This conversation · Draft kept".into());
        let status = if combined { format!("Ctrl+E Effort · {impact}") }
            else if let Some(reason) = hidden { reason }
            else if paired { match kept {
                Some(level) => format!("Ctrl+E Effort · Keeps {}{} · {impact}", level.title, if state.names_levels() { "" } else { " if offered" }),
                None => format!("Ctrl+E Effort, or the program sets it · {impact}"),
            } }
            else { impact };
        let view = BrowserView { context: owner, summary: observed,
            categories: vec![BrowserCategory { id: category.clone(), label: category }],
            columns: vec![BrowserColumn { id: "status".into(), label: "State".into(), width: 24, priority: 0 }],
            filters: vec![BrowserFilter { id: "available".into(), label: "Available".into() }], rows,
            status, primary_label: "Use".into(),
            empty_message: "No matching models".into(), ..Default::default() };
        let mut overlay = self.overlay.take().filter(|overlay| overlay.in_scope(SCOPE))
            .unwrap_or_else(|| Overlay::value_menu(title, items).with_browser(BrowserView::default()).scoped_to(SCOPE));
        let first = overlay.browser_view().is_none_or(|shown| shown.rows.is_empty()) && overlay.browser_state().is_none_or(|state| state.query.is_empty());
        overlay.replace_browser(view);
        if let Some(current) = current.filter(|_| first) { overlay.select_value(&current); }
        self.overlay = Some(overlay); self.palette = None; self.dirty = true;
    }

    pub(super) fn show_waiting_list(&mut self, title: &str) {
        let view = BrowserView { context: self.runtime_category(), empty_message: "Reading the list…".into(), primary_label: "Use".into(), ..Default::default() };
        self.overlay = Some(Overlay::value_menu(title, Vec::new()).with_browser(view).scoped_to(SCOPE));
    }

    pub(super) fn refresh_model_list(&mut self) {
        if !self.overlay.as_ref().is_some_and(|overlay| overlay.in_scope(SCOPE)) { return; }
        let Some(state) = self.bound.as_mut().map(|bound| &mut bound.commands.native) else { return };
        let Some(control) = state.modal.as_ref().and_then(|id| state.catalog.as_ref()?.control(id)).cloned() else { return };
        if let Some(snapshot) = state.canonical.as_ref().filter(|snapshot| native_settings::advertised(snapshot, &control.id)) {
            if let Ok(form) = native_settings::Form::open(snapshot, &control) { state.settings = Some(form); }
            self.show_tuple_models();
        } else { self.show_choices(&control); }
    }

    pub(super) fn tuple_model_token(&mut self, token: &str) -> bool {
        let Some(payload) = token.strip_prefix(MODEL) else { return false };
        let result = serde_json::from_str::<native_settings::Action>(payload).map_err(|_| "Invalid model choice".to_owned()).and_then(|action| {
            let state = &mut self.bound.as_mut().ok_or("The Chat changed")?.commands.native;
            let snapshot = state.canonical.as_ref().ok_or("Native observation unavailable")?;
            let form = state.settings.as_mut().ok_or("The model picker closed")?;
            form.choose(action, snapshot)?;
            Ok(form.invocation())
        });
        match result {
            Ok(Some(invocation)) => {
                let origin = self.bound.as_ref().and_then(|bound| bound.commands.native.origin.clone());
                self.send_native_control(invocation, origin);
            },
            Ok(None) => self.show_native_settings(),
            Err(reason) => { show_control_error(&mut self.transcript, &reason); self.dirty = true; },
        }
        true
    }
}

fn observed_settings_label(snapshot: &Snapshot) -> Option<String> {
    let settings = snapshot.parts.current_settings.as_ref()?;
    let model = settings.model.value.as_ref();
    let reasoning = settings.reasoning.value.as_ref();
    let titled = |role: Role, value: &str| {
        let control = snapshot.parts.catalog.value.as_ref()?.role(role)?;
        let Input::Choice { options, .. } = &control.input else { return None; };
        options.iter().find(|option| option.value == value).map(|option| option.title.as_str())
    };
    let mut parts = Vec::new();
    if let Some(model) = model {
        let label = model.id.as_ref().and_then(|id| titled(Role::Model, id)).unwrap_or(&model.label);
        parts.push(if settings.model.ready() { format!("Model: {label}") }
            else { format!("Last observed model: {label}") });
    }
    if let Some(reasoning) = reasoning {
        let label = reasoning.label.as_deref().or_else(|| titled(Role::Reasoning, &reasoning.value)).unwrap_or(&reasoning.value);
        parts.push(if settings.reasoning.ready() { format!("Effort: {label}") }
            else { format!("Last observed effort: {label}") });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
