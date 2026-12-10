//! The project sidebar: the brand (home), projects with their chats, and the
//! daemon's status. A project's folder icon turns into a chevron under the
//! pointer and shows or hides its chats; a live chat shows an End chat
//! button under the pointer.

use eframe::egui::{self, Align2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::{App, Dialog, DialogKind, View, shortcut_label};
use crate::icons::{self, Icon};
use crate::theme::{self, palette, size};
use crate::widgets::{self, Button, Size, Variant};

impl App {
    pub(crate) fn sidebar(&mut self, ui: &mut Ui) {
        let p = palette();
        let width = ui.available_width();
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        // The active page's project opens when it changes.
        let active = self.view.project_id().map(str::to_owned);
        if active != self.last_active_project {
            if let Some(id) = &active
                && self.prefs.expand(id)
            {
                self.mark_prefs_dirty();
            }
            self.last_active_project = active;
        }

        // The toggle leads the row, where the page header's show button sits when hidden.
        let (top, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(top.shrink2(vec2(6.0, 4.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if row
            .add(
                Button::icon(Variant::Quiet, Size::IconSm, Icon::PanelLeftClose)
                    .tooltip(format!("Hide sidebar ({})", shortcut_label())),
            )
            .clicked()
        {
            self.toggle_sidebar();
        }
        let brand = Rect::from_min_max(pos2(top.left() + 34.0, top.top()), top.max);
        let brand_response = ui.interact(brand, ui.id().with("brand"), Sense::click());
        let galley = ui.painter().layout_no_wrap(
            "Orchestrator".into(),
            theme::semibold(size::CONTROL),
            p.foreground,
        );
        let x = brand.left() + 6.0;
        let text_width = galley.size().x;
        ui.painter().galley(
            pos2(x, brand.center().y - galley.size().y / 2.0),
            galley,
            p.foreground,
        );
        ui.painter().text(
            pos2(x + text_width + 6.0, brand.center().y),
            Align2::LEFT_CENTER,
            "Rust preview",
            theme::sans(size::CONTROL),
            p.passive,
        );
        if brand_response.clicked() {
            self.go_home();
        }
        if brand_response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // "Projects" and the add button.
        let (head, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
        ui.painter().text(
            pos2(head.left() + 12.0, head.center().y),
            Align2::LEFT_CENTER,
            "Projects",
            theme::sans(size::CAPTION),
            p.muted_foreground,
        );
        let add_rect = Rect::from_center_size(
            pos2(head.right() - 6.0 - 12.0, head.center().y),
            Vec2::splat(24.0),
        );
        let ready = self.daemon.is_ready();
        let adding = self.adding;
        if ui
            .put(
                add_rect,
                Button::icon(Variant::Quiet, Size::IconXs, Icon::Plus)
                    .spinning(adding)
                    .enabled(ready && !adding)
                    .tooltip("Add project"),
            )
            .clicked()
        {
            self.add_project();
        }

        let footer_height = 36.0;
        let list_height = (ui.available_height() - footer_height).max(0.0);
        let (list_rect, _) = ui.allocate_exact_size(vec2(width, list_height), Sense::hover());
        let mut list = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::ScrollArea::vertical()
            .id_salt("projects")
            .auto_shrink([false, false])
            .show(&mut list, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                self.project_list(ui);
            });

        // The daemon's status.
        let (foot, _) = ui.allocate_exact_size(vec2(width, footer_height), Sense::hover());
        ui.painter().hline(
            foot.x_range(),
            foot.top() + 0.5,
            Stroke::new(1.0_f32, p.border),
        );
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(foot.shrink2(vec2(12.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 8.0;
        widgets::daemon_glyph(&mut row, &self.daemon, 14.0);
        widgets::text(
            &mut row,
            widgets::daemon_label(&self.daemon),
            theme::sans(size::CAPTION),
            p.muted_foreground,
        );
    }

    fn project_list(&mut self, ui: &mut Ui) {
        let p = palette();
        let pad = 6.0;
        if self.daemon.is_ready() && !self.projects_loading && self.projects.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                widgets::text(ui, "No projects yet", theme::sans(size::CAPTION), p.passive);
            });
            return;
        }
        let selected_project = match &self.view {
            View::Project { id, .. } => Some(id.clone()),
            _ => None,
        };
        let selected_session = match &self.view {
            View::Session { id, .. } => Some(id.clone()),
            _ => None,
        };
        let projects = self.projects.clone();
        for project in &projects {
            let width = ui.available_width();
            let (outer, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
            let rect = outer.shrink2(vec2(pad, 0.0));
            let selected = selected_project.as_deref() == Some(project.id.as_str());
            let open = self.prefs.is_expanded(&project.id);
            let row_id = ui.id().with(("project", &project.id));
            let row_hovered = ui.rect_contains_pointer(rect);

            let toggle_rect = Rect::from_min_size(rect.min + vec2(2.0, 2.0), Vec2::splat(28.0));
            let label_rect = Rect::from_min_max(pos2(toggle_rect.right(), rect.top()), rect.max);
            let fill = if selected {
                Some(p.active)
            } else if row_hovered {
                Some(p.hover)
            } else {
                None
            };
            if let Some(fill) = fill {
                ui.painter().rect_filled(rect, 8.0, fill);
            }

            let toggle = ui.interact(toggle_rect, row_id.with("toggle"), Sense::click());
            let toggle = toggle.on_hover_text(if open { "Hide chats" } else { "Show chats" });
            let icon_rect = Rect::from_center_size(toggle_rect.center(), Vec2::splat(14.0));
            if row_hovered {
                let angle = ui
                    .ctx()
                    .animate_bool_with_time(row_id.with("chevron"), open, 0.15)
                    * std::f32::consts::FRAC_PI_2;
                egui::Image::new(Icon::ChevronRight.source())
                    .tint(p.muted_foreground)
                    .rotate(angle, Vec2::splat(0.5))
                    .fit_to_exact_size(icon_rect.size())
                    .paint_at(ui, icon_rect);
            } else {
                let (icon, color) = if project.folder_missing {
                    (Icon::FolderX, p.passive)
                } else {
                    (
                        Icon::Folder,
                        if selected {
                            p.foreground
                        } else {
                            p.muted_foreground
                        },
                    )
                };
                icons::paint(ui, icon, icon_rect, color);
            }
            if toggle.clicked() {
                self.prefs.toggle(&project.id);
                self.mark_prefs_dirty();
            }

            let label = ui.interact(label_rect, row_id.with("open"), Sense::click());
            let tip = if project.folder_missing {
                format!("{} (folder missing)", project.path)
            } else {
                project.path.clone()
            };
            let label = label.on_hover_text(tip);
            let color = if selected || row_hovered {
                p.foreground
            } else {
                p.muted_foreground
            };
            widgets::paint_truncated(
                ui,
                label_rect.shrink2(vec2(2.0, 0.0)),
                &project.name,
                theme::sans(size::CONTROL),
                color,
            );
            if label.clicked() {
                if self.prefs.expand(&project.id) {
                    self.mark_prefs_dirty();
                }
                self.notice = None;
                self.open_project(&project.id);
            }
            if toggle.hovered() || label.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }

            if !open {
                continue;
            }
            let chats: Vec<_> = self
                .sessions
                .iter()
                .filter(|s| s.project_id == project.id)
                .cloned()
                .collect();
            if chats.is_empty() {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
                ui.painter().text(
                    pos2(rect.left() + pad + 28.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    "No chats yet",
                    theme::sans(size::CAPTION),
                    p.passive,
                );
                continue;
            }
            for chat in &chats {
                let (outer, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
                let rect = outer.shrink2(vec2(pad, 0.0));
                let current = selected_session.as_deref() == Some(chat.id.as_str());
                let hovered = ui.rect_contains_pointer(rect);
                let id = ui.id().with(("chat", &chat.id));
                let fill = if current {
                    Some(p.active)
                } else if hovered {
                    Some(p.hover)
                } else {
                    None
                };
                if let Some(fill) = fill {
                    ui.painter().rect_filled(rect, 8.0, fill);
                }
                let live = !chat.is_terminated;
                let end_rect = Rect::from_center_size(
                    pos2(rect.right() - 4.0 - 12.0, rect.center().y),
                    Vec2::splat(24.0),
                );
                let title = chat.title();
                let body = Rect::from_min_max(
                    rect.min,
                    pos2(
                        if hovered && live {
                            end_rect.left()
                        } else {
                            rect.right()
                        },
                        rect.bottom(),
                    ),
                );
                let response = ui
                    .interact(body, id, Sense::click())
                    .on_hover_text(format!("{title} ({})", chat.display_status));
                let glyph = Rect::from_center_size(
                    pos2(rect.left() + 28.0 + 6.0, rect.center().y),
                    Vec2::splat(12.0),
                );
                widgets::paint_session_glyph(ui, glyph, &chat.status);
                let text_rect = Rect::from_min_max(
                    pos2(glyph.right() + 8.0, rect.top()),
                    pos2(body.right() - 6.0, rect.bottom()),
                );
                let color = if current || hovered {
                    p.foreground
                } else {
                    p.muted_foreground
                };
                widgets::paint_truncated(ui, text_rect, &title, theme::sans(size::LABEL), color);
                if response.clicked() {
                    let project_id = project.id.clone();
                    self.open_session(&project_id, &chat.id);
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                // Row actions show under the pointer, as in the main app.
                if live && hovered {
                    let end = ui.put(
                        end_rect,
                        Button::icon(Variant::DestructiveGhost, Size::IconXs, Icon::CircleStop)
                            .icon_size(14.0)
                            .tooltip("End chat"),
                    );
                    if end.clicked() {
                        self.dialog = Some(Dialog {
                            kind: DialogKind::EndChat {
                                session_id: chat.id.clone(),
                                title,
                            },
                            busy: false,
                            error: None,
                        });
                    }
                }
            }
        }
        ui.add_space(8.0);
    }
}
