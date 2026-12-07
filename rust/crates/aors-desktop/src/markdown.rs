//! Assistant replies as GitHub-flavoured markdown. Links open in the user's
//! browser (https only); raw HTML is not rendered. Code blocks get a header
//! with their language, wrap and copy; labelled ones are syntax highlighted.
//! While a reply streams, new words fade in over 250 ms, as the main app's
//! chat does.
//!
//! A reply is parsed once per revision ([`Doc::parse`], cached by the
//! caller) and laid out every frame; egui caches the text layout itself.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Id, Margin, Sense, Stroke, TextFormat, Ui, Vec2,
    text::{LayoutJob, TextWrapping},
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::highlight::{self, Style};
use crate::icons::Icon;
use crate::theme::{self, palette, radius, size};
use crate::widgets::{Button, Size, Variant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    /// Where the span starts in the source, for the stream fade.
    pub src: usize,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub spans: Vec<Span>,
}

impl Inline {
    #[cfg(test)]
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Inline),
    Heading(Inline),
    List {
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Code {
        lang: Option<String>,
        code: String,
        spans: Option<Vec<(Range<usize>, Style)>>,
    },
    Quote(Vec<Block>),
    Table {
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
    },
    Rule,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

enum Container {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Item(Vec<Block>),
}

impl Container {
    fn blocks(&mut self) -> &mut Vec<Block> {
        match self {
            Container::Root(b) | Container::Quote(b) | Container::Item(b) => b,
            Container::List { items, .. } => {
                if items.is_empty() {
                    items.push(Vec::new());
                }
                items.last_mut().unwrap()
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum InlineKind {
    Para,
    Heading,
    Cell,
}

#[derive(Default)]
struct Styles {
    bold: u32,
    italic: u32,
    strike: u32,
    link: Vec<String>,
}

/// A table being parsed: its head, its rows, and the row in progress.
type TableState = (Vec<Inline>, Vec<Vec<Inline>>, Vec<Inline>);

struct Builder {
    stack: Vec<Container>,
    inline: Option<(InlineKind, Inline)>,
    styles: Styles,
    code: Option<(Option<String>, String)>,
    table: Option<TableState>,
}

impl Builder {
    fn push_block(&mut self, block: Block) {
        self.stack.last_mut().unwrap().blocks().push(block);
    }

    /// Ends a paragraph that a tight list item started without a tag.
    fn flush(&mut self) {
        if let Some((kind, inline)) = self.inline.take() {
            match kind {
                InlineKind::Para if !inline.spans.is_empty() => {
                    self.push_block(Block::Para(inline))
                }
                InlineKind::Heading => self.push_block(Block::Heading(inline)),
                InlineKind::Cell => self.inline = Some((kind, inline)),
                InlineKind::Para => {}
            }
        }
    }

    fn text(&mut self, text: &str, src: usize, code: bool) {
        if let Some((_, code_text)) = self.code.as_mut() {
            code_text.push_str(text);
            return;
        }
        let inline = &mut self
            .inline
            .get_or_insert_with(|| (InlineKind::Para, Inline::default()))
            .1;
        inline.spans.push(Span {
            text: text.to_owned(),
            src,
            bold: self.styles.bold > 0,
            italic: self.styles.italic > 0,
            strike: self.styles.strike > 0,
            code,
            link: self.styles.link.last().cloned(),
        });
    }
}

impl Doc {
    pub fn parse(source: &str) -> Doc {
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let mut b = Builder {
            stack: vec![Container::Root(Vec::new())],
            inline: None,
            styles: Styles::default(),
            code: None,
            table: None,
        };
        for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
            match event {
                Event::Start(tag) => match tag {
                    Tag::Paragraph => {
                        b.flush();
                        b.inline = Some((InlineKind::Para, Inline::default()));
                    }
                    Tag::Heading { .. } => {
                        b.flush();
                        b.inline = Some((InlineKind::Heading, Inline::default()));
                    }
                    Tag::BlockQuote(_) => {
                        b.flush();
                        b.stack.push(Container::Quote(Vec::new()));
                    }
                    Tag::List(start) => {
                        b.flush();
                        b.stack.push(Container::List {
                            start,
                            items: Vec::new(),
                        });
                    }
                    Tag::Item => {
                        b.flush();
                        b.stack.push(Container::Item(Vec::new()));
                    }
                    Tag::CodeBlock(kind) => {
                        b.flush();
                        let lang = match kind {
                            CodeBlockKind::Fenced(info) => {
                                info.split_whitespace().next().map(str::to_owned)
                            }
                            CodeBlockKind::Indented => None,
                        };
                        b.code = Some((lang, String::new()));
                    }
                    Tag::Table(_) => {
                        b.flush();
                        b.table = Some((Vec::new(), Vec::new(), Vec::new()));
                    }
                    Tag::TableHead | Tag::TableRow => {
                        if let Some(t) = b.table.as_mut() {
                            t.2.clear();
                        }
                    }
                    Tag::TableCell => b.inline = Some((InlineKind::Cell, Inline::default())),
                    Tag::Emphasis => b.styles.italic += 1,
                    Tag::Strong => b.styles.bold += 1,
                    Tag::Strikethrough => b.styles.strike += 1,
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        b.styles.link.push(dest_url.to_string())
                    }
                    _ => {}
                },
                Event::End(tag) => match tag {
                    TagEnd::Paragraph | TagEnd::Heading(_) => b.flush(),
                    TagEnd::BlockQuote(_) => {
                        b.flush();
                        if let Some(Container::Quote(blocks)) = b.stack.pop() {
                            b.push_block(Block::Quote(blocks));
                        }
                    }
                    TagEnd::List(_) => {
                        b.flush();
                        if let Some(Container::List { start, items }) = b.stack.pop() {
                            b.push_block(Block::List { start, items });
                        }
                    }
                    TagEnd::Item => {
                        b.flush();
                        if let Some(Container::Item(blocks)) = b.stack.pop()
                            && let Some(Container::List { items, .. }) = b.stack.last_mut()
                        {
                            items.push(blocks);
                        }
                    }
                    TagEnd::CodeBlock => {
                        if let Some((lang, mut code)) = b.code.take() {
                            if code.ends_with('\n') {
                                code.pop();
                            }
                            let spans = highlight::highlight(lang.as_deref(), &code);
                            b.push_block(Block::Code { lang, code, spans });
                        }
                    }
                    TagEnd::TableCell => {
                        if let (Some((_, cell)), Some(t)) = (b.inline.take(), b.table.as_mut()) {
                            t.2.push(cell);
                        }
                    }
                    TagEnd::TableHead => {
                        if let Some(t) = b.table.as_mut() {
                            t.0 = std::mem::take(&mut t.2);
                        }
                    }
                    TagEnd::TableRow => {
                        if let Some(t) = b.table.as_mut() {
                            let row = std::mem::take(&mut t.2);
                            t.1.push(row);
                        }
                    }
                    TagEnd::Table => {
                        if let Some((head, rows, _)) = b.table.take() {
                            b.push_block(Block::Table { head, rows });
                        }
                    }
                    TagEnd::Emphasis => b.styles.italic = b.styles.italic.saturating_sub(1),
                    TagEnd::Strong => b.styles.bold = b.styles.bold.saturating_sub(1),
                    TagEnd::Strikethrough => b.styles.strike = b.styles.strike.saturating_sub(1),
                    TagEnd::Link | TagEnd::Image => {
                        b.styles.link.pop();
                    }
                    _ => {}
                },
                Event::Text(text) => b.text(&text, range.start, false),
                Event::Code(text) => b.text(&text, range.start, true),
                Event::SoftBreak => b.text(" ", range.start, false),
                Event::HardBreak => b.text("\n", range.start, false),
                Event::TaskListMarker(done) => {
                    b.text(if done { "[x] " } else { "[ ] " }, range.start, false)
                }
                Event::Rule => {
                    b.flush();
                    b.push_block(Block::Rule);
                }
                // Raw HTML is not rendered, as in the Electron app.
                _ => {}
            }
        }
        b.flush();
        // A reply cut off mid-stream can leave containers open.
        if let Some((lang, code)) = b.code.take() {
            let spans = highlight::highlight(lang.as_deref(), &code);
            b.push_block(Block::Code { lang, code, spans });
        }
        while b.stack.len() > 1 {
            let block = match b.stack.pop().unwrap() {
                Container::Quote(blocks) => Block::Quote(blocks),
                Container::List { start, items } => Block::List { start, items },
                Container::Item(blocks) => {
                    if let Some(Container::List { items, .. }) = b.stack.last_mut() {
                        items.push(blocks);
                    }
                    continue;
                }
                Container::Root(_) => unreachable!(),
            };
            b.push_block(block);
        }
        match b.stack.pop() {
            Some(Container::Root(blocks)) => Doc { blocks },
            _ => Doc::default(),
        }
    }
}

/// When each part of a streaming reply arrived, so new words fade in.
#[derive(Debug, Default)]
pub struct Fade {
    /// (source byte offset, time it appeared), ascending.
    marks: Vec<(usize, f64)>,
    seen: usize,
}

/// The main app's stream fade (MOTION_MS.slow).
pub const FADE_SECONDS: f64 = 0.25;

impl Fade {
    /// Records that the text is now `len` bytes long.
    pub fn observe(&mut self, len: usize, now: f64) {
        if len > self.seen || self.marks.is_empty() {
            self.marks.push((self.seen.min(len), now));
            self.seen = len;
        }
    }

    /// The opacity of text starting at `src`.
    pub fn opacity(&self, src: usize, now: f64) -> f32 {
        let appeared = self
            .marks
            .iter()
            .rev()
            .find(|(start, _)| *start <= src)
            .map_or(0.0, |(_, at)| *at);
        ((now - appeared) / FADE_SECONDS).clamp(0.0, 1.0) as f32
    }

    pub fn active(&self, now: f64) -> bool {
        self.marks
            .last()
            .is_some_and(|(_, at)| now - at < FADE_SECONDS)
    }
}

static PREFERRED_WRAP: AtomicBool = AtomicBool::new(false);

/// Renders a parsed reply. `id` must be unique per reply.
pub fn show(ui: &mut Ui, doc: &Doc, id: Id, fade: Option<&Fade>) {
    let now = ui.input(|i| i.time);
    let cx = Cx { id, fade, now };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        blocks(ui, &doc.blocks, &cx, 0);
    });
    if fade.is_some_and(|f| f.active(now)) {
        ui.ctx().request_repaint();
    }
}

struct Cx<'a> {
    id: Id,
    fade: Option<&'a Fade>,
    now: f64,
}

fn blocks(ui: &mut Ui, list: &[Block], cx: &Cx<'_>, depth: usize) {
    let p = palette();
    for (i, block) in list.iter().enumerate() {
        if i > 0 {
            ui.add_space(if matches!(block, Block::Heading(_)) {
                16.0
            } else {
                12.0
            });
        }
        let id = cx.id.with((depth, i));
        match block {
            Block::Para(inline) => {
                rich(ui, inline, theme::sans(size::BODY), p.foreground, cx);
            }
            Block::Heading(inline) => {
                rich(
                    ui,
                    inline,
                    theme::semibold(size::SUBTITLE),
                    p.foreground,
                    cx,
                );
                ui.add_space(-4.0);
            }
            Block::List { start, items } => {
                for (n, item) in items.iter().enumerate() {
                    if n > 0 {
                        ui.add_space(4.0);
                    }
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let marker = match start {
                            Some(first) => format!("{}.", first + n as u64),
                            None => "•".to_owned(),
                        };
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(20.0, 22.0), Sense::hover());
                        ui.painter().text(
                            egui::pos2(rect.right() - 6.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            marker,
                            theme::sans(size::BODY),
                            p.foreground,
                        );
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            blocks(
                                ui,
                                item,
                                &Cx {
                                    id: id.with(n),
                                    ..*cx
                                },
                                depth + 1,
                            );
                        });
                    });
                }
            }
            Block::Code { lang, code, spans } => {
                code_block(ui, lang.as_deref(), code, spans.as_deref(), id)
            }
            Block::Quote(inner) => {
                let start = ui.cursor().top();
                let response = ui
                    .horizontal_top(|ui| {
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.style_mut().visuals.override_text_color = Some(p.muted_foreground);
                            blocks(ui, inner, &Cx { id, ..*cx }, depth + 1);
                        });
                    })
                    .response;
                let x = response.rect.left() + 1.0;
                ui.painter().vline(
                    x,
                    start..=response.rect.bottom(),
                    Stroke::new(2.0_f32, p.border_strong),
                );
            }
            Block::Table { head, rows } => {
                Frame::new()
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(radius::SM))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        egui::Grid::new(id)
                            .spacing(Vec2::new(20.0, 8.0))
                            .show(ui, |ui| {
                                for cell in head {
                                    rich(ui, cell, theme::semibold(size::BODY), p.foreground, cx);
                                }
                                ui.end_row();
                                for row in rows {
                                    for cell in row {
                                        rich(ui, cell, theme::sans(size::BODY), p.foreground, cx);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
            Block::Rule => {
                ui.add_space(4.0);
                let rect = ui.available_rect_before_wrap();
                ui.painter().hline(
                    rect.x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, p.border),
                );
                ui.add_space(4.0);
            }
        }
    }
}

/// Lays out one paragraph (or heading, or cell) and makes its links clickable.
fn rich(ui: &mut Ui, inline: &Inline, font: egui::FontId, color: Color32, cx: &Cx<'_>) {
    let p = palette();
    let quote_color = ui.style().visuals.override_text_color;
    let base_color = quote_color.unwrap_or(color);
    let mut job = LayoutJob {
        wrap: TextWrapping::wrap_at_width(ui.available_width().max(40.0)),
        ..Default::default()
    };
    let line_height = Some((font.size * 1.6).round());
    // (char range, url)
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut chars = 0usize;
    let mut fading = false;

    let mut append = |job: &mut LayoutJob, text: &str, span: &Span, src: usize| {
        let mut format = TextFormat {
            font_id: if span.code {
                theme::mono((font.size * 0.9).round())
            } else if span.bold {
                theme::semibold(font.size)
            } else if span.italic {
                theme::italic(font.size)
            } else {
                font.clone()
            },
            color: base_color,
            line_height,
            valign: egui::Align::Center,
            ..Default::default()
        };
        if span.code {
            format.color = p.inline_code;
            format.background = p.secondary;
        }
        if span.link.is_some() {
            format.color = p.link;
            format.underline = Stroke::new(1.0_f32, p.link);
        }
        if span.strike {
            format.strikethrough = Stroke::new(1.0_f32, format.color);
        }
        if let Some(fade) = cx.fade {
            let opacity = fade.opacity(src, cx.now);
            if opacity < 1.0 {
                fading = true;
                format.color = format.color.gamma_multiply(opacity);
                format.background = format.background.gamma_multiply(opacity);
            }
        }
        let count = text.chars().count();
        if let Some(url) = &span.link {
            links.push((chars..chars + count, url.clone()));
        }
        chars += count;
        job.append(text, 0.0, format);
    };

    for span in &inline.spans {
        if cx.fade.is_some() && !span.code {
            // Word by word, so each new word fades on its own.
            let mut last = 0;
            for (start, _) in span.text.match_indices(char::is_whitespace) {
                let end = start + span.text[start..].chars().next().map_or(1, char::len_utf8);
                append(&mut job, &span.text[last..end], span, span.src + last);
                last = end;
            }
            if last < span.text.len() {
                append(&mut job, &span.text[last..], span, span.src + last);
            }
        } else {
            append(&mut job, &span.text, span, span.src);
        }
    }
    if job.text.is_empty() {
        return;
    }
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let response = ui.add(egui::Label::new(galley.clone()).sense(Sense::click()));
    if !links.is_empty()
        && let Some(pos) = response.hover_pos()
    {
        let index = galley.cursor_from_pos(pos - response.rect.min).index;
        if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&index)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let url = url.clone();
            let response = response.on_hover_text(url.clone());
            if response.clicked() && url.starts_with("https://") {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
    if fading {
        ui.ctx().request_repaint();
    }
}

/// Lays out code in the mono face, coloured where highlighted.
pub fn code_job(
    code: &str,
    spans: Option<&[(Range<usize>, Style)]>,
    font_size: f32,
    wrap_width: Option<f32>,
) -> LayoutJob {
    let p = palette();
    let mut job = LayoutJob {
        wrap: match wrap_width {
            Some(width) => TextWrapping::wrap_at_width(width),
            None => TextWrapping::no_max_width(),
        },
        ..Default::default()
    };
    let format = |color: Color32, italic: bool| TextFormat {
        font_id: theme::mono(font_size),
        color,
        italics: italic,
        line_height: Some((font_size * 1.6).round()),
        ..Default::default()
    };
    // Go and Makefiles arrive tab-indented; 8 columns waste half the panel.
    let widen = |s: &str| s.replace('\t', "    ");
    match spans {
        Some(spans) if spans.last().is_some_and(|(r, _)| r.end == code.len()) => {
            for (range, style) in spans {
                job.append(
                    &widen(&code[range.clone()]),
                    0.0,
                    format(style.color, style.italic),
                );
            }
        }
        _ => job.append(&widen(code), 0.0, format(p.foreground, false)),
    }
    job
}

fn code_block(
    ui: &mut Ui,
    lang: Option<&str>,
    code: &str,
    spans: Option<&[(Range<usize>, Style)]>,
    id: Id,
) {
    let p = palette();
    let wrap_id = id.with("wrap");
    let mut wrap = ui
        .data(|d| d.get_temp::<bool>(wrap_id))
        .unwrap_or_else(|| PREFERRED_WRAP.load(Ordering::Relaxed));
    let width = ui.available_width();
    Frame::new()
        .fill(p.background)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(radius::PANEL))
        .show(ui, |ui| {
            ui.set_width(width - 2.0);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // Header: the fence's language, then wrap and copy (always shown).
            Frame::new()
                .inner_margin(Margin {
                    left: 12,
                    right: 8,
                    top: 4,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_min_height(36.0);
                    ui.horizontal_centered(|ui| {
                        crate::widgets::truncated(
                            ui,
                            lang.unwrap_or("text"),
                            theme::sans(size::CONTROL),
                            p.muted_foreground,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            copy_button(ui, id.with("copy"), code, "Copy code");
                            let toggle = ui.add(
                                Button::icon(Variant::Quiet, Size::IconXs, Icon::WrapText)
                                    .icon_size(14.0)
                                    .pressed(wrap)
                                    .tooltip("Wrap long lines"),
                            );
                            if toggle.clicked() {
                                wrap = !wrap;
                                PREFERRED_WRAP.store(wrap, Ordering::Relaxed);
                                ui.data_mut(|d| d.insert_temp(wrap_id, wrap));
                            }
                        });
                    });
                });
            Frame::new()
                .inner_margin(Margin {
                    left: 12,
                    right: 12,
                    top: 4,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    let inner = ui.available_width();
                    if wrap {
                        let job = code_job(code, spans, size::LABEL, Some(inner));
                        ui.add(egui::Label::new(job).selectable(true));
                    } else {
                        egui::ScrollArea::horizontal()
                            .id_salt(id.with("scroll"))
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                let job = code_job(code, spans, size::LABEL, None);
                                ui.add(egui::Label::new(job).selectable(true).extend());
                            });
                    }
                });
        });
}

/// Long enough to be noticed, short enough that a second copy reads as a second copy.
const COPIED_SECONDS: f64 = 1.4;

/// Icon-only copy that confirms with a check once the text is on the clipboard.
pub fn copy_button(ui: &mut Ui, id: Id, text: &str, label: &str) {
    let now = ui.input(|i| i.time);
    let copied_at = ui.data(|d| d.get_temp::<f64>(id));
    let copied = copied_at.is_some_and(|at| now - at < COPIED_SECONDS);
    let p = palette();
    let mut button = Button::icon(
        Variant::Quiet,
        Size::IconXs,
        if copied { Icon::Check } else { Icon::Copy },
    )
    .icon_size(14.0)
    .tooltip(if copied { "Copied" } else { label });
    if copied {
        button = button.icon_color(p.success);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(COPIED_SECONDS));
    }
    if ui.add(button).clicked() {
        ui.ctx().copy_text(text.to_owned());
        ui.data_mut(|d| d.insert_temp(id, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(block: &Block) -> String {
        match block {
            Block::Para(i) | Block::Heading(i) => i.plain_text(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn parses_paragraphs_headings_and_inline_styles() {
        let doc = Doc::parse("# Title\n\nSome **bold** and `code` with [a link](https://x.dev).");
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(doc.blocks[0], Block::Heading(_)));
        let Block::Para(p) = &doc.blocks[1] else {
            panic!()
        };
        assert!(p.spans.iter().any(|s| s.bold && s.text == "bold"));
        assert!(p.spans.iter().any(|s| s.code && s.text == "code"));
        assert!(
            p.spans
                .iter()
                .any(|s| s.link.as_deref() == Some("https://x.dev") && s.text == "a link")
        );
    }

    #[test]
    fn parses_tight_and_loose_lists() {
        let doc = Doc::parse("- one\n- two\n\n1. a\n\n2. b\n");
        let Block::List { start: None, items } = &doc.blocks[0] else {
            panic!("{doc:?}")
        };
        assert_eq!(items.len(), 2);
        assert_eq!(text_of(&items[1][0]), "two");
        let Block::List {
            start: Some(1),
            items,
        } = &doc.blocks[1]
        else {
            panic!("{doc:?}")
        };
        assert_eq!(text_of(&items[1][0]), "b");
    }

    #[test]
    fn parses_code_blocks_tables_and_quotes() {
        let doc =
            Doc::parse("```rust\nfn x() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> quoted\n");
        let Block::Code { lang, code, spans } = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(lang.as_deref(), Some("rust"));
        assert_eq!(code, "fn x() {}");
        assert!(spans.is_some());
        let Block::Table { head, rows } = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(head.len(), 2);
        assert_eq!(rows[0][1].plain_text(), "2");
        assert!(matches!(&doc.blocks[2], Block::Quote(inner) if text_of(&inner[0]) == "quoted"));
    }

    #[test]
    fn keeps_an_unfinished_stream_readable() {
        let doc = Doc::parse("- item\n- ```py\nprint(1)");
        assert!(!doc.blocks.is_empty());
        let doc = Doc::parse("text <b>raw</b> more");
        assert_eq!(text_of(&doc.blocks[0]), "text raw more");
    }

    #[test]
    fn fades_only_new_text() {
        let mut fade = Fade::default();
        fade.observe(10, 0.0);
        fade.observe(20, 1.0);
        assert_eq!(fade.opacity(5, 1.0), 1.0);
        assert_eq!(fade.opacity(15, 1.0), 0.0);
        assert!((fade.opacity(15, 1.125) - 0.5).abs() < 1e-6);
        assert!(fade.active(1.1));
        assert!(!fade.active(2.0));
    }
}
