//! The app's state and its frame loop. Each frame drains the backend's
//! messages, starts the loads that are due, and draws: the project sidebar,
//! the page (home, project or chat), the chat's Details rail and any open
//! dialog. The pages live in their own modules as `impl App` blocks.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, Stroke};
use serde_json::{Value, json};

use crate::api::{
    self, ApiError, ApiResult, ChangeEvent, Conversation, DaemonDetails, Models, Project,
    ProjectEnvelope, ProjectList, ProjectSummary, SessionEnvelope, SessionList, SessionView,
    TurnSettings,
};
use crate::backend::{Backend, Cmd, Config, DaemonState, Method, Msg};
use crate::markdown::{Doc, Fade};
use crate::model::loader::{Coalesced, Poll};
use crate::prefs::{self, Prefs};
use crate::theme::{self, palette, radius, size};
use crate::widgets::{self, Button, Size, Tone, Variant};

/// What a request was for, so its answer lands in the right place.
#[derive(Clone, Debug)]
pub enum Tag {
    Projects,
    Sessions,
    DaemonDetails,
    Project(String),
    AddProject(String),
    RemoveProject,
    Conversation(String),
    AgentModels,
    SessionModels(String),
    SetSettings(String),
    CreateSession,
    EndSession,
    Send(String),
    Interrupt(String),
    Resolve { session: String, activity: String },
}

/// Project and chat pages remember which project-list version was current
/// when they opened, so a list from before (such as one racing a fresh add)
/// does not count as the project having gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Home,
    Project {
        id: String,
        since: u64,
    },
    Session {
        project_id: String,
        id: String,
        since: u64,
    },
}

impl View {
    pub fn project_id(&self) -> Option<&str> {
        match self {
            View::Home => None,
            View::Project { id, .. } => Some(id),
            View::Session { project_id, .. } => Some(project_id),
        }
    }
}

pub struct Notice {
    pub tone: Tone,
    pub message: String,
    /// A concrete next step from the daemon.
    pub fix: Option<String>,
    /// What the notice is about, e.g. the folder that was picked.
    pub subject: Option<String>,
}

pub struct ProjectDetail {
    pub id: String,
    pub project: Option<Project>,
    pub error: Option<String>,
}

pub enum DialogKind {
    RemoveProject { id: String, name: String },
    EndChat { session_id: String, title: String },
}

pub struct Dialog {
    pub kind: DialogKind,
    pub busy: bool,
    pub error: Option<String>,
}

pub struct NewChat {
    pub prompt: String,
    pub harness: String,
    pub settings: TurnSettings,
    pub starting: bool,
    pub error: Option<String>,
}

/// The open chat's state.
pub struct Chat {
    pub session_id: String,
    pub conversation: Option<Conversation>,
    pub error: Option<String>,
    pub loader: Coalesced,
    pub models: Option<Models>,
    pub models_key: Option<String>,
    /// A settings pick, shown until the next snapshot (or a failure) replaces it.
    pub pending: Option<TurnSettings>,
    pub reported_key: String,
    pub draft: String,
    pub sending: bool,
    pub stopping: bool,
    pub composer_error: Option<String>,
    /// Activity id → the option being sent.
    pub deciding: HashMap<String, String>,
    pub approval_errors: HashMap<String, String>,
    /// Activities whose output is expanded.
    pub open_details: HashSet<String>,
    /// An activity the rail asked to scroll to.
    pub jump: Option<String>,
    pub flash: Option<(String, f64)>,
    /// Parsed replies by message id: (revision, text length, doc).
    pub docs: HashMap<String, (u64, usize, Arc<Doc>)>,
    pub fades: HashMap<String, Fade>,
    pub closed_sections: HashSet<&'static str>,
}

impl Chat {
    fn new(session_id: String) -> Self {
        let mut loader = Coalesced::new(Duration::from_millis(100));
        loader.request();
        Self {
            session_id,
            conversation: None,
            error: None,
            loader,
            models: None,
            models_key: None,
            pending: None,
            reported_key: String::new(),
            draft: String::new(),
            sending: false,
            stopping: false,
            composer_error: None,
            deciding: HashMap::new(),
            approval_errors: HashMap::new(),
            open_details: HashSet::new(),
            jump: None,
            flash: None,
            docs: HashMap::new(),
            fades: HashMap::new(),
            closed_sections: HashSet::new(),
        }
    }

    /// The settings to show: a pending pick, else what the daemon reported.
    pub fn settings(&self) -> TurnSettings {
        self.pending
            .clone()
            .or_else(|| self.conversation.as_ref().and_then(|c| c.settings.clone()))
            .unwrap_or_default()
    }

    fn set_conversation(&mut self, conversation: Conversation, now: f64) {
        for message in &conversation.messages {
            if message.role != "assistant" {
                continue;
            }
            if message.streaming {
                self.fades
                    .entry(message.id.clone())
                    .or_default()
                    .observe(message.text.len(), now);
            } else {
                self.fades.remove(&message.id);
            }
            let stale = self
                .docs
                .get(&message.id)
                .is_none_or(|(rev, len, _)| *rev != message.revision || *len != message.text.len());
            if stale {
                let doc = Arc::new(Doc::parse(&message.text));
                self.docs.insert(
                    message.id.clone(),
                    (message.revision, message.text.len(), doc),
                );
            }
        }
        let key = serde_json::to_string(&conversation.settings).unwrap_or_default();
        if key != self.reported_key {
            self.reported_key = key;
            self.pending = None;
        }
        self.conversation = Some(conversation);
        self.error = None;
    }
}

/// Development aids, from the environment: a screenshot after a delay, and
/// a page to open first. Used to check the UI without clicking through it.
struct DevHooks {
    screenshot: Option<PathBuf>,
    screenshot_after: f64,
    screenshot_requested: bool,
    exit_after_screenshot: bool,
    open: Option<String>,
    /// Clicks to feed into egui's input, one a second from 4 s: (x, y).
    clicks: Vec<egui::Pos2>,
    /// A click pressed last frame, to release this frame.
    releasing: Option<egui::Pos2>,
    clicked: usize,
}

/// `AORS_DESKTOP_CLICKS`: `x,y;x,y;...` in points.
fn parse_clicks(value: &str) -> Vec<egui::Pos2> {
    value
        .split(';')
        .filter_map(|pair| {
            let (x, y) = pair.split_once(',')?;
            Some(egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?))
        })
        .collect()
}

pub struct App {
    pub backend: Backend<Tag>,
    pub prefs: Prefs,
    prefs_path: PathBuf,
    prefs_dirty: bool,
    pub daemon: DaemonState,
    pub daemon_details: Option<Result<DaemonDetails, String>>,
    pub restarting: bool,

    pub projects: Vec<ProjectSummary>,
    pub projects_loading: bool,
    pub projects_error: Option<String>,
    projects_version: u64,
    projects_loader: Coalesced,
    /// A project just added: open it once a list that has it arrives.
    pending_open: Option<String>,

    /// Every project's chats, newest first.
    pub sessions: Vec<SessionView>,
    sessions_loader: Coalesced,

    pub view: View,
    pub adding: bool,
    pub notice: Option<Notice>,
    pub project_detail: Option<ProjectDetail>,
    pub dialog: Option<Dialog>,
    pub new_chat: NewChat,
    pub agent_models: Option<Models>,
    agent_models_key: Option<String>,
    pub chat: Option<Chat>,
    pub folder_error: Option<String>,
    /// The project of the page last shown, so the sidebar opens a new one.
    pub last_active_project: Option<String>,

    dev: DevHooks,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config) -> Self {
        theme::install(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        crate::highlight::warm_up();
        let prefs_path = Prefs::path(&config.home);
        let prefs = Prefs::load(&prefs_path);
        let backend = Backend::start(cc.egui_ctx.clone(), config);
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let dev = DevHooks {
            screenshot: env("AORS_DESKTOP_SCREENSHOT").map(PathBuf::from),
            screenshot_after: env("AORS_DESKTOP_SCREENSHOT_AFTER")
                .and_then(|v| v.parse().ok())
                .unwrap_or(3.0),
            screenshot_requested: false,
            exit_after_screenshot: env("AORS_DESKTOP_EXIT_AFTER_SCREENSHOT").is_some(),
            open: env("AORS_DESKTOP_OPEN"),
            clicks: env("AORS_DESKTOP_CLICKS")
                .map(|v| parse_clicks(&v))
                .unwrap_or_default(),
            releasing: None,
            clicked: 0,
        };
        Self {
            backend,
            prefs,
            prefs_path,
            prefs_dirty: false,
            daemon: DaemonState::Starting,
            daemon_details: None,
            restarting: false,
            projects: Vec::new(),
            projects_loading: true,
            projects_error: None,
            projects_version: 0,
            projects_loader: Coalesced::new(Duration::ZERO),
            pending_open: None,
            sessions: Vec::new(),
            sessions_loader: Coalesced::new(Duration::from_millis(250)),
            view: View::Home,
            adding: false,
            notice: None,
            project_detail: None,
            dialog: None,
            new_chat: NewChat {
                prompt: String::new(),
                harness: "claude-code".into(),
                settings: TurnSettings::default(),
                starting: false,
                error: None,
            },
            agent_models: None,
            agent_models_key: None,
            chat: None,
            folder_error: None,
            last_active_project: None,
            dev,
        }
    }

    pub fn request(&self, tag: Tag, method: Method, path: impl Into<String>, body: Option<Value>) {
        self.backend.send(Cmd::Request {
            tag,
            method,
            path: path.into(),
            body,
        });
    }

    pub fn mark_prefs_dirty(&mut self) {
        self.prefs_dirty = true;
    }

    // ── Navigation ──

    pub fn go_home(&mut self) {
        self.notice = None;
        self.view = View::Home;
    }

    pub fn open_project(&mut self, id: &str) {
        self.view = View::Project {
            id: id.to_owned(),
            since: self.projects_version,
        };
    }

    pub fn open_session(&mut self, project_id: &str, id: &str) {
        self.notice = None;
        self.view = View::Session {
            project_id: project_id.to_owned(),
            id: id.to_owned(),
            since: self.projects_version,
        };
    }

    pub fn project(&self) -> Option<&ProjectSummary> {
        let id = self.view.project_id()?;
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn session(&self, id: &str) -> Option<&SessionView> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn refresh_sessions(&mut self) {
        self.sessions_loader.request();
    }

    pub fn add_project(&mut self) {
        if self.daemon.is_ready() && !self.adding {
            self.backend.send(Cmd::PickFolder);
        }
    }

    pub fn open_folder(&mut self, folder: &str) {
        self.folder_error = None;
        self.backend.send(Cmd::OpenPath(folder.to_owned()));
    }

    // ── The frame's bookkeeping ──

    fn pump(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        while let Some(msg) = self.backend.try_recv() {
            match msg {
                Msg::Daemon(state) => self.on_daemon(state),
                Msg::Event(event) => self.on_event(&event),
                Msg::Response { tag, epoch, result } => self.on_response(tag, epoch, result, now),
                Msg::FolderPicked(Some(path)) => {
                    self.adding = true;
                    self.notice = None;
                    self.request(
                        Tag::AddProject(path.clone()),
                        Method::Post,
                        "/api/v1/projects",
                        Some(json!({ "path": path })),
                    );
                }
                Msg::FolderPicked(None) => {}
                Msg::OpenFailed(message) => self.folder_error = Some(message),
            }
        }

        // Leave a page once a list loaded after it opened no longer has its
        // project (removed here or elsewhere). Chats are never deleted, only ended.
        let since = match &self.view {
            View::Home => None,
            View::Project { since, .. } | View::Session { since, .. } => Some(*since),
        };
        if let Some(since) = since
            && !self.projects_loading
            && self.project().is_none()
            && self.projects_version > since
        {
            self.view = View::Home;
        }

        // The open chat's state follows the view.
        let session_id = match &self.view {
            View::Session { id, .. } => Some(id.clone()),
            _ => None,
        };
        if self.chat.as_ref().map(|c| &c.session_id) != session_id.as_ref() {
            self.chat = session_id.map(Chat::new);
            self.folder_error = None;
        }

        // The project page's details follow the view too.
        if let View::Project { id, .. } = &self.view
            && self.project_detail.as_ref().is_none_or(|d| &d.id != id)
        {
            let id = id.clone();
            self.project_detail = Some(ProjectDetail {
                id: id.clone(),
                project: None,
                error: None,
            });
            if self.daemon.is_ready() {
                self.request(
                    Tag::Project(id.clone()),
                    Method::Get,
                    api::project_path(&id),
                    None,
                );
            }
        }

        self.poll_loads(ctx);
    }

    fn poll_loads(&mut self, ctx: &egui::Context) {
        let Some(epoch) = self.daemon.epoch() else {
            return;
        };
        let now = Instant::now();
        let wait = |ctx: &egui::Context, poll: Poll| match poll {
            Poll::Start => true,
            Poll::Wait(after) => {
                ctx.request_repaint_after(after);
                false
            }
            Poll::Idle => false,
        };
        if wait(ctx, self.projects_loader.poll(now)) {
            self.request(Tag::Projects, Method::Get, "/api/v1/projects", None);
        }
        if wait(ctx, self.sessions_loader.poll(now)) {
            self.request(Tag::Sessions, Method::Get, "/api/v1/sessions", None);
        }
        if let Some(chat) = self.chat.as_mut()
            && wait(ctx, chat.loader.poll(now))
        {
            let id = chat.session_id.clone();
            self.request(
                Tag::Conversation(id.clone()),
                Method::Get,
                format!("{}/conversation", api::session_path(&id)),
                None,
            );
        }

        // Model catalogs, loaded again when what they depend on changes.
        if matches!(self.view, View::Project { .. }) {
            let key = format!("{epoch}|{}", self.sessions.len());
            if self.agent_models_key.as_ref() != Some(&key) {
                self.agent_models_key = Some(key);
                self.request(
                    Tag::AgentModels,
                    Method::Get,
                    "/api/v1/agents/claude-code/models",
                    None,
                );
            }
        }
        if let Some(chat) = self.chat.as_mut() {
            let controller = chat
                .conversation
                .as_ref()
                .map_or("", |c| c.controller.as_str());
            let key = format!("{epoch}|{controller}|{}", chat.reported_key);
            if chat.models_key.as_ref() != Some(&key) {
                chat.models_key = Some(key);
                let id = chat.session_id.clone();
                self.request(
                    Tag::SessionModels(id.clone()),
                    Method::Get,
                    format!("{}/conversation/models", api::session_path(&id)),
                    None,
                );
            }
        }
    }

    fn on_daemon(&mut self, state: DaemonState) {
        self.restarting = false;
        let was = self.daemon.epoch();
        self.daemon = state;
        let now = self.daemon.epoch();
        if now == was {
            return;
        }
        // A stopped or restarted daemon's lists are dropped, not shown as current.
        self.projects_loader.reset();
        self.sessions_loader.reset();
        self.sessions.clear();
        self.projects_loading = true;
        self.daemon_details = None;
        self.agent_models_key = None;
        if let Some(chat) = self.chat.as_mut() {
            chat.loader.reset();
            chat.models_key = None;
        }
        if now.is_some() {
            self.projects_loader.request();
            self.sessions_loader.request();
            if let Some(chat) = self.chat.as_mut() {
                chat.loader.request();
            }
            self.project_detail = None;
            self.request(Tag::DaemonDetails, Method::Get, "/api/v1/daemon", None);
        }
    }

    fn on_event(&mut self, event: &ChangeEvent) {
        if event.kind.starts_with("project_") {
            self.projects_loader.request();
            self.sessions_loader.request();
        }
        if event.kind.starts_with("session_") {
            self.sessions_loader.request();
        }
        if let View::Project { id, .. } = &self.view
            && &event.project_id == id
            && event.kind != "project_removed"
        {
            let id = id.clone();
            self.request(
                Tag::Project(id.clone()),
                Method::Get,
                api::project_path(&id),
                None,
            );
        }
        if let Some(chat) = self.chat.as_mut()
            && event.session_id.as_deref() == Some(chat.session_id.as_str())
        {
            chat.loader.request();
        }
    }

    fn on_response(&mut self, tag: Tag, epoch: u64, result: ApiResult, now: f64) {
        let current = self.daemon.epoch() == Some(epoch);
        match tag {
            Tag::Projects => {
                self.projects_loader.finished();
                if !current {
                    return;
                }
                match api::parse::<ProjectList>(result) {
                    Ok(list) => {
                        self.projects = list.projects;
                        self.projects_version += 1;
                        self.projects_error = None;
                        let ids: Vec<&str> = self.projects.iter().map(|p| p.id.as_str()).collect();
                        if self.prefs.keep_only(&ids) {
                            self.prefs_dirty = true;
                        }
                        if let Some(id) = self.pending_open.take() {
                            if self.projects.iter().any(|p| p.id == id) {
                                self.open_project(&id);
                            } else {
                                self.pending_open = Some(id);
                            }
                        }
                        if let Some(open) = self.dev.open.take() {
                            self.dev_open(&open);
                        }
                    }
                    Err((_, error)) => self.projects_error = Some(error.message),
                }
                self.projects_loading = false;
            }
            Tag::Sessions => {
                self.sessions_loader.finished();
                if current && let Ok(list) = api::parse::<SessionList>(result) {
                    self.sessions = list.sessions;
                    if self.projects_version > 0
                        && let Some(open) = self.dev.open.take()
                    {
                        self.dev_open(&open);
                    }
                }
            }
            Tag::DaemonDetails => {
                if current {
                    self.daemon_details = Some(match api::parse::<DaemonDetails>(result) {
                        Ok(details) => Ok(details),
                        Err((status, e)) if e.message.is_empty() => {
                            Err(format!("The daemon answered {status}."))
                        }
                        Err((_, e)) => Err(format!("{} ({})", e.message, e.code)),
                    });
                }
            }
            Tag::Project(id) => {
                if let Some(detail) = self.project_detail.as_mut().filter(|d| d.id == id) {
                    match api::parse::<ProjectEnvelope>(result) {
                        Ok(envelope) => {
                            detail.project = Some(envelope.project);
                            detail.error = None;
                        }
                        Err((404, _)) => {}
                        Err((_, error)) => detail.error = Some(error.message),
                    }
                }
            }
            Tag::AddProject(path) => {
                self.adding = false;
                match api::parse::<ProjectEnvelope>(result) {
                    Ok(envelope) => {
                        self.pending_open = Some(envelope.project.id);
                        self.projects_loader.request();
                    }
                    Err((_, error)) => self.add_failed(error, path),
                }
            }
            Tag::RemoveProject => {
                let ok = matches!(result, Ok(_) | Err((404, _)));
                if ok {
                    self.dialog = None;
                    self.projects_loader.request();
                    self.go_home();
                } else if let (Some(dialog), Err((_, error))) = (self.dialog.as_mut(), result) {
                    dialog.busy = false;
                    dialog.error = Some(error.message);
                }
            }
            Tag::Conversation(id) => {
                let Some(chat) = self.chat.as_mut().filter(|c| c.session_id == id) else {
                    return;
                };
                chat.loader.finished();
                if !current {
                    return;
                }
                match api::parse::<Conversation>(result) {
                    Ok(conversation) => chat.set_conversation(conversation, now),
                    Err((_, error)) => chat.error = Some(error.message),
                }
            }
            Tag::AgentModels => {
                if let Ok(models) = api::parse::<Models>(result) {
                    self.agent_models = Some(models);
                }
            }
            Tag::SessionModels(id) => {
                if let Some(chat) = self.chat.as_mut().filter(|c| c.session_id == id)
                    && let Ok(models) = api::parse::<Models>(result)
                {
                    chat.models = Some(models);
                }
            }
            Tag::SetSettings(id) => {
                if let (Some(chat), Err((_, error))) =
                    (self.chat.as_mut().filter(|c| c.session_id == id), result)
                {
                    chat.pending = None;
                    chat.composer_error = Some(error.message);
                }
            }
            Tag::CreateSession => {
                self.new_chat.starting = false;
                match api::parse::<SessionEnvelope>(result) {
                    Ok(envelope) => {
                        self.new_chat.prompt.clear();
                        self.sessions_loader.request();
                        let session = envelope.session;
                        self.open_session(&session.project_id, &session.id);
                    }
                    Err((_, error)) => self.new_chat.error = Some(error.message),
                }
            }
            Tag::EndSession => match result {
                Ok(_) => self.dialog = None,
                Err((_, error)) => {
                    if let Some(dialog) = self.dialog.as_mut() {
                        dialog.busy = false;
                        dialog.error = Some(error.message);
                    }
                }
            },
            Tag::Send(id) => {
                if let Some(chat) = self.chat.as_mut().filter(|c| c.session_id == id) {
                    chat.sending = false;
                    match result {
                        Ok(_) => chat.draft.clear(),
                        Err((_, error)) => chat.composer_error = Some(error.message),
                    }
                }
            }
            Tag::Interrupt(id) => {
                if let Some(chat) = self.chat.as_mut().filter(|c| c.session_id == id) {
                    chat.stopping = false;
                    if let Err((_, error)) = result
                        && error.code != "CHAT_NO_ACTIVE_TURN"
                    {
                        chat.composer_error = Some(error.message);
                    }
                }
            }
            Tag::Resolve { session, activity } => {
                if let (Some(chat), Err((_, error))) = (
                    self.chat.as_mut().filter(|c| c.session_id == session),
                    result,
                ) {
                    chat.deciding.remove(&activity);
                    chat.approval_errors.insert(activity, error.message);
                }
            }
        }
    }

    fn add_failed(&mut self, error: ApiError, path: String) {
        if error.code == "PATH_ALREADY_REGISTERED"
            && let Some(existing) = error.detail("existingProjectId")
        {
            let existing = existing.to_owned();
            self.open_project(&existing);
            self.notice = Some(Notice {
                tone: Tone::Info,
                message: "This folder is already a project.".into(),
                fix: None,
                subject: None,
            });
            return;
        }
        self.notice = Some(Notice {
            tone: Tone::Error,
            fix: error.detail("suggestedFix").map(str::to_owned),
            message: error.message,
            subject: Some(path),
        });
    }

    /// `AORS_DESKTOP_OPEN`: `project:<id>`, `session:<id>` or `session:latest`.
    fn dev_open(&mut self, target: &str) {
        if let Some(id) = target.strip_prefix("project:") {
            self.open_project(id);
        } else if let Some(id) = target.strip_prefix("session:") {
            let session = if id == "latest" {
                self.sessions.first()
            } else {
                self.sessions.iter().find(|s| s.id == id)
            };
            match session.map(|s| (s.project_id.clone(), s.id.clone())) {
                Some((project, id)) => self.open_session(&project, &id),
                // The sessions list may come after the projects list.
                None => self.dev.open = Some(target.to_owned()),
            }
        }
    }

    // ── Drawing helpers shared by the pages ──

    /// The page's 36px topbar: the sidebar's show button while it is hidden,
    /// then `left`; `right` sits at the far end.
    pub fn header(
        &mut self,
        ui: &mut egui::Ui,
        left: impl FnOnce(&mut Self, &mut egui::Ui),
        right: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let p = palette();
        let sidebar_open = self.prefs.sidebar_open;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0_f32, p.border),
        );
        let inner = rect.shrink2(egui::vec2(0.0, 4.0));
        let left_pad = if sidebar_open { 16.0 } else { 6.0 };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    inner.min + egui::vec2(left_pad, 0.0),
                    inner.max - egui::vec2(8.0, 0.0),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.spacing_mut().item_spacing.x = 8.0;
        if !sidebar_open {
            let shortcut = shortcut_label();
            if child
                .add(
                    Button::icon(Variant::Quiet, Size::IconSm, crate::icons::Icon::PanelLeft)
                        .tooltip(format!("Show sidebar ({shortcut})")),
                )
                .clicked()
            {
                self.toggle_sidebar();
            }
        }
        child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            right(self, ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                left(self, ui);
            });
        });
    }

    /// The center column under a header: scrolls, centred, at most 640 wide.
    pub fn page_body(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        add: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width();
                let column = (width - 48.0).clamp(0.0, 640.0);
                let side = ((width - column) / 2.0).max(0.0);
                ui.add_space(40.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width(column);
                        ui.spacing_mut().item_spacing.y = 24.0;
                        if let Some(notice) = self.notice.as_ref()
                            && notice_banner(ui, notice)
                        {
                            self.notice = None;
                        }
                        add(self, ui);
                    });
                });
                ui.add_space(40.0);
            });
    }

    pub fn toggle_sidebar(&mut self) {
        self.prefs.sidebar_open = !self.prefs.sidebar_open;
        self.prefs_dirty = true;
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.as_ref() else {
            return;
        };
        let p = palette();
        let (title, description, confirm, busy_label) = match &dialog.kind {
            DialogKind::RemoveProject { name, .. } => (
                format!("Remove {name}?"),
                "Orchestrator stops tracking this project. The folder and its files stay where they are, and you can add it again later.",
                "Remove project",
                "Removing…",
            ),
            DialogKind::EndChat { title, .. } => (
                format!("End “{title}”?"),
                "The agent stops, along with anything it is doing. The conversation stays here, but you cannot send to it again.",
                "End chat",
                "Ending…",
            ),
        };
        let busy = dialog.busy;
        let error = dialog.error.clone();
        let mut close = false;
        let mut confirmed = false;
        let modal = egui::Modal::new(egui::Id::new("dialog"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(
                Frame::new()
                    .fill(p.popover)
                    .stroke(Stroke::new(1.0_f32, p.border_overlay))
                    .corner_radius(CornerRadius::same(radius::PANEL))
                    .inner_margin(Margin::same(24)),
            )
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                widgets::para(ui, title, theme::semibold(size::SUBTITLE), p.foreground);
                widgets::para(ui, description, theme::sans(size::BODY), p.muted_foreground);
                if let Some(error) = &error {
                    ui.add_space(8.0);
                    widgets::error_line(ui, error);
                }
                ui.add_space(16.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let label = if busy { busy_label } else { confirm };
                    if ui
                        .add(Button::text(Variant::Destructive, Size::Sm, label).enabled(!busy))
                        .clicked()
                    {
                        confirmed = true;
                    }
                    if ui
                        .add(Button::text(Variant::Secondary, Size::Sm, "Cancel").enabled(!busy))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        if modal.should_close() && !busy {
            close = true;
        }
        if close {
            self.dialog = None;
            return;
        }
        if confirmed {
            let dialog = self.dialog.as_mut().unwrap();
            dialog.busy = true;
            dialog.error = None;
            match &dialog.kind {
                DialogKind::RemoveProject { id, .. } => {
                    let id = id.clone();
                    self.request(
                        Tag::RemoveProject,
                        Method::Delete,
                        api::project_path(&id),
                        None,
                    );
                }
                DialogKind::EndChat { session_id, .. } => {
                    let id = session_id.clone();
                    self.request(
                        Tag::EndSession,
                        Method::Delete,
                        api::session_path(&id),
                        None,
                    );
                }
            }
        }
    }

    fn dev_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.dev.screenshot.clone() else {
            return;
        };
        let now = ctx.input(|i| i.time);
        if !self.dev.screenshot_requested {
            if now >= self.dev.screenshot_after {
                self.dev.screenshot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            } else if self.dev.screenshot_after - now < 1.0 {
                // Let animations settle into the frames before the capture.
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(
                    self.dev.screenshot_after - now - 1.0,
                ));
            }
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            if let Err(err) = save_png(&path, &image) {
                eprintln!("aors-desktop: could not save the screenshot: {err}");
            }
            self.dev.screenshot = None;
            if self.dev.exit_after_screenshot {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        if ctx.input_mut(|i| {
            i.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::B,
            ))
        }) {
            self.toggle_sidebar();
        }
        let p = palette();

        if self.prefs.sidebar_open {
            egui::SidePanel::left("sidebar")
                .exact_width(240.0)
                .resizable(false)
                .frame(Frame::new().fill(p.sidebar))
                .show(ctx, |ui| self.sidebar(ui));
        }

        let in_chat = matches!(self.view, View::Session { .. }) && self.chat_session().is_some();
        if in_chat && self.prefs.inspector_open {
            let central = ctx.available_rect().width();
            let max = prefs::INSPECTOR_MAX_WIDTH
                .min(central * 0.45)
                .max(prefs::INSPECTOR_MIN_WIDTH);
            let panel = egui::SidePanel::right("inspector")
                .resizable(true)
                .default_width(self.prefs.inspector_width.min(max))
                .width_range(prefs::INSPECTOR_MIN_WIDTH..=max)
                .frame(Frame::new().fill(p.background))
                .show(ctx, |ui| self.inspector(ui));
            let width = prefs::clamp_width(panel.response.rect.width());
            if (width - self.prefs.inspector_width).abs() >= 1.0 {
                self.prefs.inspector_width = width;
                self.prefs_dirty = true;
            }
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.background))
            .show(ctx, |ui| match self.view.clone() {
                View::Session { id, .. } if self.project().is_some() => self.chat_page(ui, &id),
                _ if self.project().is_some() => self.project_page(ui),
                _ => self.home_page(ui),
            });

        self.dialogs(ctx);

        // Store layout choices once a drag is over, not on every move.
        if self.prefs_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.prefs_dirty = false;
            if let Err(err) = self.prefs.save(&self.prefs_path) {
                eprintln!(
                    "aors-desktop: could not save {}: {err}",
                    self.prefs_path.display()
                );
            }
        }
        self.dev_screenshot(ctx);
    }

    /// Feeds `AORS_DESKTOP_CLICKS` into the input, as if the pointer clicked there.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        if let Some(pos) = self.dev.releasing.take() {
            raw_input.events.push(press(pos, false));
        }
        if self.dev.clicks.is_empty() {
            return;
        }
        let now = raw_input.time.unwrap_or(0.0);
        // Rough per-click schedule: the first at 4 s, then one a second.
        let due = 4.0 + self.dev.clicked as f64;
        if now >= due {
            let pos = self.dev.clicks.remove(0);
            raw_input.events.push(egui::Event::PointerMoved(pos));
            raw_input.events.push(press(pos, true));
            self.dev.releasing = Some(pos);
            self.dev.clicked += 1;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.prefs_dirty {
            let _ = self.prefs.save(&self.prefs_path);
        }
        // Stop the daemon before quitting. If this is skipped (a crash), the
        // daemon still stops: its stdin pipe closes when this process exits.
        self.backend.shutdown();
    }
}

impl App {
    /// The session the chat page shows, once the sessions list has it.
    pub fn chat_session(&self) -> Option<&SessionView> {
        match &self.view {
            View::Session { id, .. } => self.session(id),
            _ => None,
        }
    }
}

/// The sidebar shortcut as the platform writes it.
pub fn shortcut_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘B"
    } else {
        "Ctrl+B"
    }
}

/// Returns true when dismissed.
fn notice_banner(ui: &mut egui::Ui, notice: &Notice) -> bool {
    let p = palette();
    let mut dismissed = false;
    Frame::new()
        .fill(p.card)
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin {
            left: 12,
            right: 6,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (icon, color) = match notice.tone {
                    Tone::Error => (crate::icons::Icon::CircleAlert, p.destructive),
                    Tone::Info => (crate::icons::Icon::Info, p.muted_foreground),
                };
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 20.0), egui::Sense::hover());
                crate::icons::paint(
                    ui,
                    icon,
                    egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0)),
                    color,
                );
                let text_width = ui.available_width() - 32.0;
                ui.vertical(|ui| {
                    ui.set_width(text_width);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    widgets::para(ui, &notice.message, theme::sans(size::BODY), p.foreground);
                    if let Some(subject) = &notice.subject {
                        widgets::para(ui, subject, theme::mono(size::LABEL), p.muted_foreground);
                    }
                    if let Some(fix) = &notice.fix {
                        widgets::para(ui, fix, theme::sans(size::LABEL), p.muted_foreground);
                    }
                });
                if ui
                    .add(
                        Button::icon(Variant::Quiet, Size::IconXs, crate::icons::Icon::X)
                            .tooltip("Dismiss"),
                    )
                    .clicked()
                {
                    dismissed = true;
                }
            });
        });
    dismissed
}

fn save_png(path: &std::path::Path, image: &egui::ColorImage) -> anyhow::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        image.width() as u32,
        image.height() as u32,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let bytes: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    writer.write_image_data(&bytes)?;
    Ok(())
}
