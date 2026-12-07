//! Lucide icons (assets/icons, ISC licence), the same set lucide-react drew
//! in the Electron app. Each SVG strokes with `currentColor`; it is rewritten
//! to white once so egui's tint paints the icon in any colour.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{self, Color32, ImageSource, Rect, Response, Sense, Ui, Vec2, load::Bytes};

/// White SVG bytes by icon name.
type Cache = Mutex<HashMap<&'static str, Arc<[u8]>>>;

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon { $($variant),* }

        impl Icon {
            fn file(self) -> (&'static str, &'static [u8]) {
                match self {
                    $(Icon::$variant => ($file, include_bytes!(concat!("../assets/icons/", $file, ".svg")))),*
                }
            }
        }
    };
}

icons! {
    ArrowUp => "arrow-up",
    Ban => "ban",
    Brain => "brain",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    Circle => "circle",
    CircleAlert => "circle-alert",
    CircleCheck => "circle-check",
    CircleDot => "circle-dot",
    CircleStop => "circle-stop",
    Copy => "copy",
    FilePen => "file-pen",
    Flag => "flag",
    Folder => "folder",
    FolderOpen => "folder-open",
    FolderX => "folder-x",
    Hand => "hand",
    Info => "info",
    ListChecks => "list-checks",
    ListTodo => "list-todo",
    LoaderCircle => "loader-circle",
    PanelLeft => "panel-left",
    PanelLeftClose => "panel-left-close",
    PanelRight => "panel-right",
    PanelRightClose => "panel-right-close",
    PencilLine => "pencil-line",
    Plus => "plus",
    ShieldAlert => "shield-alert",
    ShieldCheck => "shield-check",
    ShieldQuestion => "shield-question",
    ShieldX => "shield-x",
    Square => "square",
    SquareTerminal => "square-terminal",
    TriangleAlert => "triangle-alert",
    Wrench => "wrench",
    WrapText => "wrap-text",
    X => "x",
}

impl Icon {
    pub fn source(self) -> ImageSource<'static> {
        static WHITE: OnceLock<Cache> = OnceLock::new();
        let (name, raw) = self.file();
        let bytes = WHITE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .entry(name)
            .or_insert_with(|| white(raw))
            .clone();
        ImageSource::Bytes {
            uri: format!("bytes://lucide/{name}.svg").into(),
            bytes: Bytes::Shared(bytes),
        }
    }
}

fn white(raw: &[u8]) -> Arc<[u8]> {
    String::from_utf8_lossy(raw)
        .replace("currentColor", "#ffffff")
        .into_bytes()
        .into()
}

/// Paints `icon` filling `rect`, tinted `color`.
pub fn paint(ui: &Ui, icon: Icon, rect: Rect, color: Color32) {
    egui::Image::new(icon.source())
        .tint(color)
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
}

/// Paints the loader spinning (one turn a second, like `animate-spin`).
pub fn paint_spinner(ui: &Ui, rect: Rect, color: Color32) {
    let time = ui.input(|i| i.time);
    let angle = (time.fract() as f32) * std::f32::consts::TAU;
    egui::Image::new(Icon::LoaderCircle.source())
        .tint(color)
        .rotate(angle, Vec2::splat(0.5))
        .fit_to_exact_size(rect.size())
        .paint_at(ui, rect);
    ui.ctx().request_repaint();
}

/// An icon on its own, `size` square.
pub fn show(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui, icon, rect, color);
    response
}

pub fn spinner(ui: &mut Ui, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_spinner(ui, rect, color);
    response
}

pub fn paint_agent(ui: &Ui, agent: &str, rect: Rect) {
    let source: Option<ImageSource<'static>> = match agent {
        "claude-code" => Some(egui::include_image!("../assets/agents/claude-code.svg")),
        "codex" => Some(egui::include_image!("../assets/agents/codex.svg")),
        "opencode" => Some(egui::include_image!("../assets/agents/opencode-dark.svg")),
        _ => None,
    };
    match source {
        Some(source) => egui::Image::new(source)
            .fit_to_exact_size(rect.size())
            .paint_at(ui, rect),
        None => {
            ui.painter()
                .rect_filled(rect, 3.0, crate::theme::palette().secondary);
        }
    }
}
