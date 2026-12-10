//! A chat: its header, the timeline of messages and tool calls, permission
//! requests, and the composer. The timeline follows new content only while
//! the reader is at the bottom.

use std::sync::Arc;

use eframe::egui::{
    self, Align, CornerRadius, Frame, Id, Key, Margin, Modifiers, Rect, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2, pos2, vec2,
};
use serde_json::json;

use crate::api::{self, Activity, Conversation, SessionView, Turn};
use crate::app::{App, Chat, Tag};
use crate::backend::Method;
use crate::composer;
use crate::icons::{self, Icon};
use crate::markdown::{self, Doc};
use crate::model::inspector::worktree_outcome;
use crate::model::timeline::{self, Item};
use crate::theme::{self, alpha, palette, radius, size};
use crate::widgets::{self, Button, Size, Tone, Variant};

const COLUMN: f32 = 720.0;
const FLASH_SECONDS: f64 = 1.2;

/// A centred column at most `COLUMN` wide, with 24px gutters.
fn column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let inner = (width - 48.0).clamp(0.0, COLUMN);
    let side = ((width - inner) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.add_space(side);
        ui.vertical(|ui| {
            ui.set_width(inner);
            add(ui);
        });
    });
}

impl App {
    pub(crate) fn chat_page(&mut self, ui: &mut Ui, session_id: &str) {
        let p = palette();
        let Some(session) = self.session(session_id).cloned() else {
            self.header(
                ui,
                |_, ui| {
                    widgets::text(ui, "Chat", theme::medium(size::CONTROL), p.foreground);
                },
                |_, _| {},
            );
            self.page_body(ui, "opening", |_, ui| {
                ui.horizontal(|ui| {
                    icons::spinner(ui, 14.0, p.muted_foreground);
                    widgets::text(
                        ui,
                        "Opening the chat",
                        theme::sans(size::LABEL),
                        p.muted_foreground,
                    );
                });
            });
            return;
        };

        let inspector_open = self.prefs.inspector_open;
        self.header(
            ui,
            |_, ui| {
                widgets::session_glyph(ui, &session.status, &session.display_status);
                let status = session.display_status.clone();
                let status_w = ui
                    .painter()
                    .layout_no_wrap(
                        status.clone(),
                        theme::sans(size::CAPTION),
                        p.muted_foreground,
                    )
                    .size()
                    .x;
                let room = (ui.available_width() - status_w - 16.0).max(40.0);
                let title_w = room * if session.branch.is_some() { 0.55 } else { 1.0 };
                ui.scope(|ui| {
                    ui.set_max_width(title_w);
                    widgets::truncated(
                        ui,
                        session.title(),
                        theme::medium(size::CONTROL),
                        p.foreground,
                    );
                });
                if let Some(branch) = &session.branch {
                    ui.scope(|ui| {
                        ui.set_max_width(room - title_w);
                        widgets::truncated(
                            ui,
                            branch,
                            theme::mono(size::CAPTION),
                            p.muted_foreground,
                        )
                        .on_hover_text(branch);
                    });
                }
                widgets::text(ui, status, theme::sans(size::CAPTION), p.muted_foreground);
            },
            |app, ui| {
                // While the rail shows, its own header has the hide button.
                if !inspector_open
                    && ui
                        .add(
                            Button::icon(Variant::Quiet, Size::IconSm, Icon::PanelRight)
                                .tooltip("Show details"),
                        )
                        .clicked()
                {
                    app.prefs.inspector_open = true;
                    app.mark_prefs_dirty();
                }
            },
        );
        self.worktree_note(ui, &session);

        let Some(mut chat) = self.chat.take() else {
            return;
        };
        egui::TopBottomPanel::bottom(Id::new(("composer", &session.id)))
            .frame(Frame::new().inner_margin(Margin::symmetric(0, 12)))
            .show_separator_line(true)
            .show_inside(ui, |ui| self.composer(ui, &mut chat, &session));
        egui::CentralPanel::default()
            .frame(Frame::new())
            .show_inside(ui, |ui| self.timeline(ui, &mut chat, &session));
        self.chat = Some(chat);
    }

    fn worktree_note(&mut self, ui: &mut Ui, session: &SessionView) {
        let Some(outcome) = worktree_outcome(session) else {
            return;
        };
        ui.add_space(16.0);
        column(ui, |ui| {
            widgets::banner(ui, Tone::Info, outcome.message, |ui| {
                if let Some(folder) = &outcome.folder {
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            if ui
                                .add(Button::text(Variant::Secondary, Size::Sm, "Open folder"))
                                .clicked()
                            {
                                self.open_folder(folder);
                            }
                            if let Some(error) = &self.folder_error {
                                widgets::error_line(ui, error);
                            }
                        });
                    });
                }
            });
        });
    }

    fn timeline(&mut self, ui: &mut Ui, chat: &mut Chat, session: &SessionView) {
        let p = palette();
        let conversation = chat.conversation.clone();
        let controller = conversation
            .as_ref()
            .map_or("connecting", |c| c.controller.as_str());
        let running = conversation.as_ref().is_some_and(Conversation::running);
        let waiting = conversation
            .as_ref()
            .is_some_and(Conversation::pending_approval);
        let has_history = conversation.as_ref().is_some_and(|c| c.messages.len() > 1);
        let items = timeline::build(conversation.as_ref());
        let streaming = items
            .iter()
            .any(|i| matches!(i, Item::Message(m) if m.streaming));
        let now = ui.input(|i| i.time);

        ScrollArea::vertical()
            .id_salt(("timeline", &session.id))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add_space(24.0);
                column(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    if let Some(error) = &session.provision_error {
                        widgets::banner(ui, Tone::Error, "The agent did not start.", |ui| {
                            ScrollArea::vertical()
                                .id_salt("provision")
                                .max_height(192.0)
                                .show(ui, |ui| {
                                    widgets::para(
                                        ui,
                                        error,
                                        theme::mono(size::CAPTION),
                                        p.muted_foreground,
                                    );
                                });
                        });
                    }
                    if let Some(error) = &chat.error {
                        widgets::banner(ui, Tone::Error, error, |_| {});
                    }
                    for item in &items {
                        match item {
                            Item::Message(m) if m.role == "user" => user_message(ui, &m.text),
                            Item::Message(m) => {
                                let doc = chat
                                    .docs
                                    .get(&m.id)
                                    .map(|(_, _, doc)| doc.clone())
                                    .unwrap_or_else(|| Arc::new(Doc::parse(&m.text)));
                                markdown::show(
                                    ui,
                                    &doc,
                                    Id::new(("reply", &m.id)),
                                    chat.fades.get(&m.id),
                                );
                            }
                            Item::TurnEnd(turn) => turn_end(ui, turn),
                            Item::Activity(a) => self.activity_row(ui, chat, a, &session.id, now),
                        }
                    }
                    if controller == "connecting" && session.provision_error.is_none() {
                        working_row(
                            ui,
                            if has_history {
                                "Resuming Claude Code"
                            } else {
                                "Starting Claude Code"
                            },
                        );
                    }
                    if running && !waiting && !streaming {
                        working_row(ui, "Working");
                    }
                });
                ui.add_space(24.0);
            });
    }

    fn activity_row(
        &mut self,
        ui: &mut Ui,
        chat: &mut Chat,
        activity: &Activity,
        session_id: &str,
        now: f64,
    ) {
        let p = palette();
        let start = ui.cursor().top();
        let bg = ui.painter().add(egui::Shape::Noop);
        let response = ui
            .scope(|ui| match activity.activity_kind.as_str() {
                "approval" => self.approval(ui, chat, activity, session_id),
                "system" => {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        icons::show(ui, Icon::Info, 14.0, p.muted_foreground);
                        widgets::para(
                            ui,
                            &activity.summary,
                            theme::sans(size::LABEL),
                            p.muted_foreground,
                        );
                    });
                }
                "plan" => plan(ui, activity),
                _ => tool(ui, chat, activity),
            })
            .response;
        let rect = Rect::from_min_max(
            pos2(response.rect.left() - 6.0, start - 2.0),
            pos2(response.rect.right() + 6.0, response.rect.bottom() + 2.0),
        );

        // From the rail: bring that step into view, open its output, and flash it.
        if chat.jump.as_deref() == Some(activity.id.as_str()) {
            chat.jump = None;
            chat.open_details.insert(activity.id.clone());
            chat.flash = Some((activity.id.clone(), now));
            ui.scroll_to_rect(rect, Some(Align::Center));
        }
        if let Some((id, at)) = &chat.flash
            && id == &activity.id
        {
            let t = ((now - at) / FLASH_SECONDS) as f32;
            if t < 1.0 {
                ui.painter().set(
                    bg,
                    egui::Shape::rect_filled(
                        rect,
                        CornerRadius::same(radius::MD),
                        alpha(p.active, 1.0 - t).gamma_multiply(2.0),
                    ),
                );
                ui.ctx().request_repaint();
            } else {
                chat.flash = None;
            }
        }
    }

    fn approval(&mut self, ui: &mut Ui, chat: &mut Chat, activity: &Activity, session_id: &str) {
        let p = palette();
        if activity.status != "pending" {
            let chosen = activity.chosen();
            let allowed = chosen.is_some_and(|o| o.kind.starts_with("allow"));
            let verb = if activity.status == "resolved" {
                chosen.map_or("Decided", |o| o.name.as_str()).to_owned()
            } else {
                "No decision (the turn ended)".to_owned()
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                icons::show(
                    ui,
                    if allowed {
                        Icon::ShieldCheck
                    } else {
                        Icon::ShieldX
                    },
                    14.0,
                    p.muted_foreground,
                );
                widgets::truncated(
                    ui,
                    format!("{verb}: {}", activity.summary),
                    theme::sans(size::LABEL),
                    p.muted_foreground,
                );
            });
            return;
        }
        let deciding = chat.deciding.get(&activity.id).cloned();
        let mut decided = None;
        Frame::new()
            .fill(p.card)
            .corner_radius(CornerRadius::same(radius::LG))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "?",
                        theme::semibold(size::BODY),
                        p.status_in_review,
                    );
                    let mut job = egui::text::LayoutJob::default();
                    let body = egui::TextFormat::simple(theme::sans(size::BODY), p.foreground);
                    job.append("Claude Code asks to: ", 0.0, body.clone());
                    job.append(
                        &activity.summary,
                        0.0,
                        egui::TextFormat::simple(theme::medium(size::BODY), p.foreground),
                    );
                    job.wrap.max_width = ui.available_width();
                    ui.label(job);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(22.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for (i, option) in activity.options().iter().enumerate() {
                        let variant = if i == 0 && option.kind.starts_with("allow") {
                            Variant::Primary
                        } else {
                            Variant::Secondary
                        };
                        let label = if deciding.as_deref() == Some(option.id.as_str()) {
                            "…".to_owned()
                        } else {
                            option.name.clone()
                        };
                        if ui
                            .add(Button::text(variant, Size::Sm, label).enabled(deciding.is_none()))
                            .clicked()
                        {
                            decided = Some(option.id.clone());
                        }
                    }
                });
                if let Some(error) = chat.approval_errors.get(&activity.id) {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        widgets::error_line(ui, error);
                    });
                }
            });
        if let (Some(option), Some(request_id)) = (decided, activity.request_id.as_ref()) {
            chat.deciding.insert(activity.id.clone(), option.clone());
            chat.approval_errors.remove(&activity.id);
            self.request(
                Tag::Resolve {
                    session: session_id.to_owned(),
                    activity: activity.id.clone(),
                },
                Method::Post,
                format!(
                    "{}/conversation/approvals/{}/resolve",
                    api::session_path(session_id),
                    api::segment(request_id)
                ),
                Some(json!({ "decisionId": option })),
            );
        }
    }

    fn composer(&mut self, ui: &mut Ui, chat: &mut Chat, session: &SessionView) {
        let p = palette();
        let online = self.daemon.is_ready();
        let controller = chat
            .conversation
            .as_ref()
            .map_or("connecting", |c| c.controller.as_str())
            .to_owned();
        let busy = controller == "busy";
        // Only an ended chat refuses messages. Without a running agent (after
        // a restart or a crash) a message starts it again and resumes the chat.
        let disabled_reason = session.is_terminated.then_some("This chat has ended.");
        let placeholder = match controller.as_str() {
            "hibernated" | "stopped" => "Send a message to resume this chat",
            "busy" => "Send another message (it waits for this turn)",
            _ => "Message Claude Code",
        };
        let settings = chat.settings();
        let edit_id = Id::new(("composer", &session.id));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        let mut send = focused
            && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter));
        let mut stop = false;
        let mut change = None;
        column(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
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
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ScrollArea::vertical()
                        .id_salt(("composer-scroll", &session.id))
                        .max_height(200.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            let hint = disabled_reason.unwrap_or(placeholder);
                            ui.add_enabled(
                                disabled_reason.is_none(),
                                TextEdit::multiline(&mut chat.draft)
                                    .id(edit_id)
                                    .frame(false)
                                    .desired_rows(1)
                                    .desired_width(f32::INFINITY)
                                    .font(theme::sans(size::BODY))
                                    .text_color(p.foreground)
                                    .hint_text(widgets::rich(
                                        hint,
                                        theme::sans(size::BODY),
                                        p.passive,
                                    ))
                                    .margin(Margin::symmetric(6, 6)),
                            );
                        });
                    ui.horizontal(|ui| {
                        ui.set_min_height(28.0);
                        if disabled_reason.is_none() {
                            let out = composer::agent_model_picker(
                                ui,
                                Id::new(("model", &session.id)),
                                "claude-code",
                                false,
                                chat.models.as_ref(),
                                &settings,
                                online,
                            );
                            change = out.settings;
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let can_send = !chat.draft.trim().is_empty()
                                && !chat.sending
                                && disabled_reason.is_none();
                            if ui
                                .add(
                                    Button::icon(Variant::Primary, Size::IconSm, Icon::ArrowUp)
                                        .spinning(chat.sending)
                                        .enabled(can_send)
                                        .tooltip("Send (Enter)"),
                                )
                                .clicked()
                            {
                                send = true;
                            }
                            if busy
                                && ui
                                    .add(
                                        Button::icon(
                                            Variant::Secondary,
                                            Size::IconSm,
                                            Icon::Square,
                                        )
                                        .icon_size(12.0)
                                        .enabled(!chat.stopping)
                                        .tooltip("Stop"),
                                    )
                                    .clicked()
                            {
                                stop = true;
                            }
                            composer::context_meter(
                                ui,
                                chat.conversation.as_ref().and_then(|c| c.usage.as_ref()),
                            );
                            if disabled_reason.is_none() {
                                if let Some(c) = composer::plan_pill(ui, &settings, online) {
                                    change = Some(c);
                                }
                                if let Some(c) = composer::permission_picker(
                                    ui,
                                    Id::new(("permissions", &session.id)),
                                    chat.models.as_ref(),
                                    &settings,
                                    online,
                                ) {
                                    change = Some(c);
                                }
                            }
                        });
                    });
                });
            if let Some(error) = &chat.composer_error {
                widgets::error_line(ui, error);
            }
        });

        if let Some(change) = change {
            chat.pending = Some(settings.merged(&change));
            chat.composer_error = None;
            self.request(
                Tag::SetSettings(session.id.clone()),
                Method::Patch,
                format!("{}/conversation/settings", api::session_path(&session.id)),
                serde_json::to_value(&change).ok(),
            );
        }
        let message = chat.draft.trim().to_owned();
        if send && !message.is_empty() && !chat.sending && disabled_reason.is_none() {
            chat.sending = true;
            chat.composer_error = None;
            self.request(
                Tag::Send(session.id.clone()),
                Method::Post,
                format!("{}/conversation/messages", api::session_path(&session.id)),
                Some(
                    json!({ "text": message, "clientMessageId": uuid::Uuid::new_v4().to_string() }),
                ),
            );
        }
        if stop {
            chat.stopping = true;
            self.request(
                Tag::Interrupt(session.id.clone()),
                Method::Post,
                format!("{}/conversation/interrupt", api::session_path(&session.id)),
                None,
            );
        }
    }
}

fn user_message(ui: &mut Ui, text: &str) {
    let p = palette();
    // Laid out first, so the bubble hugs its text and the text stays left-aligned.
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        theme::sans(size::BODY),
        p.foreground,
        ui.available_width() * 0.85 - 24.0,
    );
    job.halign = Align::LEFT;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
        Frame::new()
            .fill(p.card)
            .corner_radius(CornerRadius::same(radius::LG))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.add(egui::Label::new(galley));
            });
    });
}

fn working_row(ui: &mut Ui, label: &str) {
    let p = palette();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        icons::spinner(ui, 14.0, p.status_working);
        widgets::text(ui, label, theme::sans(size::LABEL), p.muted_foreground);
    });
}

fn turn_end(ui: &mut Ui, turn: &Turn) {
    let p = palette();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if turn.state == "failed" {
            icons::show(ui, Icon::CircleAlert, 14.0, p.destructive);
            let message = turn
                .error_message
                .as_deref()
                .filter(|m| !m.is_empty())
                .unwrap_or("This turn failed.");
            widgets::para(ui, message, theme::sans(size::LABEL), p.destructive);
            return;
        }
        icons::show(ui, Icon::Square, 12.0, p.muted_foreground);
        let label = if turn.failure_code.as_deref() == Some("DAEMON_RESTARTED") {
            "Stopped when the daemon restarted"
        } else if turn.state == "interrupted" {
            "Stopped"
        } else {
            "Cancelled"
        };
        widgets::text(ui, label, theme::sans(size::LABEL), p.muted_foreground);
    });
}

fn activity_status(ui: &mut Ui, status: &str) {
    let p = palette();
    match status {
        "running" | "pending" => {
            icons::spinner(ui, 12.0, p.status_working).on_hover_text("Running");
        }
        "completed" | "resolved" => {
            icons::show(ui, Icon::Check, 12.0, p.passive).on_hover_text("Done");
        }
        "failed" => {
            icons::show(ui, Icon::X, 12.0, p.destructive).on_hover_text("Failed");
        }
        _ => {
            icons::show(ui, Icon::Ban, 12.0, p.passive).on_hover_text("Cancelled");
        }
    }
}

fn activity_icon(kind: &str) -> Icon {
    match kind {
        "command" => Icon::SquareTerminal,
        "file_change" => Icon::FilePen,
        "reasoning" => Icon::Brain,
        "plan" => Icon::ListChecks,
        _ => Icon::Wrench,
    }
}

/// A tool call (or thinking): one row; a click opens its output.
fn tool(ui: &mut Ui, chat: &mut Chat, activity: &Activity) {
    let p = palette();
    let body: String = activity
        .detail
        .as_ref()
        .and_then(|d| d.text.as_deref())
        .map(|t| t.chars().take(4000).collect())
        .unwrap_or_default();
    let open = chat.open_details.contains(&activity.id);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 18.0),
        if body.is_empty() {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.0;
    let color = if response.hovered() {
        p.foreground
    } else {
        p.muted_foreground
    };
    icons::show(
        &mut row,
        activity_icon(&activity.activity_kind),
        14.0,
        color,
    );
    let label_w = (row.available_width() - 20.0).max(0.0);
    let (label_rect, _) = row.allocate_exact_size(vec2(label_w, 18.0), Sense::hover());
    widgets::paint_truncated(
        &row,
        label_rect,
        &activity.summary,
        theme::sans(size::LABEL),
        color,
    );
    activity_status(&mut row, &activity.status);
    if !body.is_empty() {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            if open {
                chat.open_details.remove(&activity.id);
            } else {
                chat.open_details.insert(activity.id.clone());
            }
        }
    }
    if open && !body.is_empty() {
        ui.add_space(-6.0);
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            Frame::new()
                .fill(p.card)
                .corner_radius(CornerRadius::same(radius::MD))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .id_salt(("detail", &activity.id))
                        .max_height(240.0)
                        .show(ui, |ui| {
                            let font = if activity.activity_kind == "reasoning" {
                                theme::sans(size::CAPTION)
                            } else {
                                theme::mono(size::CAPTION)
                            };
                            widgets::para(ui, body, font, p.muted_foreground);
                        });
                });
        });
    }
}

fn plan(ui: &mut Ui, activity: &Activity) {
    let p = palette();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            icons::show(ui, Icon::ListChecks, 14.0, p.muted_foreground);
            widgets::text(ui, "Plan", theme::sans(size::LABEL), p.muted_foreground);
        });
        let entries = activity.detail.as_ref().map_or(&[][..], |d| &d.entries);
        for entry in entries {
            ui.horizontal_top(|ui| {
                ui.add_space(22.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                plan_mark(ui, &entry.status);
                let color = if entry.status == "completed" {
                    p.muted_foreground
                } else {
                    p.foreground
                };
                widgets::para(ui, &entry.content, theme::sans(size::LABEL), color);
            });
        }
    });
}

pub fn plan_mark(ui: &mut Ui, status: &str) {
    let p = palette();
    let (icon, color) = match status {
        "completed" => (Icon::CircleCheck, p.muted_foreground),
        "in_progress" => (Icon::CircleDot, p.status_working),
        _ => (Icon::Circle, p.muted_foreground),
    };
    let (rect, response) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
    icons::paint(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
        color,
    );
    response.on_hover_text(status.replace('_', " "));
}
