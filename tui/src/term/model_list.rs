use super::*;
use crate::selector::browser::{BrowserCategory, BrowserColumn, BrowserFilter, BrowserRow, BrowserView};

const MODEL: &str = "\u{1e}runtime-settings-model:";
const DEFAULT_TOO: &str = "Also becomes the runtime's default for new sessions";
pub(in crate::term) const SCOPE: &str = "model-list";

pub(super) fn sets_default(snapshot: Option<&Snapshot>, control_id: &str) -> Option<String> {
    let effect = snapshot?.descriptor(control_id)?.capability.effects.iter()
        .find(|effect| matches!(effect.scope, canonical::Scope::ProviderDefault))?;
    Some(if effect.role == canonical::EffectRole::Primary || effect.description.is_empty() { DEFAULT_TOO.into() }
        else { effect.description.clone() })
}

impl UiLoop {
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

    pub(in crate::term) fn model_label(&self) -> Option<String> {
        if self.native.is_some() { return None; }
        let state = &self.bound.as_ref()?.commands.native;
        if let Some(chosen) = state.changing() { return Some(format!("{chosen}…")); }
        let snapshot = state.canonical.as_ref()?;
        let choose = format!("{} choose", self.composer_keys.display(&["ctrl+l"]));
        let shown = self.bound_status().filter(|status| crate::settings::status_line() != crate::statusline::Mode::Off
            && (status.told || status.availability != crate::statusline::Availability::Unavailable)).and_then(|status| status.model).unwrap_or_default();
        if let Some(label) = observed_settings_label(snapshot) {
            let known = state.settings_now().is_some_and(|(model, _)| shown == model);
            return Some(if known { format!("Model · {choose}") } else { format!("{label} · {choose}") });
        }
        let control = snapshot.known_catalog()?.role(Role::Model)?;
        let model = if native_settings::advertised(snapshot, &control.id) {
            native_settings::Form::open(snapshot, control).ok().filter(|form| form.invocation().is_some()).map(|form| form.label())
        } else { match &control.input {
            Input::Choice { current, options, .. } => current.as_ref().map(|value| options.iter().find(|option| &option.value == value)
                .map(|option| option.title.clone()).unwrap_or_else(|| value.clone())),
            Input::Text { initial, .. } if !initial.is_empty() => Some(initial.clone()), _ => None,
        }};
        if model.as_ref().is_some_and(|model| shown.contains(model)) { return Some(format!("Model · {choose}")); }
        Some(format!("Model: {} · {choose}", model.unwrap_or_else(|| "unknown".into())))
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
        let current = rows.iter().find(|row| row.current).map(|row| row.action.clone());
        let observed = snapshot.and_then(observed_settings_label).unwrap_or_else(|| rows.iter().find(|row| row.current)
            .map_or_else(|| "Current setting unknown".into(), |row| format!("Now {}", row.label)));
        for row in &mut rows {
            row.facts.push(("Runtime".into(), category.clone()));
            if let Some(default) = &default { row.facts.push(("New sessions".into(), default.clone())); }
        }
        let items = rows.iter().map(|row| Item { value: row.action.clone(), label: row.label.clone(), description: row.description.clone(),
            search: row.search.clone(), ..Default::default() }).collect();
        let owner = self.active_session().map(|session| self.runtime_label(&session)).unwrap_or_else(|| category.clone());
        let view = BrowserView { context: owner, summary: observed,
            categories: vec![BrowserCategory { id: category.clone(), label: category }],
            columns: vec![BrowserColumn { id: "status".into(), label: "State".into(), width: 24, priority: 0 }],
            filters: vec![BrowserFilter { id: "available".into(), label: "Available".into() }], rows,
            status: default.unwrap_or_else(|| "Changes this conversation · Draft kept".into()), primary_label: "Use".into(),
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
    let mut parts = Vec::new();
    if let Some(model) = model {
        let label = model.id.as_ref().and_then(|id| {
            let control = snapshot.parts.catalog.value.as_ref()?.role(Role::Model)?;
            let Input::Choice { options, .. } = &control.input else { return None; };
            options.iter().find(|option| option.value == *id).map(|option| option.title.as_str())
        }).unwrap_or(&model.label);
        parts.push(if settings.model.ready() { format!("Model: {label}") }
            else { format!("Last observed model: {label}") });
    }
    if let Some(reasoning) = reasoning {
        let label = reasoning.label.as_deref().unwrap_or(&reasoning.value);
        parts.push(if settings.reasoning.ready() { format!("Effort: {label}") }
            else { format!("Last observed effort: {label}") });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
