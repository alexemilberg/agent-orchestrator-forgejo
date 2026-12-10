//! The main app's dark theme (frontend/src/styles/tokens.css), as egui
//! colours, fonts and sizes. Colours are written the way tokens.css writes
//! them (oklch, hex, alpha mixes) and converted at startup, so a value can
//! be checked against the CSS by eye.

use std::sync::{Arc, OnceLock};

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
};

/// The palette, resolved once.
pub struct Palette {
    pub background: Color32,
    pub foreground: Color32,
    pub card: Color32,
    pub popover: Color32,
    pub primary: Color32,
    pub primary_foreground: Color32,
    pub secondary: Color32,
    pub muted_foreground: Color32,
    pub passive: Color32,
    pub destructive: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub border_overlay: Color32,
    pub ring: Color32,
    pub sidebar: Color32,
    pub hover: Color32,
    pub active: Color32,
    pub status_working: Color32,
    pub status_in_review: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub logo_accent: Color32,
    pub link: Color32,
    pub inline_code: Color32,
    pub term_red: Color32,
    pub term_green: Color32,
    pub term_yellow: Color32,
    pub term_blue: Color32,
    pub term_magenta: Color32,
    pub term_cyan: Color32,
}

pub fn palette() -> &'static Palette {
    static PALETTE: OnceLock<Palette> = OnceLock::new();
    PALETTE.get_or_init(|| {
        let foreground = oklch(0.970, 0.002, 85.0);
        let destructive = hex(0xfb4934);
        Palette {
            background: oklch(0.222, 0.002, 75.0),
            foreground,
            card: oklch(0.260, 0.002, 75.0),
            popover: oklch(0.308, 0.002, 75.0),
            primary: oklch(0.905, 0.002, 85.0),
            primary_foreground: oklch(0.222, 0.002, 75.0),
            secondary: oklch(0.303, 0.002, 75.0),
            muted_foreground: oklch(0.730, 0.003, 80.0),
            passive: oklch(0.48, 0.0, 0.0),
            destructive,
            border: alpha(Color32::WHITE, 0.07),
            border_strong: alpha(Color32::WHITE, 0.10),
            border_overlay: alpha(Color32::WHITE, 0.10),
            ring: oklch(0.620, 0.002, 75.0),
            sidebar: oklch(0.192, 0.002, 75.0),
            hover: alpha(foreground, 0.04),
            active: alpha(foreground, 0.07),
            status_working: hex(0x60a5fa),
            status_in_review: hex(0xf59e0b),
            success: hex(0x4ade80),
            warning: hex(0xf06445),
            logo_accent: hex(0x338ad3),
            link: hex(0x66a4de),
            inline_code: hex(0x66a4de),
            term_red: hex(0xf05d5e),
            term_green: hex(0x44c97a),
            term_yellow: hex(0xe5c34b),
            term_blue: hex(0x5b9cff),
            term_magenta: hex(0xc678dd),
            term_cyan: hex(0x56b6c2),
        }
    })
}

/// The type scale (tokens.css `--font-size-*`), in points.
pub mod size {
    pub const MICRO: f32 = 10.0;
    pub const CAPTION: f32 = 11.0;
    pub const LABEL: f32 = 12.0;
    pub const CONTROL: f32 = 13.0;
    pub const BODY: f32 = 14.0;
    pub const SUBTITLE: f32 = 15.0;
    pub const HEADING_SM: f32 = 17.0;
}

/// Radii (tokens.css `--radius: 0.625rem` and its multiples).
pub mod radius {
    pub const SM: u8 = 6;
    pub const MD: u8 = 8;
    pub const LG: u8 = 10;
    pub const PANEL: u8 = 14;
}

pub const MEDIUM: &str = "geist-medium";
pub const SEMIBOLD: &str = "geist-semibold";
pub const ITALIC: &str = "geist-italic";

pub fn sans(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn italic(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ITALIC.into()))
}

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(
        &mut fonts,
        "geist",
        include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    );
    add(
        &mut fonts,
        MEDIUM,
        include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    );
    add(
        &mut fonts,
        SEMIBOLD,
        include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    );
    add(
        &mut fonts,
        ITALIC,
        include_bytes!("../assets/fonts/Geist-Italic.ttf"),
    );
    add(
        &mut fonts,
        "geist-mono",
        include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    );

    // egui's own fonts stay behind Geist as fallbacks (symbols, emoji).
    let fallbacks: Vec<String> = fonts.families[&FontFamily::Proportional].clone();
    let family = |first: &str| {
        let mut list = vec![first.to_owned()];
        list.extend(fallbacks.iter().cloned());
        list
    };
    fonts
        .families
        .insert(FontFamily::Proportional, family("geist"));
    fonts
        .families
        .insert(FontFamily::Name(MEDIUM.into()), family(MEDIUM));
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), family(SEMIBOLD));
    fonts
        .families
        .insert(FontFamily::Name(ITALIC.into()), family(ITALIC));
    let mut mono_list = vec!["geist-mono".to_owned()];
    mono_list.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    mono_list.extend(fallbacks.iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono_list);
    ctx.set_fonts(fonts);

    let p = palette();
    ctx.style_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, sans(size::CAPTION)),
            (TextStyle::Body, sans(size::BODY)),
            (TextStyle::Button, sans(size::CONTROL)),
            (TextStyle::Heading, semibold(size::HEADING_SM)),
            (TextStyle::Monospace, mono(size::LABEL)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.interaction.selectable_labels = true;
        style.animation_time = 0.15;

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.override_text_color = None;
        v.panel_fill = p.background;
        v.window_fill = p.popover;
        v.window_stroke = Stroke::new(1.0_f32, p.border_overlay);
        v.window_corner_radius = CornerRadius::same(radius::PANEL);
        v.menu_corner_radius = CornerRadius::same(radius::LG);
        v.extreme_bg_color = p.card;
        v.faint_bg_color = p.card;
        v.code_bg_color = p.secondary;
        v.hyperlink_color = p.link;
        v.warn_fg_color = p.status_in_review;
        v.error_fg_color = p.destructive;
        v.selection.bg_fill = alpha(p.logo_accent, 0.45);
        v.selection.stroke = Stroke::new(1.0_f32, p.foreground);
        v.popup_shadow = egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(90),
        };
        v.window_shadow = v.popup_shadow;
        v.text_cursor.stroke = Stroke::new(1.5_f32, p.foreground);

        let w = &mut v.widgets;
        w.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.foreground);
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
        w.noninteractive.bg_fill = p.background;
        w.noninteractive.weak_bg_fill = p.background;
        for (state, fill) in [
            (&mut w.inactive, p.secondary),
            (&mut w.hovered, mix(p.secondary, Color32::WHITE, 0.06)),
            (&mut w.active, mix(p.secondary, Color32::WHITE, 0.10)),
            (&mut w.open, p.secondary),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0_f32, p.foreground);
            state.corner_radius = CornerRadius::same(radius::MD);
            state.expansion = 0.0;
        }
        w.inactive.fg_stroke = Stroke::new(1.0_f32, p.muted_foreground);
    });
}

/// `oklch(l c h)` to sRGB.
pub fn oklch(l: f32, c: f32, h_degrees: f32) -> Color32 {
    let h = h_degrees.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_.powi(3), m_.powi(3), s_.powi(3));
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    let encode = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        let v = if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(encode(r), encode(g), encode(bl))
}

pub fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// `color` at `opacity` (0..1), like `color-mix(in oklch, color X%, transparent)`.
pub fn alpha(color: Color32, opacity: f32) -> Color32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        r,
        g,
        b,
        (f32::from(a) * opacity.clamp(0.0, 1.0)).round() as u8,
    )
}

/// `amount` of the way from `a` to `b`, per channel (opaque colours).
pub fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let t = amount.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_oklch_like_the_browser() {
        // Neutral greys: oklch(0.48 0 0) is about #5e5e5e in a browser.
        let grey = oklch(0.48, 0.0, 0.0);
        assert!((0x5d..=0x5f).contains(&grey.r()), "{grey:?}");
        assert_eq!((grey.r(), grey.r()), (grey.g(), grey.b()));
        assert_eq!(oklch(1.0, 0.0, 0.0), Color32::WHITE);
        assert_eq!(oklch(0.0, 0.0, 0.0), Color32::BLACK);
    }

    #[test]
    fn mixes_alpha() {
        assert_eq!(alpha(Color32::WHITE, 0.5).to_srgba_unmultiplied()[3], 128);
        assert_eq!(
            mix(Color32::BLACK, Color32::WHITE, 0.5),
            Color32::from_rgb(128, 128, 128)
        );
    }
}
