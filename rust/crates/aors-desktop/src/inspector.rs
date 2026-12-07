//! The chat's Details rail (after the main app's session inspector): what
//! the agent is doing, its plan, the files it changed, a feed of its tool
//! calls and permission requests, and where it works. Clicking a feed row
//! scrolls the chat to that step. Drag its left edge to resize it.

use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::App;
use crate::chat::plan_mark;
use crate::icons::{self, Icon};
use crate::model::inspector::{
    self, FeedKind, FeedTone, StatusTone, feed_time, format_duration, millis_between,
};
use crate::model::settings::{Severity, context_reading, format_tokens};
use crate::theme::{self, palette, size};
use crate::widgets::{self, Button, Size, Variant};

impl App {
    pub(crate) fn inspector(&mut self, ui: &mut Ui) {
        let p = palette();
        let Some(session) = self.chat_session().cloned() else {
            return;
        };
        let conversation = self.chat.as_ref().and_then(|c| c.conversation.clone());
        let model = inspector::build(&session, conversation.as_ref());
        let width = ui.available_width();
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        let (head, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
        ui.painter().hline(
            head.x_range(),
            head.bottom() - 0.5,
            Stroke::new(1.0_f32, p.border),
        );
        ui.painter().text(
            pos2(head.left() + 16.0, head.center().y),
            Align2::LEFT_CENTER,
            "Details",
            theme::medium(size::CONTROL),
            p.foreground,
        );
        let hide = Rect::from_center_size(
            pos2(head.right() - 8.0 - 14.0, head.center().y),
            Vec2::splat(28.0),
        );
        if ui
            .put(
                hide,
                Button::icon(Variant::Quiet, Size::IconSm, Icon::PanelRightClose)
                    .tooltip("Hide details"),
            )
            .clicked()
        {
            self.prefs.inspector_open = false;
            self.mark_prefs_dirty();
        }

        let mut jump = None;
        let mut open_folder = None;
        let mut toggled = None;
        let closed = self
            .chat
            .as_ref()
            .map(|c| c.closed_sections.clone())
            .unwrap_or_default();
        egui::ScrollArea::vertical()
            .id_salt("inspector")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);
                let mut section = |ui: &mut Ui,
                                   key: &'static str,
                                   title: &str,
                                   meta: Option<String>,
                                   add: &mut dyn FnMut(&mut Ui)| {
                    let open = !closed.contains(key);
                    if section_header(ui, title, meta.as_deref(), open) {
                        toggled = Some(key);
                    }
                    if open {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 12,
                                right: 12,
                                top: 2,
                                bottom: 12,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                add(ui);
                            });
                    }
                };

                section(ui, "status", "Status", None, &mut |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        status_dot(ui, model.status.tone);
                        widgets::text(
                            ui,
                            model.status.label,
                            theme::medium(size::BODY),
                            p.foreground,
                        );
                    });
                    inset(ui, |ui| {
                        if let Some(hint) = model.status.hint {
                            widgets::para(ui, hint, theme::sans(size::LABEL), p.muted_foreground);
                        }
                        let line = match &model.turn {
                            Some(turn) => turn_line(ui, turn),
                            None => "No turns yet.".to_owned(),
                        };
                        widgets::para(ui, line, theme::sans(size::LABEL), p.muted_foreground);
                        ui.add_space(2.0);
                        let mut facts = vec![
                            ("Turns", model.turn_count.to_string(), false, None),
                            ("Commands", model.commands.to_string(), false, None),
                            ("Files changed", model.files.len().to_string(), false, None),
                        ];
                        let usage = conversation.as_ref().and_then(|c| c.usage);
                        if let (Some(reading), Some(usage)) =
                            (context_reading(usage.as_ref()), usage)
                        {
                            let tint = match reading.severity {
                                Severity::Critical => Some(p.destructive),
                                Severity::Warn => Some(p.status_in_review),
                                Severity::Normal => None,
                            };
                            facts.push((
                                "Context",
                                format!(
                                    "{}% ({} of {})",
                                    reading.percent,
                                    format_tokens(usage.context_used),
                                    format_tokens(usage.context_window)
                                ),
                                false,
                                tint,
                            ));
                        }
                        fact_grid(ui, "status-facts", &facts);
                    });
                });

                if let Some(plan) = &model.plan {
                    section(
                        ui,
                        "plan",
                        "Plan",
                        Some(format!("{}/{}", plan.done, plan.total)),
                        &mut |ui| {
                            inset(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for entry in &plan.entries {
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        plan_mark(ui, &entry.status);
                                        let done = entry.status == "completed";
                                        let mut text = egui::RichText::new(&entry.content)
                                            .font(theme::sans(size::LABEL))
                                            .color(if done {
                                                p.muted_foreground
                                            } else {
                                                p.foreground
                                            });
                                        if done {
                                            text = text.strikethrough();
                                        }
                                        ui.add(egui::Label::new(text).wrap());
                                    });
                                }
                            });
                        },
                    );
                }

                let files_meta = (!model.files.is_empty()).then(|| model.files.len().to_string());
                section(ui, "files", "Files changed", files_meta, &mut |ui| {
                    if model.files.is_empty() {
                        inset(ui, |ui| {
                            widgets::text(ui, "No edits yet.", theme::sans(size::LABEL), p.passive);
                        });
                        return;
                    }
                    for file in &model.files {
                        let (rect, response) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                        response.on_hover_text(&file.path);
                        let icon = Rect::from_center_size(
                            pos2(rect.left() + 6.0 + 6.0, rect.center().y),
                            Vec2::splat(12.0),
                        );
                        if file.running {
                            icons::paint_spinner(ui, icon, p.status_working);
                        } else {
                            icons::paint(ui, Icon::FilePen, icon, p.muted_foreground);
                        }
                        let mut right = rect.right() - 6.0;
                        if file.edits > 1 {
                            let galley = ui.painter().layout_no_wrap(
                                format!("×{}", file.edits),
                                theme::mono(size::CAPTION),
                                p.passive,
                            );
                            right -= galley.size().x;
                            ui.painter().galley(
                                pos2(right, rect.center().y - galley.size().y / 2.0),
                                galley,
                                p.passive,
                            );
                            right -= 8.0;
                        }
                        let path_rect = Rect::from_min_max(
                            pos2(icon.right() + 8.0, rect.top()),
                            pos2(right, rect.bottom()),
                        );
                        paint_path(ui, path_rect, &file.path);
                    }
                });

                let feed_meta = if model.feed_total > model.feed.len() {
                    Some(format!("{} of {}", model.feed.len(), model.feed_total))
                } else if !model.feed.is_empty() {
                    Some(model.feed.len().to_string())
                } else {
                    None
                };
                section(ui, "activity", "Activity", feed_meta, &mut |ui| {
                    if model.feed.is_empty() {
                        inset(ui, |ui| {
                            widgets::para(
                                ui,
                                "Commands, edits and permission requests show up here.",
                                theme::sans(size::LABEL),
                                p.passive,
                            );
                        });
                        return;
                    }
                    for event in &model.feed {
                        let (rect, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                        let clickable = event.activity_id.is_some();
                        let response = ui
                            .interact(
                                rect,
                                ui.id().with(("feed", &event.key)),
                                if clickable {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                },
                            )
                            .on_hover_text(&event.label);
                        if clickable && response.hovered() {
                            ui.painter().rect_filled(rect, 8.0, p.hover);
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let mut x = rect.left() + 6.0;
                        let dot = pos2(x + 3.0, rect.center().y);
                        paint_tone_dot(ui, dot, 3.0, event.tone);
                        x += 6.0 + 8.0;
                        let icon = match event.kind {
                            FeedKind::Command => Icon::SquareTerminal,
                            FeedKind::FileChange => Icon::FilePen,
                            FeedKind::McpTool => Icon::Wrench,
                            FeedKind::Approval => Icon::ShieldQuestion,
                            FeedKind::Turn => Icon::Flag,
                        };
                        icons::paint(
                            ui,
                            icon,
                            Rect::from_min_size(pos2(x, rect.center().y - 6.0), Vec2::splat(12.0)),
                            p.muted_foreground,
                        );
                        x += 12.0 + 8.0;
                        let time = feed_time(&event.at);
                        let galley = ui.painter().layout_no_wrap(
                            time,
                            theme::mono(size::CAPTION),
                            p.passive,
                        );
                        let time_x = rect.right() - 6.0 - galley.size().x;
                        ui.painter().galley(
                            pos2(time_x, rect.center().y - galley.size().y / 2.0),
                            galley,
                            p.passive,
                        );
                        let color = if clickable {
                            p.foreground
                        } else {
                            p.muted_foreground
                        };
                        let label = Rect::from_min_max(
                            pos2(x, rect.top()),
                            pos2(time_x - 8.0, rect.bottom()),
                        );
                        widgets::paint_truncated(
                            ui,
                            label,
                            &event.label,
                            theme::sans(size::LABEL),
                            color,
                        );
                        if response.clicked() {
                            jump = event.activity_id.clone();
                        }
                    }
                });

                section(ui, "workspace", "Workspace", None, &mut |ui| {
                    let folder = session.folder().map(str::to_owned);
                    let mut facts = Vec::new();
                    if let Some(branch) = &session.branch {
                        facts.push(("Branch", branch.clone(), true, None));
                    }
                    if let Some(base) = session.workspace.as_ref().and_then(|w| w.base.as_ref()) {
                        let sha: String = base.sha.chars().take(8).collect();
                        facts.push((
                            "Based on",
                            format!("{} @ {sha}", base.reference),
                            true,
                            None,
                        ));
                    }
                    if let Some(folder) = &folder {
                        facts.push(("Folder", folder.clone(), true, None));
                    }
                    if let Some(workspace) = &session.workspace
                        && let Some(note) = &workspace.note
                        && workspace.state != "preparing"
                    {
                        facts.push(("Note", note.clone(), false, None));
                    }
                    if let Some(model) = conversation
                        .as_ref()
                        .and_then(|c| c.settings.as_ref())
                        .and_then(|s| s.model.clone())
                    {
                        facts.push(("Model", model, true, None));
                    }
                    facts.push(("Started", feed_time(&session.created_at), false, None));
                    inset(ui, |ui| {
                        fact_grid(ui, "workspace-facts", &facts);
                        let gone = session.is_terminated
                            && session
                                .workspace
                                .as_ref()
                                .is_some_and(|w| w.state == "removed");
                        if let Some(folder) = folder.filter(|_| !gone) {
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    Button::text(Variant::Secondary, Size::Sm, "Open folder")
                                        .with_icon(Icon::FolderOpen),
                                )
                                .clicked()
                            {
                                open_folder = Some(folder);
                            }
                            if let Some(error) = &self.folder_error {
                                ui.add_space(4.0);
                                widgets::error_line(ui, error);
                            }
                        }
                    });
                });
            });

        if let Some(chat) = self.chat.as_mut() {
            if let Some(key) = toggled
                && !chat.closed_sections.remove(key)
            {
                chat.closed_sections.insert(key);
            }
            if jump.is_some() {
                chat.jump = jump;
            }
        }
        if let Some(folder) = open_folder {
            self.open_folder(&folder);
        }
    }
}

/// Indents section content to line up with the header's text.
fn inset(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
    });
}

/// A section's header row; returns true when clicked.
fn section_header(ui: &mut Ui, title: &str, meta: Option<&str>, open: bool) -> bool {
    let p = palette();
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    let rect = outer.shrink2(vec2(6.0, 2.0));
    let response = ui.interact(rect, ui.id().with(("section", title)), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 8.0, p.hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().text(
        pos2(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::sans(size::LABEL),
        p.muted_foreground,
    );
    let chevron = Rect::from_center_size(
        pos2(rect.right() - 6.0 - 6.0, rect.center().y),
        Vec2::splat(12.0),
    );
    icons::paint(
        ui,
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        chevron,
        p.passive,
    );
    if let Some(meta) = meta {
        ui.painter().text(
            pos2(chevron.left() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            meta,
            theme::mono(size::CAPTION),
            p.passive,
        );
    }
    response.clicked()
}

fn fact_grid(ui: &mut Ui, id: &str, facts: &[(&str, String, bool, Option<Color32>)]) {
    let p = palette();
    let label_w = facts
        .iter()
        .map(|(label, ..)| {
            ui.painter()
                .layout_no_wrap(
                    (*label).to_owned(),
                    theme::sans(size::LABEL),
                    p.muted_foreground,
                )
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let _ = id;
    for (label, value, mono, tint) in facts {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        ui.painter().text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            *label,
            theme::sans(size::LABEL),
            p.muted_foreground,
        );
        let value_rect =
            Rect::from_min_max(pos2(rect.left() + label_w + 16.0, rect.top()), rect.max);
        let font = if *mono {
            theme::mono(size::CAPTION)
        } else {
            theme::sans(size::LABEL)
        };
        widgets::paint_truncated(ui, value_rect, value, font, tint.unwrap_or(p.foreground));
        if ui.rect_contains_pointer(value_rect) {
            response.on_hover_text(value);
        }
    }
}

fn status_dot(ui: &mut Ui, tone: StatusTone) {
    let p = palette();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    let center = rect.center();
    match tone {
        StatusTone::Working => {
            ui.painter()
                .circle_filled(center, 4.0, pulse(ui, p.status_working));
        }
        StatusTone::Waiting => {
            ui.painter().circle_filled(center, 4.0, p.status_in_review);
        }
        StatusTone::Starting => {
            ui.painter().circle_filled(center, 4.0, p.status_working);
        }
        StatusTone::Idle => {
            ui.painter().circle_filled(center, 4.0, p.passive);
        }
        StatusTone::Asleep | StatusTone::Ended => {
            ui.painter()
                .circle_stroke(center, 3.5, Stroke::new(1.0_f32, p.passive));
        }
    }
}

/// `animate-pulse`: the colour breathes between full and half strength.
fn pulse(ui: &Ui, color: Color32) -> Color32 {
    let t = ui.input(|i| i.time);
    ui.ctx().request_repaint();
    let phase = ((t * std::f64::consts::TAU / 2.0).cos() * 0.5 + 0.5) as f32;
    color.gamma_multiply(0.5 + 0.5 * phase)
}

fn paint_tone_dot(ui: &Ui, center: egui::Pos2, radius: f32, tone: FeedTone) {
    let p = palette();
    let color = match tone {
        FeedTone::Now => pulse(ui, p.status_working),
        FeedTone::Good => p.success,
        FeedTone::Warn => p.status_in_review,
        FeedTone::Bad => p.destructive,
        FeedTone::Neutral => p.passive,
    };
    ui.painter().circle_filled(center, radius, color);
}

/// "This turn: 12s, 3 tool calls" or "Last turn finished in 1m 05s, 4 tool calls".
fn turn_line(ui: &Ui, turn: &inspector::TurnSummary) -> String {
    let end = match &turn.completed_at {
        Some(at) => at.clone(),
        None => chrono::Utc::now().to_rfc3339(),
    };
    let took = millis_between(&turn.started_at, &end).map(format_duration);
    if turn.running {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
    let tools = format!(
        "{} tool call{}",
        turn.tools,
        if turn.tools == 1 { "" } else { "s" }
    );
    if turn.running {
        format!(
            "This turn: {}, {tools}",
            took.as_deref().unwrap_or("running")
        )
    } else {
        let verb = if turn.state == "completed" {
            "finished"
        } else {
            turn.state.as_str()
        };
        match took {
            Some(took) => format!("Last turn {verb} in {took}, {tools}"),
            None => format!("Last turn {verb}, {tools}"),
        }
    }
}

/// The file name stays whole; a long folder is cut at its start.
fn paint_path(ui: &Ui, rect: Rect, path: &str) {
    let p = palette();
    let font = theme::mono(size::CAPTION);
    let (dir, name) = match path.rfind('/') {
        Some(cut) => (&path[..=cut], &path[cut + 1..]),
        None => ("", path),
    };
    let name_galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font.clone(), p.foreground);
    let name_w = name_galley.size().x.min(rect.width());
    let room = rect.width() - name_w;
    let mut dir_text = dir.to_owned();
    let measure = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font.clone(), p.passive)
            .size()
            .x
    };
    if !dir_text.is_empty() && measure(&dir_text) > room {
        let chars: Vec<char> = dir.chars().collect();
        let mut start = 0;
        while start < chars.len() {
            let candidate: String = std::iter::once('…')
                .chain(chars[start..].iter().copied())
                .collect();
            if measure(&candidate) <= room {
                dir_text = candidate;
                break;
            }
            start += 1;
        }
        if start >= chars.len() {
            dir_text.clear();
        }
    }
    let y = rect.center().y;
    let mut x = rect.left();
    if !dir_text.is_empty() {
        let galley = ui
            .painter()
            .layout_no_wrap(dir_text, font.clone(), p.passive);
        let w = galley.size().x;
        ui.painter()
            .galley(pos2(x, y - galley.size().y / 2.0), galley, p.passive);
        x += w;
    }
    let clip = Rect::from_min_max(pos2(x, rect.top()), rect.max);
    ui.painter().with_clip_rect(clip).galley(
        pos2(x, y - name_galley.size().y / 2.0),
        name_galley,
        p.foreground,
    );
}
