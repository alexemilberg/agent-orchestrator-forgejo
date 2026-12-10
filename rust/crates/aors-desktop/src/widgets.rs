//! The app's few building blocks, after the Electron app's shadcn
//! primitives (components/ui) and DESIGN.md: buttons in their variants and
//! sizes, the ghost hover pill, banners, detail lists, status glyphs and the
//! option menu panel.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, Widget, WidgetInfo, WidgetText, WidgetType,
};

use crate::backend::DaemonState;
use crate::icons::{self, Icon};
use crate::theme::{self, alpha, mix, palette, radius, size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// The one main action in a region.
    Primary,
    /// Quiet filled surface for secondary actions.
    Secondary,
    /// Transparent, rests muted and brightens on hover: toolbar and row actions.
    Quiet,
    /// Danger fill for irreversible actions.
    Destructive,
    /// Quiet action with a red-tinted hover pill: remove, delete, end.
    DestructiveGhost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// 28px, 12px text.
    Sm,
    /// 32px, 14px text.
    Default,
    /// 24px square.
    IconXs,
    /// 28px square.
    IconSm,
}

pub struct Button {
    variant: Variant,
    size: Size,
    icon: Option<Icon>,
    icon_size: Option<f32>,
    spinner: bool,
    label: Option<String>,
    enabled: bool,
    pressed: bool,
    tooltip: Option<String>,
    icon_color: Option<Color32>,
}

impl Button {
    pub fn new(variant: Variant, size: Size) -> Self {
        Self {
            variant,
            size,
            icon: None,
            icon_size: None,
            spinner: false,
            label: None,
            enabled: true,
            pressed: false,
            tooltip: None,
            icon_color: None,
        }
    }

    pub fn icon(variant: Variant, size: Size, icon: Icon) -> Self {
        Self::new(variant, size).with_icon(icon)
    }

    pub fn text(variant: Variant, size: Size, label: impl Into<String>) -> Self {
        Self::new(variant, size).label(label)
    }

    pub fn with_icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn icon_color(mut self, color: Color32) -> Self {
        self.icon_color = Some(color);
        self
    }

    /// Shows the spinning loader instead of the icon.
    pub fn spinning(mut self, spinning: bool) -> Self {
        self.spinner = spinning;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shown pressed (`aria-pressed`, an open menu).
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
}

impl Widget for Button {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = palette();
        let (height, font_size, pad) = match self.size {
            Size::Sm => (28.0, size::LABEL, 10.0),
            Size::Default => (32.0, size::BODY, 12.0),
            Size::IconXs => (24.0, size::LABEL, 0.0),
            Size::IconSm => (28.0, size::LABEL, 0.0),
        };
        let emphasis = matches!(self.variant, Variant::Primary | Variant::Destructive);
        let font = if emphasis {
            theme::medium(font_size)
        } else {
            theme::sans(font_size)
        };
        let square = matches!(self.size, Size::IconXs | Size::IconSm);
        let icon_size = self.icon_size.unwrap_or(16.0);
        let galley = self.label.as_ref().map(|label| {
            ui.painter()
                .layout_no_wrap(label.clone(), font.clone(), Color32::WHITE)
        });
        let has_icon = self.icon.is_some() || self.spinner;
        let width = if square {
            height
        } else {
            let text_w = galley.as_ref().map_or(0.0, |g| g.size().x);
            let icon_w = if has_icon { icon_size } else { 0.0 };
            let gap = if has_icon && galley.is_some() {
                6.0
            } else {
                0.0
            };
            pad * 2.0 + icon_w + gap + text_w
        };
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                self.enabled,
                self.label
                    .clone()
                    .or_else(|| self.tooltip.clone())
                    .unwrap_or_default(),
            )
        });

        if ui.is_rect_visible(rect) {
            let hovered = self.enabled && response.hovered();
            let down = self.enabled && response.is_pointer_button_down_on();
            let focused = response.has_focus();
            let open = self.pressed;
            let corner = CornerRadius::same(radius::MD);
            let fade = |c: Color32| {
                if self.enabled {
                    c
                } else {
                    c.gamma_multiply(0.5)
                }
            };
            let painter = ui.painter();

            let fg = match self.variant {
                Variant::Primary => p.primary_foreground,
                Variant::Destructive => Color32::WHITE,
                Variant::Secondary => p.foreground,
                Variant::Quiet => {
                    if hovered || focused || open {
                        p.foreground
                    } else {
                        p.muted_foreground
                    }
                }
                Variant::DestructiveGhost => {
                    if hovered || focused {
                        p.destructive
                    } else {
                        p.muted_foreground
                    }
                }
            };

            match self.variant {
                Variant::Primary | Variant::Secondary | Variant::Destructive => {
                    let base = match self.variant {
                        Variant::Primary => p.primary,
                        Variant::Destructive => p.destructive,
                        _ => p.secondary,
                    };
                    let face = if down || open {
                        mix(base, Color32::BLACK, 0.14)
                    } else if hovered {
                        mix(base, Color32::BLACK, 0.07)
                    } else {
                        base
                    };
                    let edge = if matches!(self.variant, Variant::Secondary) {
                        alpha(p.foreground, 0.04)
                    } else {
                        mix(base, Color32::BLACK, 0.13)
                    };
                    painter.rect(
                        rect,
                        corner,
                        fade(face),
                        Stroke::new(1.0_f32, fade(edge)),
                        egui::StrokeKind::Inside,
                    );
                    if emphasis && self.enabled {
                        // The classic button's soft top highlight.
                        let top = Rect::from_min_size(
                            rect.min + Vec2::new(1.0, 1.0),
                            Vec2::new(rect.width() - 2.0, 1.0),
                        );
                        painter.rect_filled(top, 0.0, Color32::from_white_alpha(28));
                    }
                }
                Variant::Quiet | Variant::DestructiveGhost => {
                    // The ghost pill: inset 4px at rest, grows to the edge under the pointer.
                    let shown = hovered || focused || down || open;
                    let t = ui
                        .ctx()
                        .animate_bool_with_time(response.id.with("pill"), shown, 0.15);
                    if t > 0.0 {
                        let inset = 4.0 * (1.0 - t);
                        let fill = match (self.variant, down || open) {
                            (Variant::DestructiveGhost, true) => alpha(p.destructive, 0.20),
                            (Variant::DestructiveGhost, false) => alpha(p.destructive, 0.12),
                            (_, true) => p.active,
                            (_, false) => p.hover,
                        };
                        painter.rect_filled(rect.shrink(inset), corner, alpha(fill, t));
                    }
                }
            }
            if focused {
                painter.rect_stroke(
                    rect.expand(2.0),
                    corner,
                    Stroke::new(2.0_f32, p.ring),
                    egui::StrokeKind::Outside,
                );
            }

            let fg = fade(fg);
            let content_w = if square { icon_size } else { width - pad * 2.0 };
            let mut x = rect.center().x - content_w / 2.0;
            if has_icon {
                let icon_rect = Rect::from_min_size(
                    egui::pos2(x, rect.center().y - icon_size / 2.0),
                    Vec2::splat(icon_size),
                );
                let color = self.icon_color.map_or(fg, fade);
                if self.spinner {
                    icons::paint_spinner(ui, icon_rect, color);
                } else if let Some(icon) = self.icon {
                    icons::paint(ui, icon, icon_rect, color);
                }
                x += icon_size + 6.0;
            }
            if let Some(galley) = galley {
                let pos = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
                ui.painter()
                    .galley_with_override_text_color(pos, galley, fg);
            }
        }

        if let Some(tip) = self.tooltip {
            response = if self.enabled {
                response.on_hover_text(tip)
            } else {
                response.on_disabled_hover_text(tip)
            };
        }
        if self.enabled && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        response
    }
}

/// A row-sized clickable area with the hover and selected fills of the
/// sidebar rows. Returns the response; the caller paints the content.
pub fn row(ui: &mut Ui, rect: Rect, id: egui::Id, selected: bool) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let p = palette();
    let fill = if selected {
        Some(p.active)
    } else if response.hovered() {
        Some(p.hover)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius::MD), fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(radius::MD),
            Stroke::new(2.0_f32, p.ring),
            egui::StrokeKind::Inside,
        );
    }
    response
}

/// Plain text in a font and colour.
pub fn text(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(
        RichText::new(text).font(font).color(color),
    ))
}

/// Text that wraps.
pub fn para(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).wrap())
}

/// One line, cut with an ellipsis when it does not fit.
pub fn truncated(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).truncate())
}

/// Paints one line of text into `rect`, cut with an ellipsis; returns its width.
pub fn paint_truncated(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(0.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let width = galley.size().x;
    let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .with_clip_rect(rect.expand(1.0))
        .galley(pos, galley, color);
    width
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Error,
    Info,
}

/// A card with an alert icon and a title, and optional content below.
pub fn banner(ui: &mut Ui, tone: Tone, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    let p = palette();
    Frame::new()
        .fill(p.card)
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let color = if tone == Tone::Error {
                    p.destructive
                } else {
                    p.muted_foreground
                };
                ui.add_space(0.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 20.0), Sense::hover());
                icons::paint(
                    ui,
                    Icon::CircleAlert,
                    Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
                    color,
                );
                para(ui, title, theme::sans(size::BODY), p.foreground);
            });
            add_contents(ui);
        });
}

/// An error line under a control.
pub fn error_line(ui: &mut Ui, message: &str) {
    para(ui, message, theme::sans(size::LABEL), palette().destructive);
}

/// A two-column list of labels and values.
pub fn detail_list(ui: &mut Ui, id: &str, rows: &[(&str, String, bool, bool)]) {
    let p = palette();
    egui::Grid::new(id)
        .num_columns(2)
        .spacing(Vec2::new(24.0, 8.0))
        .show(ui, |ui| {
            for (label, value, mono, muted) in rows {
                text(ui, *label, theme::sans(size::BODY), p.muted_foreground);
                let font = if *mono {
                    theme::mono(size::LABEL)
                } else {
                    theme::sans(size::BODY)
                };
                let color = if *muted {
                    p.muted_foreground
                } else {
                    p.foreground
                };
                ui.add(egui::Label::new(RichText::new(value).font(font).color(color)).wrap());
                ui.end_row();
            }
        });
}

/// One fixed status slot (DESIGN.md, status glyph rules): a blue spinner
/// while working, an amber question mark while it waits on the user, a muted
/// dot when idle, a hollow ring once it has stopped.
pub fn paint_session_glyph(ui: &Ui, rect: Rect, status: &str) {
    let p = palette();
    let center = rect.center();
    match status {
        "working" => icons::paint_spinner(
            ui,
            Rect::from_center_size(center, Vec2::splat(12.0)),
            p.status_working,
        ),
        "needs_input" => {
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                "?",
                theme::semibold(size::CAPTION),
                p.status_in_review,
            );
        }
        "exited" | "terminated" => {
            ui.painter()
                .circle_stroke(center, 3.5, Stroke::new(1.0_f32, p.passive));
        }
        _ => {
            ui.painter().circle_filled(center, 4.0, p.passive);
        }
    }
}

pub fn session_glyph(ui: &mut Ui, status: &str, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    paint_session_glyph(ui, rect, status);
    response.on_hover_text(label)
}

pub fn daemon_label(state: &DaemonState) -> &'static str {
    match state {
        DaemonState::Starting => "Starting daemon",
        DaemonState::Ready { .. } => "Daemon connected",
        DaemonState::Failed { .. } => "Daemon not running",
    }
}

pub fn daemon_glyph(ui: &mut Ui, state: &DaemonState, size: f32) {
    let p = palette();
    match state {
        DaemonState::Starting => {
            icons::spinner(ui, size, p.status_working);
        }
        DaemonState::Ready { .. } => {
            icons::show(ui, Icon::CircleCheck, size, p.success);
        }
        DaemonState::Failed { .. } => {
            icons::show(ui, Icon::CircleAlert, size, p.destructive);
        }
    }
}

/// The option menu panel (`settings-menu-surface`).
pub fn menu_frame() -> Frame {
    let p = palette();
    Frame::new()
        .fill(p.popover)
        .stroke(Stroke::new(1.0_f32, p.border_overlay))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(4))
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(100),
        })
}

/// A menu row: full width, highlighted under the pointer or when `active`.
/// `add` lays out the row's content left to right.
pub fn menu_row(
    ui: &mut Ui,
    active: bool,
    min_height: f32,
    add: impl FnOnce(&mut Ui, bool),
) -> Response {
    let p = palette();
    let width = ui.available_width();
    let response = ui
        .scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
            let hovered = ui.response().hovered();
            let rect = ui.max_rect();
            let bg_index = ui.painter().add(egui::Shape::Noop);
            let inner = Frame::new()
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_min_width(width - 16.0);
                    ui.set_min_height(min_height - 12.0);
                    ui.spacing_mut().interact_size.y = (min_height - 12.0).max(0.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        add(ui, hovered || active);
                    });
                });
            let full =
                Rect::from_min_size(rect.min, Vec2::new(width, inner.response.rect.height()));
            if hovered || active {
                ui.painter().set(
                    bg_index,
                    egui::Shape::rect_filled(full, CornerRadius::same(radius::MD), p.hover),
                );
            }
        })
        .response;
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// A small caption above a group of menu rows.
pub fn menu_label(ui: &mut Ui, text: &str) {
    Frame::new()
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            self::text(ui, text, theme::sans(size::MICRO), palette().passive);
        });
}

/// A hairline across a menu.
pub fn menu_separator(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = ui.cursor().top() + 2.0;
    ui.painter().hline(
        rect.left() - 4.0..=rect.right() + 4.0,
        y,
        Stroke::new(1.0_f32, palette().border),
    );
    ui.add_space(5.0);
}

/// A switch's look (the row around it is the control).
pub fn paint_switch(ui: &Ui, rect: Rect, on: bool) {
    let p = palette();
    let track = Rect::from_center_size(rect.center(), Vec2::new(28.0, 16.0));
    let fill = if on {
        p.primary
    } else {
        alpha(p.foreground, 0.2)
    };
    ui.painter().rect_filled(track, CornerRadius::same(8), fill);
    let x = if on {
        track.right() - 8.0
    } else {
        track.left() + 8.0
    };
    ui.painter()
        .circle_filled(egui::pos2(x, track.center().y), 6.0, p.background);
}

/// Adds a widget text with a font override, for `RichText` call sites.
pub fn rich(text: impl Into<String>, font: FontId, color: Color32) -> WidgetText {
    RichText::new(text).font(font).color(color).into()
}
