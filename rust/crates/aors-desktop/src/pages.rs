//! The home page (the daemon's status, or the first-run prompt) and a
//! project's page (its details, a composer for a new chat, its chats).

use eframe::egui::{
    self, CornerRadius, Frame, Id, Key, Margin, Modifiers, Sense, Stroke, TextEdit, Ui, Vec2, vec2,
};
use serde_json::Value;

use crate::api::SessionView;
use crate::app::{App, Dialog, DialogKind, Tag};
use crate::backend::{Cmd, DaemonState, Method};
use crate::composer;
use crate::icons::{self, Icon};
use crate::model::settings::{self, start_settings};
use crate::theme::{self, palette, radius, size};
use crate::widgets::{self, Button, Size, Variant};

impl App {
    pub(crate) fn home_page(&mut self, ui: &mut Ui) {
        self.header(
            ui,
            |_, ui| {
                widgets::text(
                    ui,
                    "Home",
                    theme::medium(size::CONTROL),
                    palette().foreground,
                );
            },
            |_, _| {},
        );
        self.page_body(ui, "home", |app, ui| {
            let p = palette();
            let first_run =
                app.daemon.is_ready() && !app.projects_loading && app.projects.is_empty();
            if first_run {
                ui.spacing_mut().item_spacing.y = 12.0;
                widgets::text(
                    ui,
                    "Add your first project",
                    theme::semibold(size::HEADING_SM),
                    p.foreground,
                );
                widgets::para(
                    ui,
                    "Choose a folder with a Git repository that has at least one commit.",
                    theme::sans(size::BODY),
                    p.muted_foreground,
                );
                let label = if app.adding {
                    "Adding…"
                } else {
                    "Add project"
                };
                if ui
                    .add(
                        Button::text(Variant::Primary, Size::Default, label)
                            .with_icon(Icon::Plus)
                            .enabled(!app.adding),
                    )
                    .clicked()
                {
                    app.add_project();
                }
                return;
            }
            app.daemon_panel(ui);
        });
    }

    fn daemon_panel(&mut self, ui: &mut Ui) {
        let p = palette();
        let heading = |ui: &mut Ui, state: &DaemonState, text: &str| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                widgets::daemon_glyph(ui, state, 18.0);
                widgets::para(ui, text, theme::semibold(size::HEADING_SM), p.foreground);
            });
        };
        match self.daemon.clone() {
            DaemonState::Starting => heading(ui, &self.daemon, "Starting the daemon"),
            DaemonState::Failed { message, detail } => {
                ui.spacing_mut().item_spacing.y = 12.0;
                heading(ui, &self.daemon, &message);
                if let Some(detail) = detail {
                    Frame::new()
                        .fill(p.card)
                        .corner_radius(CornerRadius::same(radius::MD))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    widgets::para(
                                        ui,
                                        detail,
                                        theme::mono(size::CAPTION),
                                        p.muted_foreground,
                                    );
                                });
                        });
                }
                let label = if self.restarting {
                    "Starting…"
                } else {
                    "Try again"
                };
                if ui
                    .add(
                        Button::text(Variant::Primary, Size::Default, label)
                            .enabled(!self.restarting),
                    )
                    .clicked()
                {
                    self.restarting = true;
                    self.backend.send(Cmd::Restart);
                }
            }
            DaemonState::Ready {
                pid, port, version, ..
            } => {
                ui.spacing_mut().item_spacing.y = 16.0;
                heading(ui, &self.daemon, "Connected to the daemon");
                let data_dir = match &self.daemon_details {
                    Some(Ok(details)) => details.data_dir.clone(),
                    _ => "…".into(),
                };
                widgets::detail_list(
                    ui,
                    "daemon",
                    &[
                        ("Version", version, false, false),
                        ("Address", format!("127.0.0.1:{port}"), true, false),
                        ("Process", pid.to_string(), true, false),
                        ("Data folder", data_dir, true, false),
                    ],
                );
                if let Some(Err(error)) = &self.daemon_details {
                    widgets::error_line(ui, error);
                }
            }
        }
    }

    pub(crate) fn project_page(&mut self, ui: &mut Ui) {
        let Some(summary) = self.project().cloned() else {
            return;
        };
        let p = palette();
        self.header(
            ui,
            |_, ui| {
                widgets::truncated(
                    ui,
                    &summary.name,
                    theme::medium(size::CONTROL),
                    p.foreground,
                );
            },
            |app, ui| {
                if ui
                    .add(Button::text(
                        Variant::DestructiveGhost,
                        Size::Sm,
                        "Remove project",
                    ))
                    .clicked()
                {
                    app.dialog = Some(Dialog {
                        kind: DialogKind::RemoveProject {
                            id: summary.id.clone(),
                            name: summary.name.clone(),
                        },
                        busy: false,
                        error: None,
                    });
                }
            },
        );
        self.page_body(ui, "project", |app, ui| {
            let detail = app.project_detail.as_ref().filter(|d| d.id == summary.id);
            let project = detail.and_then(|d| d.project.clone());
            let folder_missing = project
                .as_ref()
                .map_or(summary.folder_missing, |p| p.folder_missing);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 16.0;
                widgets::text(
                    ui,
                    &summary.name,
                    theme::semibold(size::HEADING_SM),
                    p.foreground,
                );
                if folder_missing {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        icons::show(ui, Icon::TriangleAlert, 14.0, p.status_in_review);
                        widgets::text(
                            ui,
                            "The folder is missing. Move it back, or remove the project.",
                            theme::sans(size::LABEL),
                            p.status_in_review,
                        );
                    });
                }
                let loading = project.is_none();
                let (repo, repo_mono, repo_muted) = match &project {
                    None => ("…".to_owned(), false, false),
                    Some(pr) if pr.repo.is_empty() => ("No remote".to_owned(), false, true),
                    Some(pr) => (pr.repo.clone(), true, false),
                };
                let (branch, branch_mono, branch_muted) = match &project {
                    None => ("…".to_owned(), false, false),
                    Some(pr) if pr.default_branch == "auto" => {
                        ("Detected when a session starts".to_owned(), false, true)
                    }
                    Some(pr) => (pr.default_branch.clone(), true, false),
                };
                let agent = project.as_ref().map_or_else(
                    || "…".to_owned(),
                    |pr| settings::harness_name(&pr.agent).to_owned(),
                );
                widgets::detail_list(
                    ui,
                    "project-details",
                    &[
                        ("Folder", summary.path.clone(), true, false),
                        ("Repository", repo, repo_mono, repo_muted && !loading),
                        ("Default branch", branch, branch_mono, branch_muted),
                        (
                            "Session prefix",
                            summary.session_prefix.clone(),
                            true,
                            false,
                        ),
                        ("Agent", agent, false, false),
                    ],
                );
                if let Some(error) = detail.and_then(|d| d.error.clone()) {
                    widgets::error_line(ui, &error);
                }
            });
            app.chats_section(ui, &summary.id, folder_missing);
        });
    }

    fn chats_section(&mut self, ui: &mut Ui, project_id: &str, disabled: bool) {
        let p = palette();
        let sessions: Vec<SessionView> = self
            .sessions
            .iter()
            .filter(|s| s.project_id == project_id)
            .cloned()
            .collect();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            widgets::text(ui, "Chats", theme::semibold(size::SUBTITLE), p.foreground);

            let starting = self.new_chat.starting;
            let edit_id = Id::new(("new-chat", project_id));
            let focused = ui.memory(|m| m.has_focus(edit_id));
            let enter = focused
                && ui.input_mut(|i| {
                    !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter)
                });
            let mut start = enter;
            Frame::new()
                .fill(p.card)
                .corner_radius(CornerRadius::same(radius::LG))
                .inner_margin(Margin::same(8))
                .stroke(if focused {
                    Stroke::new(2.0_f32, p.ring)
                } else {
                    Stroke::NONE
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let hint = if disabled {
                        "The project's folder is missing."
                    } else {
                        "What should Claude Code do in this project?"
                    };
                    ui.add_enabled(
                        !disabled,
                        TextEdit::multiline(&mut self.new_chat.prompt)
                            .id(edit_id)
                            .frame(false)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .font(theme::sans(size::BODY))
                            .text_color(p.foreground)
                            .hint_text(widgets::rich(hint, theme::sans(size::BODY), p.passive))
                            .margin(Margin::symmetric(6, 4)),
                    );
                    ui.horizontal(|ui| {
                        ui.set_min_height(28.0);
                        let settings = self.new_chat.settings.clone();
                        let change = composer::agent_model_picker(
                            ui,
                            Id::new("new-chat-model"),
                            &self.new_chat.harness,
                            true,
                            self.agent_models.as_ref(),
                            &settings,
                            !disabled && !starting,
                        );
                        if let Some(harness) = change.harness {
                            self.new_chat.harness = harness;
                        }
                        if let Some(change) = change.settings {
                            self.new_chat.settings = settings.merged(&change);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let label = if starting {
                                "Starting…"
                            } else {
                                "Start chat"
                            };
                            let can_start =
                                !self.new_chat.prompt.trim().is_empty() && !starting && !disabled;
                            if ui
                                .add(
                                    Button::text(Variant::Primary, Size::Sm, label)
                                        .enabled(can_start),
                                )
                                .clicked()
                            {
                                start = true;
                            }
                            if let Some(change) =
                                composer::plan_pill(ui, &settings, !disabled && !starting)
                            {
                                self.new_chat.settings = settings.merged(&change);
                            }
                            if let Some(change) = composer::permission_picker(
                                ui,
                                Id::new("new-chat-permissions"),
                                self.agent_models.as_ref(),
                                &settings,
                                !disabled && !starting,
                            ) {
                                self.new_chat.settings = settings.merged(&change);
                            }
                        });
                    });
                    composer::caption(ui, "Each chat works on its own branch");
                });
            if start {
                self.start_chat(project_id, disabled);
            }
            if let Some(error) = &self.new_chat.error {
                widgets::error_line(ui, error);
            }

            if sessions.is_empty() {
                widgets::text(
                    ui,
                    "No chats yet.",
                    theme::sans(size::LABEL),
                    p.muted_foreground,
                );
                return;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for session in &sessions {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                    let response =
                        widgets::row(ui, rect, Id::new(("project-chat", &session.id)), false);
                    let glyph = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 8.0 + 6.0, rect.center().y),
                        Vec2::splat(12.0),
                    );
                    widgets::paint_session_glyph(ui, glyph, &session.status);
                    let status_galley = ui.painter().layout_no_wrap(
                        session.display_status.clone(),
                        theme::sans(size::CAPTION),
                        p.muted_foreground,
                    );
                    let status_x = rect.right() - 8.0 - status_galley.size().x;
                    ui.painter().galley(
                        egui::pos2(status_x, rect.center().y - status_galley.size().y / 2.0),
                        status_galley,
                        p.muted_foreground,
                    );
                    let title_rect = egui::Rect::from_min_max(
                        egui::pos2(glyph.right() + 10.0, rect.top()),
                        egui::pos2(status_x - 10.0, rect.bottom()),
                    );
                    widgets::paint_truncated(
                        ui,
                        title_rect,
                        &session.title(),
                        theme::sans(size::CONTROL),
                        p.foreground,
                    );
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if response.clicked() {
                        self.refresh_sessions();
                        let id = session.id.clone();
                        self.open_session(project_id, &id);
                    }
                }
            });
        });
    }

    fn start_chat(&mut self, project_id: &str, disabled: bool) {
        let text = self.new_chat.prompt.trim().to_owned();
        if text.is_empty() || self.new_chat.starting || disabled {
            return;
        }
        self.new_chat.starting = true;
        self.new_chat.error = None;
        let mut body = serde_json::json!({
            "projectId": project_id,
            "prompt": text,
            "harness": self.new_chat.harness,
            "mode": "chat",
        });
        if let (Value::Object(body), Ok(Value::Object(settings))) = (
            &mut body,
            serde_json::to_value(start_settings(&self.new_chat.settings)),
        ) {
            body.extend(settings);
        }
        self.request(
            Tag::CreateSession,
            Method::Post,
            "/api/v1/sessions",
            Some(body),
        );
    }
}
