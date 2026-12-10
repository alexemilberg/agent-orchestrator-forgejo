//! The composer's controls, after the main app's chat/TurnSettingsBar: the
//! agent and model share one picker on the left (the agent's logo and the
//! model name); the permission picker sits on the right beside send, with an
//! icon and a caret; plan mode is a switch at the foot of its menu and a
//! "Plan" pill while on; the context ring shows how full the window is.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Id, Popup, PopupCloseBehavior, RectAlign, Response, Sense,
    Shape, Stroke, Ui, Vec2, epaint::PathStroke, pos2, vec2,
};

use crate::api::{Models, PermissionMode, TurnSettings, Usage};
use crate::icons::{self, Icon};
use crate::model::settings::{
    self, HARNESSES, Severity, approval_change, approval_choices, context_reading, format_count,
    format_tokens, model_label, model_row_label, offers_plan, permission_label, plan_change,
    selected_approval,
};
use crate::theme::{self, alpha, palette, size};
use crate::widgets::{self, Button, Size, Variant};

/// The main app's permission icons.
fn permission_icon(mode: &str) -> Icon {
    match mode {
        "bypass-permissions" => Icon::ShieldAlert,
        "accept-edits" => Icon::PencilLine,
        "auto" => Icon::ShieldCheck,
        _ => Icon::Hand,
    }
}

const LEAD: f32 = 14.0;

/// A picker's trigger: a 28px ghost pill with 13px text, muted until hovered or open.
fn trigger(
    ui: &mut Ui,
    id: Id,
    enabled: bool,
    lead: impl Fn(&Ui, egui::Rect, Color32),
    label: &str,
    caret: bool,
    tip: &str,
) -> Response {
    let p = palette();
    let font = theme::sans(size::CONTROL);
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, p.foreground);
    job.wrap = egui::text::TextWrapping::truncate_at_width(180.0);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let pad = if caret { 8.0 } else { 12.0 };
    let caret_w = if caret { 4.0 + 12.0 } else { 0.0 };
    let width = pad * 2.0 + LEAD + 4.0 + galley.size().x + caret_w;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (_, rect) = ui.allocate_space(vec2(width, 28.0));
    let response = ui.interact(rect, id, sense);
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&response));
    let hovered = enabled && response.hovered();
    let t = ui
        .ctx()
        .animate_bool_with_time(id.with("pill"), hovered || open, 0.15);
    if t > 0.0 {
        let fill = if open { p.active } else { p.hover };
        ui.painter().rect_filled(
            rect.shrink(4.0 * (1.0 - t)),
            CornerRadius::same(10),
            alpha(fill, t),
        );
    }
    let mut color = if hovered || open {
        p.foreground
    } else {
        p.muted_foreground
    };
    if !enabled {
        color = color.gamma_multiply(0.5);
    }
    let mut x = rect.left() + pad;
    lead(
        ui,
        egui::Rect::from_min_size(pos2(x, rect.center().y - 7.0), Vec2::splat(14.0)),
        color,
    );
    x += LEAD + 4.0;
    ui.painter().galley_with_override_text_color(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley.clone(),
        color,
    );
    if caret {
        let caret_rect = egui::Rect::from_min_size(
            pos2(x + galley.size().x + 4.0, rect.center().y - 6.0),
            Vec2::splat(12.0),
        );
        let angle = if open { std::f32::consts::PI } else { 0.0 };
        egui::Image::new(Icon::ChevronDown.source())
            .tint(color)
            .rotate(angle, Vec2::splat(0.5))
            .fit_to_exact_size(caret_rect.size())
            .paint_at(ui, caret_rect);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if open {
        response
    } else {
        response.on_hover_text(tip)
    }
}

pub struct AgentModelChange {
    pub settings: Option<TurnSettings>,
    pub harness: Option<String>,
}

/// The agent and its model. The menu opens with a rail of agents (only
/// Claude Code runs so far; the others say "Coming later"), then the
/// models. The rail picks the agent only for a chat not started yet.
pub fn agent_model_picker(
    ui: &mut Ui,
    id: Id,
    harness: &str,
    can_switch_agent: bool,
    catalog: Option<&Models>,
    settings: &TurnSettings,
    enabled: bool,
) -> AgentModelChange {
    let p = palette();
    let models = catalog.map_or(&[][..], |c| &c.models);
    let label = model_label(models, settings.model.as_deref());
    let agent = harness.to_owned();
    let response = trigger(
        ui,
        id,
        enabled,
        move |ui, rect, _| icons::paint_agent(ui, &agent, rect),
        &label,
        false,
        "Agent and model",
    );
    let mut out = AgentModelChange {
        settings: None,
        harness: None,
    };
    let agent_name = settings::harness_name(harness).to_owned();
    let selected = settings
        .model
        .clone()
        .or_else(|| models.iter().find(|m| m.default).map(|m| m.id.clone()));
    Popup::menu(&response)
        .align(RectAlign::TOP_START)
        .gap(6.0)
        .frame(widgets::menu_frame())
        .width(256.0)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
            ui.horizontal(|ui| {
                for h in HARNESSES {
                    let checked = h.id == harness;
                    let reason = if !h.available {
                        Some("Coming later")
                    } else if !can_switch_agent && !checked {
                        Some("Starts with the chat")
                    } else {
                        None
                    };
                    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                    if checked {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), p.active);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), p.hover);
                    }
                    let mark = egui::Rect::from_center_size(rect.center(), Vec2::splat(20.0));
                    icons::paint_agent(ui, h.id, mark);
                    if reason.is_some() && !checked {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(8), alpha(p.popover, 0.6));
                    }
                    let name = match reason {
                        Some(reason) => format!("{} ({reason})", h.name),
                        None => h.name.to_owned(),
                    };
                    if response.on_hover_text(name).clicked() && reason.is_none() && !checked {
                        out.harness = Some(h.id.to_owned());
                    }
                }
            });
            ui.add_space(3.0);
            widgets::menu_separator(ui);
            widgets::menu_label(ui, &agent_name);
            if models.is_empty() {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                    widgets::para(
                        ui,
                        format!("The models appear once {agent_name} has started in a chat. Until then it uses its default."),
                        theme::sans(size::LABEL),
                        p.muted_foreground,
                    );
                });
            } else {
                // Only a long list scrolls; a short one sizes the menu to fit.
                let mut rows = |ui: &mut Ui| {
                    for model in models {
                        let active = selected.as_deref() == Some(model.id.as_str());
                        let hint = if model.default { settings::default_resolves_to(model) } else { None };
                        let row = widgets::menu_row(ui, active, 28.0, |ui, _| {
                            widgets::truncated(ui, model_row_label(model), theme::sans(size::LABEL), p.foreground);
                            if let Some(hint) = &hint {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    widgets::text(ui, hint, theme::sans(size::MICRO), alpha(p.muted_foreground, 0.7));
                                });
                            }
                        });
                        if row.clicked() {
                            out.settings = Some(settings::model_change(&model.id));
                        }
                    }
                };
                if models.len() > 8 {
                    egui::ScrollArea::vertical().max_height(288.0).show(ui, rows);
                } else {
                    rows(ui);
                }
            }
        });
    out
}

/// The approval mode, with plan mode as a switch at the foot of its menu.
pub fn permission_picker(
    ui: &mut Ui,
    id: Id,
    catalog: Option<&Models>,
    settings: &TurnSettings,
    enabled: bool,
) -> Option<TurnSettings> {
    let p = palette();
    let all = settings::permission_modes(catalog.map(|c| c.permission_modes.as_slice()));
    let rows = approval_choices(&all);
    let current = selected_approval(settings);
    let label = rows
        .iter()
        .find(|r| r.approval_mode == current)
        .map(permission_label)
        .unwrap_or_else(|| {
            permission_label(&PermissionMode {
                approval_mode: current.clone(),
                name: current.clone(),
                ..Default::default()
            })
        });
    let icon = permission_icon(&current);
    let warn = icon == Icon::ShieldAlert;
    let response = trigger(
        ui,
        id,
        enabled,
        // Never-ask mode is a standing risk: its shield keeps a warning tint.
        move |ui, rect, color| icons::paint(ui, icon, rect, if warn { p.warning } else { color }),
        &label,
        true,
        "Approval policy for the next turn",
    );
    let mut change = None;
    Popup::menu(&response)
        .align(RectAlign::TOP_END)
        .gap(6.0)
        .frame(widgets::menu_frame())
        .width(320.0)
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for row in &rows {
                let active = row.approval_mode == current;
                let unrestricted = row.approval_mode == "bypass-permissions";
                let response = widgets::menu_row(ui, active, 28.0, |ui, _| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let tint = if unrestricted {
                        p.warning
                    } else {
                        p.muted_foreground
                    };
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        icons::show(ui, permission_icon(&row.approval_mode), 16.0, tint);
                    });
                    let text_w = ui.available_width() - 26.0;
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let title = if unrestricted {
                            p.warning
                        } else {
                            p.foreground
                        };
                        widgets::text(ui, permission_label(row), theme::sans(size::LABEL), title);
                        if let Some(description) = &row.description {
                            let color = if unrestricted {
                                alpha(p.warning, 0.8)
                            } else {
                                p.muted_foreground
                            };
                            widgets::para(ui, description, theme::sans(size::CAPTION), color);
                        }
                    });
                    if active {
                        icons::show(ui, Icon::Check, 14.0, p.foreground);
                    }
                });
                if response.clicked() {
                    change = Some(approval_change(&row.approval_mode));
                }
            }
            if offers_plan(&all) {
                ui.add_space(3.0);
                widgets::menu_separator(ui);
                let on = settings.plan();
                let response = widgets::menu_row(ui, false, 32.0, |ui, _| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    icons::show(ui, Icon::ListTodo, 16.0, p.muted_foreground);
                    widgets::text(ui, "Plan mode", theme::sans(size::LABEL), p.foreground);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(28.0, 16.0), Sense::hover());
                        widgets::paint_switch(ui, rect, on);
                    });
                });
                if response.clicked() {
                    change = Some(plan_change(settings, !on));
                }
            }
        });
    change
}

/// While plan mode is on: a pressed "Plan" pill; a click turns it off.
pub fn plan_pill(ui: &mut Ui, settings: &TurnSettings, enabled: bool) -> Option<TurnSettings> {
    if !settings.plan() {
        return None;
    }
    let clicked = ui
        .add(
            Button::text(Variant::Quiet, Size::Sm, "Plan")
                .with_icon(Icon::ListTodo)
                .icon_size(14.0)
                .pressed(true)
                .enabled(enabled)
                .tooltip("Plan mode is on. Click to turn it off"),
        )
        .clicked();
    clicked.then(|| plan_change(settings, false))
}

fn severity_color(severity: Severity) -> Color32 {
    let p = palette();
    match severity {
        Severity::Normal => p.logo_accent,
        Severity::Warn => p.status_in_review,
        Severity::Critical => p.destructive,
    }
}

/// How full the conversation's context window is, as a ring. The fill
/// grows and its colour shifts at 70% and 90%; the details are on hover.
/// Hidden until the agent has reported a window.
pub fn context_meter(ui: &mut Ui, usage: Option<&Usage>) {
    let Some(reading) = context_reading(usage) else {
        return;
    };
    let Some(usage) = usage else { return };
    let p = palette();
    let color = severity_color(reading.severity);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    let center = rect.center();
    let radius = 7.5;
    ui.painter()
        .circle_stroke(center, radius, Stroke::new(2.5_f32, alpha(color, 0.22)));
    if reading.fraction > 0.0 {
        // A nearly empty conversation keeps a visible sliver.
        let sweep = (reading.fraction as f32).max(0.08) * std::f32::consts::TAU;
        let start = -std::f32::consts::FRAC_PI_2;
        let steps = 48;
        let points: Vec<_> = (0..=steps)
            .map(|i| {
                let a = start + sweep * i as f32 / steps as f32;
                center + radius * vec2(a.cos(), a.sin())
            })
            .collect();
        ui.painter()
            .add(Shape::line(points, PathStroke::new(2.5_f32, color)));
    }
    response.on_hover_ui(|ui| {
        ui.set_width(232.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        let tone = match reading.severity {
            Severity::Normal => p.foreground,
            other => severity_color(other),
        };
        ui.horizontal(|ui| {
            widgets::text(
                ui,
                "Context window",
                theme::medium(size::CONTROL),
                p.foreground,
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::text(
                    ui,
                    format!("{}%", reading.percent),
                    theme::medium(size::CONTROL),
                    tone,
                );
            });
        });
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), alpha(p.foreground, 0.1));
        let mut fill = bar;
        fill.set_width(bar.width() * reading.fraction as f32);
        ui.painter().rect_filled(fill, CornerRadius::same(2), color);
        widgets::text(
            ui,
            format!(
                "{} / {} tokens",
                format_tokens(usage.context_used),
                format_tokens(usage.context_window)
            ),
            theme::sans(size::LABEL),
            p.muted_foreground,
        );
        widgets::text(
            ui,
            format!(
                "{} / {}",
                format_count(usage.context_used),
                format_count(usage.context_window)
            ),
            theme::mono(size::CAPTION),
            p.passive,
        );
        match reading.severity {
            Severity::Critical => {
                widgets::para(
                    ui,
                    "The next turn may not fit. Starting a new chat will reclaim room.",
                    theme::sans(size::LABEL),
                    tone,
                );
            }
            Severity::Warn => {
                widgets::para(
                    ui,
                    "Room is running low. A long task may not fit.",
                    theme::sans(size::LABEL),
                    tone,
                );
            }
            Severity::Normal => {}
        }
    });
}

/// A label that shows the shortcut for the hint under a composer.
pub fn caption(ui: &mut Ui, text: &str) {
    let p = palette();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        theme::sans(size::CAPTION),
        p.passive,
    );
}
