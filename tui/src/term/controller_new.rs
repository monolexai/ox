use super::*;
use crate::terminal_source::{NewLocationsStatus, NewModels, NewModelsStatus, NewSessionOptions, NewSessionSelection};

const DIRECTORY: &str = "new-directory";
const START: &str = "new-start";
const INSTALL: &str = "new-install-runtimes";
const MANAGE_AI: &str = "new-manage-ai";
const PATH: &str = "new-path:";
const MODEL_ID: &str = "new-model-id:";
pub(super) const LAUNCHER_SCOPE: &str = "new-runtime-browser";
pub(super) use crate::selector::NEW_OPTIONS as SCOPE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page { Options, Locations, Prompt, Mode, Model, ModelId, Effort, Path }

pub(super) struct NewSession {
    launcher: Option<Overlay>,
    group:Option<String>,
    offer: String,
    label: String,
    default_launch: Option<String>,
    options: Option<NewSessionOptions>,
    directory: Option<PathBuf>,
    prompt: Option<String>,
    mode: Option<String>,
    model: Option<String>,
    model_unlisted: bool,
    sdk_model: Option<crate::terminal_source::NewSdkModelSelection>,
    reasoning: Option<String>,
    page: Page,
    notice: String,
    submitted: bool,
    refresh_pending: bool,
}

fn item(value: &str, label: impl Into<String>, description: impl Into<String>, action: &str, help: impl Into<String>) -> crate::selector::Item {
    crate::selector::Item { value: value.into(), label: label.into(), description: description.into(),
        status: action.into(), help: help.into(), ..Default::default() }
}

fn location_key(path: &Path) -> String {
    crate::selector::browser_adapters::location_key(path)
}

fn effort_key(value: &str) -> String {
    format!("new-effort:{}", lib_presentation::revision(value.as_bytes()))
}

impl NewSession {
    fn new(offer: String, label: String) -> Self {
        Self {
            launcher: None, group: None, offer, label, default_launch: None, options: None, directory: None,
            prompt: None, mode: None, model: None, model_unlisted: false, sdk_model: None, reasoning: None,
            page: Page::Options, notice: String::new(), submitted: false, refresh_pending: false,
        }
    }

    fn chosen_model(&self) -> Option<&crate::terminal_source::NewModelChoice> {
        let catalog = self.options.as_ref()?.models.as_ref()?;
        if let Some(sdk) = &self.sdk_model {
            return (catalog.status == NewModelsStatus::Ready).then(|| catalog.choices.iter().find(|choice|
                choice.sdk_provider.as_deref() == Some(sdk.provider.as_str()) && choice.model == sdk.model)).flatten();
        }
        if self.model_unlisted { return None; }
        catalog.offered(self.model.as_deref()?).filter(|choice| choice.sdk_provider.is_none())
    }

    fn model_browser_value(&self) -> Option<String> {
        self.sdk_model.as_ref().map(|sdk|
            crate::terminal_source::NewModelChoice::sdk_selection_value(&sdk.provider, &sdk.model))
            .or_else(|| self.model.clone())
    }

    fn selection(&self) -> Result<NewSessionSelection, String> {
        let options = self.options.as_ref().ok_or("Read New options before Start")?;
        let sdk_model = self.sdk_model.clone().map(|mut sdk| { sdk.reasoning = self.reasoning.clone(); sdk });
        Ok(NewSessionSelection { token: options.token.clone(), prompt: self.prompt.clone(), mode: self.mode.clone(),
            model: self.model.clone(), reasoning: if sdk_model.is_some() { None } else { self.reasoning.clone() }, sdk_model })
    }

    fn overlay(&self, selected: Option<&str>, remote: Option<&str>) -> Overlay {
        let options = self.options.as_ref();
        let workspace = options.and_then(|o| o.workspace_label.as_deref()).filter(|label| !label.is_empty());
        let destination = match (remote, workspace) {
            (Some(host), Some(ws)) if host != ws && !host.ends_with(&format!(" / {ws}")) => Some(format!("{host} · {ws}")),
            _ => remote.or(workspace).map(str::to_owned),
        };
        let name = destination.as_deref()
            .filter(|label| *label != self.label && !self.label.ends_with(&format!(" · {label}")))
            .map_or_else(|| self.label.clone(), |ws| format!("{} · {ws}", self.label));
        let title = |step: &str| format!("New / {step} · {name}");
        if self.default_launch.is_some() {
            let help = if self.notice.is_empty() { "Open a new session using this workspace’s defaults." } else { &self.notice };
            return Overlay::value_menu(&title("Session settings"), vec![
                item(START, "Start", &self.label, "start", help),
            ]).headed(("Setting", "Value")).scoped_to(SCOPE);
        }
        if self.page == Page::ModelId {
            return Overlay::input(&title("Model ID"), MODEL_ID,
                self.model.as_deref().unwrap_or(""),
                "Type the exact model ID. The runtime checks it when you start. Effort will use its default.")
                .native_input().scoped_to(SCOPE);
        }
        if self.page == Page::Path {
            return Overlay::input(&title("Enter a path"), PATH,
                self.directory.as_ref().and_then(|path| path.to_str()).unwrap_or(""),
                "Use an existing folder on the selected machine. Enter an absolute path or ~/folder.").native_input().scoped_to(SCOPE);
        }
        let mut rows = Vec::new();
        let step = match self.page {
            Page::Options => {
                let directory = self.directory.as_ref().map_or_else(
                    || if self.notice.is_empty() { "Reading…".into() } else { "Choose a folder".into() },
                    |path| if path.as_os_str().is_empty() { "Workspace default".into() } else { path.display().to_string() });
                if !self.notice.is_empty() {
                    rows.push(item("new-reload", "Try again", &self.notice, "retry", &self.notice));
                } else if options.is_none() {
                    rows.push(item(START, "Start", "Preparing session…", "", "Reading the working directory and available settings."));
                } else {
                    rows.push(item(START, "Start", &self.label, "start", "Open a new session. The current one stays open."));
                }
                let hint = if self.notice.is_empty() { format!("Choose a folder or type a path.\n{directory}") }
                    else { format!("Choose another folder or retry.\n{}", self.notice) };
                rows.push(item(DIRECTORY, "Directory", &directory, "edit", hint));
                if let Some(models) = options.and_then(|o| o.models.as_ref()) {
                    let model = self.chosen_model().map(|model| {
                        let provider = model.provider.as_ref().or(model.sdk_provider.as_ref());
                        provider.map_or_else(|| model.title.clone(), |provider| format!("{} · {provider}", model.title))
                    })
                        .or_else(|| self.sdk_model.as_ref().map(|sdk| format!("{} / {}", sdk.provider, sdk.model)))
                        .or_else(|| self.model.clone()).unwrap_or_else(|| "Runtime default".into());
                    let hint = match &models.status {
                        NewModelsStatus::Reading => "Loading models. You can start with the current setting.".into(),
                        NewModelsStatus::Unavailable(why) => format!("Model list unavailable. {why}"),
                        NewModelsStatus::Ready if models.native_model_input => "Choose a model or enter a model ID.".into(),
                        NewModelsStatus::Ready => "Choose a model for this session.".into(),
                    };
                    let details = self.chosen_model().map_or_else(|| hint.clone(), |choice| format!("{hint}\n{}", choice.model));
                    rows.push(item("new-models", "Model", &model, "edit", details));
                }
                for (value, label, choices, choice, default, hint) in [
                    ("new-prompts", "Start prompt", options.and_then(|o| o.prompts.as_ref()), &self.prompt, "None", "Choose the first prompt to send when the session starts."),
                    ("new-modes", "Launch mode", options.and_then(|o| o.modes.as_ref()), &self.mode, "Default", "Choose how the runtime starts."),
                ] {
                    if let Some(choices) = choices {
                        let current = choices.choices.iter().find(|row| Some(&row.name) == choice.as_ref());
                        rows.push(item(value, label, current.map_or(default, |row| row.label.as_str()), "change", hint));
                    }
                }
                if self.reasoning.is_some() || self.chosen_model().is_some_and(|model| !model.reasoning.is_empty()) {
                    let effort = self.reasoning.as_ref().map_or_else(|| "Model default".into(), |value|
                        self.chosen_model().and_then(|model| model.reasoning.iter().find(|choice| &choice.value == value))
                            .map_or_else(|| value.clone(), |choice| choice.title.clone()));
                    rows.push(item("new-efforts", "Effort", effort, "edit", "Choose how much the model reasons."));
                }
                "Session settings"
            }
            Page::Locations => "Directory",
            Page::Prompt | Page::Mode => {
                let choices = options.and_then(|options| if self.page == Page::Prompt { options.prompts.as_ref() } else { options.modes.as_ref() });
                if let Some(choices) = choices {
                    for choice in &choices.choices {
                        let detail = choice.refused.as_ref().or(choice.detail.as_ref()).cloned().unwrap_or_default();
                        rows.push(item(&format!("new-choice:{}", choice.name),
                            &choice.label, &detail, "choose", format!("{}\n{detail}", choice.label)));
                    }
                    rows.extend(choices.notes.iter().map(|note| item("", "Note", note, "", note)));
                }
                if self.page == Page::Prompt { "Start prompt" } else { "Launch mode" }
            }
            Page::Model => "Model",
            Page::Effort => {
                rows.push(item("new-effort-default", "Model default", "", "choose", "Let the model choose the reasoning effort."));
                if let Some(model) = self.chosen_model() {
                    rows.extend(model.reasoning.iter().map(|choice| {
                        let description = if choice.title.eq_ignore_ascii_case(&choice.value) { "" } else { choice.value.as_str() };
                        item(&effort_key(&choice.value), &choice.title, description, "choose", format!("{} · {}", model.title, choice.title))
                    }));
                }
                "Reasoning effort"
            }
            Page::Path | Page::ModelId => unreachable!(),
        };
        let headings = if self.page == Page::Options { ("Setting", "Value") } else { ("Choice", "Details") };
        let mut overlay = Overlay::value_menu(&title(step), rows).headed(headings).scoped_to(SCOPE);
        if self.page == Page::Locations {
            let status = options.map(|options| options.locations_status.clone()).unwrap_or_else(|| {
                if self.notice.is_empty() { NewLocationsStatus::Reading } else { NewLocationsStatus::Unavailable(self.notice.clone()) }
            });
            overlay = overlay.with_browser(crate::selector::browser_adapters::locations(
                options.map(|options| options.directory.as_path()), options.map_or(&[], |options| options.locations.as_slice()), &status,
            ));
        }
        if self.page == Page::Model {
            let selected_model = self.model_browser_value();
            let catalog = options.and_then(|options| options.models.as_ref());
            let view = crate::selector::browser_adapters::new_models(&name, catalog, selected_model.as_deref());
            overlay = overlay.with_browser(view);
        }
        let initial = match self.page {
            Page::Options if !self.notice.is_empty() => "new-reload".into(),
            Page::Options => START.into(),
            Page::Locations if options.is_some() => "new-keep".into(),
            Page::Locations => "new-custom".into(),
            Page::Model if self.model_unlisted => "new-model-custom".into(),
            Page::Model => self.model_browser_value().as_deref().map(crate::selector::browser_adapters::new_model_key)
                .unwrap_or_else(|| "new-model-default".into()),
            Page::Effort => self.reasoning.as_deref().map(effort_key).unwrap_or_else(|| "new-effort-default".into()),
            Page::Mode | Page::Prompt => {
                let (choices, current) = if self.page == Page::Mode { (options.and_then(|o| o.modes.as_ref()), &self.mode) }
                    else { (options.and_then(|o| o.prompts.as_ref()), &self.prompt) };
                current.as_deref().or_else(|| choices?.choices.first().map(|row| row.name.as_str()))
                    .map(|name| format!("new-choice:{name}")).unwrap_or_default()
            }
            Page::Path | Page::ModelId => unreachable!(),
        };
        overlay.select_value(selected.unwrap_or(&initial));
        overlay
    }
}

impl UiLoop {
    fn new_launcher_choices(&self) -> Vec<crate::sidebar::model::Offered> {
        self.sidebar.as_ref().map(|panel| panel.launcher_choices()).unwrap_or_else(|| {
            self.terminals.offers().into_iter().map(|offer| crate::sidebar::model::Offered {
                bracket: self.terminals.offer_bracket(&offer.name), name: offer.name, label: offer.label,
            }).collect()
        })
    }

    fn new_launcher_view(&self) -> crate::selector::browser::BrowserView {
        use crate::selector::browser::{BrowserCategory, BrowserRow, BrowserView};
        let mut categories = Vec::new();
        let manage = self.terminals.runtime_manage();
        let workspace = self.workspace_source_label()
            .or_else(|| manage.as_ref().map(|list|list.machine.clone()).filter(|name|!name.is_empty()))
            .unwrap_or_else(||"Current workspace".into());
        let source = self.active_session().and_then(|id|self.sidebar.as_ref().map(|panel|panel.session_label(&id)))
            .filter(|title|!title.is_empty());
        let summary = source.as_ref().map_or_else(||format!("{workspace} · Review before start"),
            |title|format!("From {title} · Source stays open"));
        let mut rows: Vec<(Option<String>, BrowserRow)> = self.new_launcher_choices().into_iter()
            .filter(|offer| !self.terminals.offer_requires_choices(&offer.name)).map(|offer| {
            let host = self.sidebar.as_ref().and_then(|panel| panel.declared_new_host(&offer.name));
            let category = if offer.bracket.is_some() { String::new() } else { if host.is_some() { "Hosts" } else { "Other" }.into() };
            if !category.is_empty() && !categories.iter().any(|item: &BrowserCategory| item.id == category) {
                categories.push(BrowserCategory { id: category.clone(), label: category.clone() });
            }
            let unavailable = if host.is_some() { None } else { self.terminals.offer_unavailable(&offer.name) };
            let runtime = manage.as_ref().and_then(|list|list.rows.iter().find(|row|row.offers.contains(&offer.name)));
            let stepped = runtime.filter(|row|row.step && unavailable.is_some());
            let badge = self.sidebar.as_ref().and_then(|panel| panel.launcher_badge(&offer.name));
            let dest = host.unwrap_or(&workspace).to_owned();
            let provider = self.terminals.offer_provider(&offer.name);
            let terminal=provider.as_deref().is_some_and(crate::sidebar::model::is_terminal);
            let owner = runtime.map(|row| row.label.as_str()).or(host).or(provider.as_deref()).unwrap_or("Unknown").to_owned();
            let mut facts = vec![("Workspace".into(),dest.clone()),("Runtime".into(),owner.clone())];
            if let Some(runtime) = runtime { facts.push(("Setup".into(),runtime.state.clone())); }
            if terminal {
                facts.push(("Terminal".into(),"Opens a shell in this workspace. No conversation is transferred.".into()));
            } else {
                facts.push(("Conversation".into(),"New session. No messages are copied.".into()));
                facts.push(("Tools and approvals".into(),format!("Runtime settings · {owner}")));
            }
            if let Some(title) = source.as_ref() {
                facts.push(("Return".into(),format!("Your draft stays with {title}. Return from the sidebar.")));
            }
            if let Some(group)=self.new_harness_group.as_ref().and_then(|id|self.sidebar.as_ref()?.group(id)) {
                facts.push(("Group".into(),group.label.clone()));
            }
            let group = offer.bracket.map(|bracket| if unavailable.is_some() { String::new() } else { bracket });
            (group, BrowserRow { id: offer.name.clone(), action: offer.name, label: offer.label, facts,
                primary:"Options".into(),cells:vec![if terminal {"Terminal"} else {"New chat"}.into()],
                description:if terminal {format!("Open a shell · {dest}")}else{format!("New chat · {owner} · {dest}")},
                reason: unavailable.unwrap_or_default(), category, enabled: stepped.is_none(),
                step: stepped.map(|row| row.key.clone()), word: stepped.map(|row| row.state.to_lowercase()).unwrap_or_default(),
                badge, ..Default::default() })
        }).collect();
        rows.sort_by_key(|(_, row)| !row.enabled || !row.reason.is_empty());
        let distinct_groups = rows.iter().map(|(g, _)| g.as_deref()).collect::<std::collections::BTreeSet<_>>().len();
        let mut grouped: Vec<BrowserRow> = Vec::new();
        let mut last: Option<Option<String>> = None;
        for (group, row) in rows {
            if last.as_ref().is_none_or(|last| *last != group) && (distinct_groups > 1 || group.is_some()) {
                let heading = match group.as_deref() {
                    Some("shell") => "Terminal",
                    Some("ai") => "AI Runtimes",
                    Some("more") => "More Runtimes",
                    Some("") => "Setup required",
                    Some(other) => other,
                    None => "Other",
                };
                grouped.push(BrowserRow { id: format!("divider:{}", grouped.len()), label: heading.into(), divider: true, ..Default::default() });
            }
            last = Some(group);
            grouped.push(row);
        }
        if let Some(app) = self.sidebar.as_ref().and_then(|panel| panel.ai_manager()) {
            grouped.insert(0, BrowserRow {
                id: MANAGE_AI.into(), action: MANAGE_AI.into(), label: app.label.clone(),
                description: "Install AI tools and configure their commands and presets".into(),
                enabled: true, always: true, primary: "Open".into(), ..Default::default()
            });
        }
        let status = match self.terminals.offers_readiness() {
            crate::terminal_source::OfferReadiness::Ready => String::new(),
            crate::terminal_source::OfferReadiness::Loading => "Reading available runtimes…".into(),
            crate::terminal_source::OfferReadiness::Failed(why) => why,
        };
        let context=self.new_harness_group.as_ref().and_then(|id|self.sidebar.as_ref()?.group(id))
            .map(|group| format!("Chat in {}", group.label)).unwrap_or_default();
        let empty_message = if status.is_empty() { "No matching runtimes".into() } else { status.clone() };
        BrowserView { context, summary, categories, rows: grouped, status,
            columns:vec![crate::selector::browser::BrowserColumn{id:"state".into(),label:"Opens".into(),width:14,priority:0}],
            primary_label: "Continue".into(), secondary: manage.map(|_| ("Install…".into(), INSTALL.into())),
            empty_message, ..Default::default() }
    }

    pub(super) fn change_harness(&mut self){
        if !self.making_admitted(|ui| ui.change_harness()){return;}
        let selected=self.active_session();
        let group=selected.and_then(|selected|self.sidebar.as_ref().and_then(|panel|{
            let mut groups=panel.tree().groups.iter().filter(|g|!g.archived&&g.nodes.iter().any(|n|n.session==selected));
            let group=groups.next()?;groups.next().is_none().then(||group.id.clone())
        }));
        self.open_new_launcher();
        if self.overlay.as_ref().is_some_and(|o|o.in_scope(LAUNCHER_SCOPE)){
            self.new_harness_group=group;
            let view=self.new_launcher_view();self.overlay.as_mut().unwrap().replace_browser(view);
        }
    }

    pub(super) fn retain_create_group(&mut self,group:Option<String>){
        if self.creating {self.creating_group=group;}
        else if let Some(review)=self.create_review.as_mut(){review.group=group;}
        else if let Some(step)=self.offer_step.as_mut(){step.group=group;}
        else if let Some(state)=self.new_session.as_mut(){state.group=group;}
    }

    pub(super) fn place_new_harness_chat(&mut self,group:String,session:crate::sidebar::SessionId){
        match self.source.begin_place_created(group,session) {
            Ok(token)=>self.source_actions.push_back(Asked {token,marks:false,memo:None}),
            Err(error)=>self.transcript.show_warning(&format!("Chat created. Use Add to group on its sidebar row. {error}")),
        }
    }

    pub(super) fn place_new(&mut self) {
        let workspace = self.sidebar.as_ref().and_then(crate::sidebar::panel::SidebarPanel::cursor_workspace);
        self.terminals.place_new(workspace.as_deref());
    }

    pub(super) fn open_new_launcher(&mut self) {
        self.place_new();
        self.show_new_launcher();
    }

    pub(super) fn show_new_launcher(&mut self) {
        if self.creating || self.new_session.as_ref().is_some_and(|state| state.submitted) {
            self.transcript.show_status("A new session is already being created");
            return;
        }
        self.new_harness_group=None;
        self.terminals.read_offers();
        self.refresh_offers_with(true);
        let view = self.new_launcher_view();
        let selected = view.rows.iter().find(|row| row.enabled && !row.always).map(|row| row.action.clone());
        let mut launcher = Overlay::value_menu("New", Vec::new()).with_browser(view).scoped_to(LAUNCHER_SCOPE);
        if let Some(action) = selected { launcher.select_value(&action); }
        self.overlay = Some(launcher);
        self.cancel_closed_new_session();
        self.sides.focus(None);
        self.refocus_sidebar = true;
        self.dirty = true;
    }

    pub(super) fn choose_new_runtime(&mut self, value: &str) {
        if value == MANAGE_AI {
            if let Some(id) = self.sidebar.as_ref().and_then(|panel| panel.ai_manager()).map(|app| app.id.clone()) {
                self.overlay = None;
                self.new_harness_group = None;
                self.begin_app(&id);
            } else {
                self.open_runtimes(None);
            }
            return;
        }
        if value == INSTALL {
            self.open_runtimes(None);
            return;
        }
        let again = value.to_owned();
        if !self.making_admitted(move |ui| ui.choose_new_runtime(&again)){return;}
        self.refresh_offers_with(true);
        let host = self.sidebar.as_ref().and_then(|panel| panel.declared_new_host(value));
        let label = host.map(str::to_owned).or_else(|| self.new_launcher_choices().into_iter().find(|offer| offer.name == value).map(|row| row.label));
        let Some(label) = label else {
            self.open_new_launcher();
            self.transcript.show_warning("The selected runtime is no longer offered");
            return;
        };
        let declared = host.is_some();
        let previous = self.overlay.take();
        if !declared && self.terminals.offer_requires_choices(value) {
            if !self.begin_offer_step(value) {
                self.overlay = previous;
                self.transcript.show_warning("This configuration offer has no available choices");
            }
            if let Some(step)=self.offer_step.as_mut(){step.group=self.new_harness_group.take();}
            return;
        }
        if !declared && self.begin_new_session_options(value) {
            if let Some(state) = self.new_session.as_mut() { state.launcher = previous;state.group=self.new_harness_group.take(); }
            else if self.overlay.is_none() { self.overlay = previous; }
            return;
        }
        let mut state = NewSession::new(value.into(), label);
        state.launcher = previous;
        state.group = self.new_harness_group.take();
        state.default_launch = Some(value.into());
        if declared && self.terminals.offers_readiness() == crate::terminal_source::OfferReadiness::Loading {
            state.notice = "You can start with defaults while 02 reads the runtime settings.".into();
        }
        self.new_session = Some(state);
        self.show_new_session(None);
    }

    fn start_new_launcher_choice(&mut self, value: &str) {
        let again = value.to_owned();
        if !self.making_admitted(move |ui| ui.start_new_launcher_choice(&again)){return;}
        let group = self.new_session.take().and_then(|state| state.group);
        self.terminals.cancel_new_session_options();
        self.overlay = None;
        if let Some(host) = self.sidebar.as_ref().and_then(|panel| panel.declared_new_host(value)).map(str::to_owned) {
            if let Some(bin) = crate::live::declared_bin(&host) {
                self.pending_root_start = group.map(|group| PendingRootStart {
                    group: Some(group),
                    prompt: None,
                    model: None,
                    reasoning: None,
                });
                self.start_root(bin);
            }
            else { self.open_new_launcher(); self.transcript.show_warning("The selected host is no longer declared"); }
        } else if self.terminals.offers().iter().any(|offer| offer.name == value) {
            self.begin_create(value);
            self.retain_create_group(group);
        } else { self.open_new_launcher(); self.transcript.show_warning("The selected runtime is no longer available"); }
    }

    pub(super) fn begin_new_session_options(&mut self, offer: &str) -> bool {
        match self.terminals.begin_new_session_options(offer, None) {
            Ok(false) => false,
            Err(error) => { self.transcript.show_warning(&format!("New: {error}")); self.dirty = true; true }
            Ok(true) => {
                let label = self.terminals.offers().into_iter().find(|row| row.name == offer).map_or_else(|| offer.to_owned(), |row| row.label);
                self.new_session = Some(NewSession::new(offer.into(), label));
                self.show_new_session(None);
                true
            }
        }
    }

    fn show_new_session(&mut self, selected: Option<&str>) {
        let remote = if self.workspace_local_roots() { None } else { self.workspace_source_label() };
        if let Some(state) = self.new_session.as_mut() {
            state.refresh_pending = false;
            self.overlay = Some(state.overlay(selected, remote.as_deref()));
            self.sides.focus(None);
            self.refocus_sidebar = true;
            self.dirty = true;
        }
    }

    fn refresh_new_session(&mut self) {
        let remote = if self.workspace_local_roots() { None } else { self.workspace_source_label() };
        let (Some(state), Some(overlay)) = (&mut self.new_session, &mut self.overlay) else { return };
        state.refresh_pending = false;
        overlay.refresh_value_menu(state.overlay(None, remote.as_deref()));
        self.dirty = true;
    }

    fn host_settings_offer(&self) -> Option<String> {
        let state = self.new_session.as_ref()?;
        let panel = self.sidebar.as_ref()?;
        let host = panel.declared_new_host(&state.offer)?;
        let (name, bin) = self.terminals.offers().into_iter().find_map(|row| {
            self.local_ox_root_bin(&row.name).map(|bin| (row.name, bin))
        })?;
        (crate::live::declared_bin(host)? == bin).then_some(name)
    }

    pub(super) fn poll_new_session_options(&mut self) {
        if self.overlay.as_ref().is_some_and(|overlay| overlay.in_scope(LAUNCHER_SCOPE)) {
            self.refresh_offers();
            let view = self.new_launcher_view();
            if let Some(overlay) = self.overlay.as_mut() {
                if overlay.browser_view() != Some(&view) {
                    overlay.replace_browser(view);
                    self.dirty = true;
                }
            }
        }
        if self.new_session.as_ref().is_none_or(|state| state.submitted) { return; }
        if self.overlay.as_ref().is_none_or(|overlay| !overlay.in_scope(SCOPE)) { self.cancel_closed_new_session(); return; }
        if let Some(offer) = self.host_settings_offer() {
            let result = self.terminals.begin_new_session_options(&offer, None);
            let state = self.new_session.as_mut().expect("active session");
            state.offer = offer;
            match result {
                Ok(true) => {}
                Ok(false) => { state.notice.clear(); state.refresh_pending = true; }
                Err(reason) => { state.notice = reason; state.refresh_pending = true; }
            }
        }
        if self.new_session.as_ref().is_some_and(|state| state.refresh_pending && !matches!(state.page, Page::Path | Page::ModelId))
            && self.overlay.as_ref().is_some_and(|overlay| !overlay.detail_open()) {
            self.refresh_new_session();
        }
        let Some(result) = self.terminals.poll_new_session_options() else { return; };
        let state = self.new_session.as_mut().expect("new options active");
        match result.and_then(|mut options| {
            if options.models.as_ref().is_some_and(|models| models.validate().is_err()) {
                options.models = Some(NewModels { status: NewModelsStatus::Unavailable("Invalid model catalog".into()),
                    native_model_input: false, sdk_source_revision: None,
                    choices: vec![], complete: false, source: "Runtime".into() });
            }
            options.validate().map(|()| options)
        }) {
            Ok(options) => {
                state.default_launch = None;
                if state.options.as_ref().is_none_or(|old| old.token != options.token) {
                    state.prompt = None;
                    if state.mode.as_ref().is_some_and(|name| options.modes.as_ref().is_none_or(|choices|
                        !choices.choices.iter().any(|choice| &choice.name == name))) { state.mode = None; }
                }
                state.directory = Some(options.directory.clone());
                state.options = Some(options);
                state.notice.clear();
            }
            Err(error) => { state.options = None; state.notice = error; }
        }
        let page = state.page;
        if matches!(page, Page::Path | Page::ModelId) || self.overlay.as_ref().is_some_and(Overlay::detail_open) {
            self.new_session.as_mut().expect("active options").refresh_pending=true;
        } else { self.refresh_new_session(); }
    }

    fn read_new_directory(&mut self, directory: Option<PathBuf>) {
        let Some(state) = self.new_session.as_mut() else { return; };
        state.page = Page::Options;
        match self.terminals.begin_new_session_options(&state.offer, directory.as_deref()) {
            Ok(true) => {
                state.options = None;
                state.directory = directory;
                state.prompt = None;
                state.notice.clear();
            }
            Ok(false) => { state.options = None; state.notice = "This workspace no longer offers start options".into(); }
            Err(error) => { state.options = None; state.notice = error; }
        }
        self.show_new_session(Some(DIRECTORY));
    }

    pub(super) fn new_session_back(&mut self) {
        let Some(state) = self.new_session.as_mut() else { return; };
        if state.submitted { return; }
        let selected = match state.page {
            Page::Options => {
                let launcher = state.launcher.take();
                self.new_harness_group=launcher.as_ref().and(state.group.clone());
                self.terminals.cancel_new_session_options();
                self.new_session = None;
                self.overlay = launcher;
                if self.overlay.is_some() { self.sides.focus(None); }
                else { self.focus_sidebar(); }
                self.dirty = true;
                return;
            }
            Page::Path => { state.page = Page::Locations; "new-custom" },
            Page::Prompt => { state.page = Page::Options; "new-prompts" },
            Page::Mode => { state.page = Page::Options; "new-modes" },
            Page::Model => { state.page = Page::Options; "new-models" },
            Page::ModelId => { state.page = Page::Model; "new-model-custom" },
            Page::Effort => { state.page = Page::Options; "new-efforts" },
            Page::Locations => { state.page = Page::Options; DIRECTORY },
        };
        if let Some(parent) = self.overlay.as_mut().and_then(Overlay::take_parent) {
            self.overlay = Some(parent);
            self.dirty = true;
        } else {
            self.show_new_session(Some(selected));
        }
    }

    pub(super) fn new_session_confirm(&mut self, value: &str) {
        let Some(state) = self.new_session.as_mut() else { return; };
        if state.submitted { return; }
        if let Some(path) = value.strip_prefix(PATH).filter(|_| state.page == Page::Path) {
            self.read_new_directory(Some(PathBuf::from(path))); return;
        }
        if let Some(model) = value.strip_prefix(MODEL_ID).filter(|_| state.page == Page::ModelId) {
            match NewModels::validate_native_model_id(model) {
                Ok(()) => {
                    state.model = Some(model.to_owned()); state.model_unlisted = true; state.sdk_model = None; state.reasoning = None;
                    state.page = Page::Options; state.notice.clear();
                    self.show_new_session(Some("new-models"));
                }
                Err(reason) => {
                    if let Some(overlay) = self.overlay.as_mut() { overlay.input_notice(reason); }
                    self.dirty = true;
                }
            }
            return;
        }
        let from = state.page;
        match value {
            DIRECTORY => state.page = Page::Locations,
            "new-keep" => state.page = Page::Options,
            "new-custom" => state.page = Page::Path,
            "new-prompts" => state.page = Page::Prompt,
            "new-modes" => state.page = Page::Mode,
            "new-models" => state.page = Page::Model,
            "new-model-custom" if state.page == Page::Model => state.page = Page::ModelId,
            "new-efforts" if state.reasoning.is_some() || state.chosen_model().is_some_and(|model| !model.reasoning.is_empty()) => state.page = Page::Effort,
            "new-model-default" if state.page == Page::Model => {
                state.model = None; state.model_unlisted = false; state.sdk_model = None; state.reasoning = None; state.page = Page::Options;
            }
            "new-effort-default" if state.page == Page::Effort => { state.reasoning = None; state.page = Page::Options; }
            "new-current" => { self.read_new_directory(None); return; }
            "new-reload" => { let directory = state.directory.clone(); self.read_new_directory(directory); return; }
            START => {
                if let Some(value) = state.default_launch.clone() {
                    self.start_new_launcher_choice(&value);
                    return;
                }
                if state.options.is_none() { return; }
                let selection = match state.selection() {
                    Ok(selection) => selection,
                    Err(reason) => { state.notice = reason; self.show_new_session(None); return; },
                };
                let offer = state.offer.clone();
                let label = state.label.clone();
                let directory = state.directory.clone();
                let opening = directory.as_ref().filter(|path| !path.as_os_str().is_empty())
                    .map_or_else(|| format!("Starting {label}…"), |path| format!("Starting {label} in {}…", path.display()));
                let group = state.group.clone();
                let again = value.to_owned();
                if !self.bind_admitted() || !self.making_admitted(move |ui| ui.new_session_confirm(&again)) { return; }
                if let Some(bin) = self.local_ox_root_bin(&offer) {
                    let prompt = match selection.prompt.as_deref() {
                        Some(name) => match self.terminals.read_new_session_prompt(&offer, name) {
                            Ok(prompt) => prompt,
                            Err(reason) => {
                                if let Some(state) = self.new_session.as_mut() {
                                    state.notice = reason;
                                    self.show_new_session(None);
                                }
                                return;
                            }
                        },
                        None => None,
                    };
                    let (model, reasoning) = match selection.sdk_model {
                        Some(sdk) => (Some(format!("{}/{}", sdk.provider, sdk.model)), sdk.reasoning),
                        None => (selection.model, selection.reasoning),
                    };
                    self.new_session = None;
                    self.overlay = None;
                    self.terminals.cancel_new_session_options();
                    self.pending_root_start = Some(PendingRootStart { group, prompt, model, reasoning });
                    self.begin_selection(SelectionTarget::New { bin, cwd: directory, launch: None });
                    if self.selection.is_none() {
                        self.pending_root_start = None;
                    } else {
                        self.transcript.show_status(&format!("{opening} · Esc cancels · Typed keys are held"));
                    }
                    return;
                }
                let (cols, rows) = self.native_size();
                match self.terminals.begin_new_session(&offer, &selection, cols, rows) {
                    Ok(()) => {
                        self.creating_group=self.new_session.as_ref().and_then(|s|s.group.clone());
                        self.new_session.as_mut().expect("active").submitted = true;
                        self.overlay = None;
                        self.creating = true;
                        self.making.push_back(Instant::now());
                        self.transcript.show_status(&opening);
                        self.dirty = true;
                        return;
                    }
                    Err(error) => {
                        let state = self.new_session.as_mut().expect("active");
                        state.options = None;
                        state.notice = error;
                        self.show_new_session(None);
                        return;
                    }
                }
            }
            _ if value.starts_with("new-location:") => {
                let directory = state.options.as_ref().and_then(|options| options.locations.iter().find(|row| location_key(&row.directory) == value))
                    .map(|row| row.directory.clone());
                if let Some(directory) = directory { self.read_new_directory(Some(directory)); }
                return;
            }
            _ if value.starts_with("new-model:") && state.page == Page::Model => {
                let model = state.options.as_ref().and_then(|options| options.models.as_ref())
                    .filter(|catalog| catalog.status == NewModelsStatus::Ready)
                    .and_then(|catalog| catalog.choices.iter().find(|choice|
                        crate::selector::browser_adapters::new_model_key(&choice.selection_value()) == value)
                        .map(|choice| (choice.clone(), catalog.sdk_source_revision.clone())));
                if let Some((model, revision)) = model {
                    if state.model_browser_value().as_deref() != Some(model.selection_value().as_str()) { state.reasoning = None; }
                    if let Some(provider) = model.sdk_provider {
                        let Some(source_revision) = revision else { return; };
                        state.sdk_model = Some(crate::terminal_source::NewSdkModelSelection {
                            provider, model: model.model, source_revision, reasoning: None });
                        state.model = None;
                    } else { state.model = Some(model.model); state.sdk_model = None; }
                    state.model_unlisted = false; state.page = Page::Options;
                }
            }
            _ if value.starts_with("new-effort:") && state.page == Page::Effort => {
                if let Some(reasoning) = state.chosen_model().and_then(|model| model.reasoning.iter()
                    .find(|choice| effort_key(&choice.value) == value)).map(|choice| choice.value.clone()) {
                    state.reasoning = Some(reasoning); state.page = Page::Options;
                }
            }
            _ if value.starts_with("new-choice:") => {
                let choices = state.options.as_ref().and_then(|options| if state.page == Page::Prompt { options.prompts.as_ref() } else { options.modes.as_ref() });
                let choice = value.strip_prefix("new-choice:")
                    .and_then(|name| choices?.choices.iter().find(|choice| choice.name == name));
                if let Some(choice) = choice {
                    if state.page == Page::Prompt { state.prompt = Some(choice.name.clone()); }
                    else { state.mode = Some(choice.name.clone()); }
                    state.page = Page::Options;
                }
            }
            _ => return,
        }
        let selected = match (from, state.page) {
            (Page::Model, Page::Options) => Some("new-models"),
            (Page::Locations, Page::Options) => Some(DIRECTORY),
            (Page::Prompt, Page::Options) => Some("new-prompts"),
            (Page::Mode, Page::Options) => Some("new-modes"),
            (Page::Effort, Page::Options) => Some("new-efforts"),
            _ => None,
        };
        let origin = if state.page == Page::Options { None } else { self.prev_overlay.setup_row(value) };
        let parent = if matches!(state.page, Page::Path | Page::ModelId) { self.overlay.take() } else { None };
        self.show_new_session(selected);
        if let Some(overlay) = &mut self.overlay {
            overlay.open_at(origin);
            if let Some(parent) = parent { overlay.set_parent(parent); }
        }
    }

    pub(super) fn finish_new_session_creation(&mut self, error: Option<&str>) {
        if self.new_session.as_ref().is_none_or(|state| !state.submitted) { return; }
        if let Some(error) = error {
            let state = self.new_session.as_mut().expect("submitted options");
            state.submitted = false;
            state.options = None;
            state.notice = error.into();
            self.show_new_session(Some("new-reload"));
        } else { self.new_session = None; }
    }

    pub(super) fn cancel_closed_new_session(&mut self) {
        if self.new_session.as_ref().is_some_and(|state| !state.submitted) {
            self.new_session = None;
            self.terminals.cancel_new_session_options();
        }
    }
}
