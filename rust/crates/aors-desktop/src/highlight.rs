//! Syntax highlighting for fenced code in assistant replies. The colours
//! follow the main app's chat/code-theme.css (highlight.js classes on the
//! shared terminal palette), mapped onto TextMate scopes: keywords magenta,
//! strings green, numbers yellow, functions blue, types cyan, properties and
//! variables red, comments, punctuation and operators muted.
//!
//! Only labelled fences are highlighted: guessing a language is slow and
//! often wrong, and the main app renders unlabelled fences plain too.

use std::ops::Range;
use std::sync::OnceLock;

use eframe::egui::Color32;
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

use crate::theme::palette;

/// Above this size a block renders plain, so a huge paste can't stall a reply.
pub const MAX_HIGHLIGHT_CHARS: usize = 100_000;

const PLAIN: [&str; 7] = ["text", "txt", "plain", "plaintext", "log", "ansi", "output"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub color: Color32,
    pub italic: bool,
}

struct Highlighter {
    syntaxes: SyntaxSet,
    theme: Theme,
}

fn highlighter() -> &'static Highlighter {
    static HIGHLIGHTER: OnceLock<Highlighter> = OnceLock::new();
    HIGHLIGHTER.get_or_init(|| Highlighter {
        syntaxes: two_face::syntax::extra_newlines(),
        theme: theme(),
    })
}

/// Loads the grammars in the background, so the first code block does not wait.
pub fn warm_up() {
    std::thread::spawn(|| {
        highlighter();
    });
}

fn color(c: Color32) -> Color {
    Color {
        r: c.r(),
        g: c.g(),
        b: c.b(),
        a: 255,
    }
}

fn theme() -> Theme {
    let p = palette();
    let item = |scopes: &str, c: Color32, italic: bool| ThemeItem {
        scope: scopes.parse::<ScopeSelectors>().expect("scope selectors"),
        style: StyleModifier {
            foreground: Some(color(c)),
            background: None,
            font_style: Some(if italic {
                FontStyle::ITALIC
            } else {
                FontStyle::empty()
            }),
        },
    };
    Theme {
        name: Some("aors".into()),
        author: None,
        settings: ThemeSettings {
            foreground: Some(color(p.foreground)),
            ..Default::default()
        },
        scopes: vec![
            item(
                "comment, punctuation.definition.comment",
                p.muted_foreground,
                true,
            ),
            item(
                "keyword, storage, constant.language, entity.name.tag, markup.heading, entity.name.section",
                p.term_magenta,
                false,
            ),
            item(
                "string, string.regexp, constant.character.escape, markup.inserted",
                p.term_green,
                false,
            ),
            item(
                "constant.numeric, constant.other.symbol, markup.underline.link, markup.list",
                p.term_yellow,
                false,
            ),
            item(
                "entity.name.function, meta.function-call.generic, variable.function",
                p.term_blue,
                false,
            ),
            item(
                "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.other.inherited-class, support.type, support.class, support.function, storage.type.numeric, storage.type.primitive",
                p.term_cyan,
                false,
            ),
            item(
                "variable.other.member, variable.other.property, entity.other.attribute-name, support.type.property-name, meta.object-literal.key, variable.other.readwrite.instance, markup.deleted",
                p.term_red,
                false,
            ),
            item(
                "punctuation, keyword.operator, meta.preprocessor, variable.parameter, meta.attribute, comment.line.shebang",
                p.muted_foreground,
                false,
            ),
        ],
    }
}

/// The grammar for a fence label, if it names one. Agents mean a script by
/// `shell`, so those labels use bash.
fn resolve(label: &str) -> Option<&'static syntect::parsing::SyntaxReference> {
    let label = label.trim().to_lowercase();
    if label.is_empty() || PLAIN.contains(&label.as_str()) {
        return None;
    }
    let token = match label.as_str() {
        "shell" | "console" | "terminal" | "shellscript" | "sh" | "zsh" => "bash",
        "ts" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "rs" => "rust",
        "py" => "python",
        "yml" => "yaml",
        "md" => "markdown",
        other => other,
    };
    let h = highlighter();
    h.syntaxes
        .find_syntax_by_token(token)
        .or_else(|| h.syntaxes.find_syntax_by_name(&label))
}

/// Coloured byte ranges of `code`, or none to render it plain.
pub fn highlight(label: Option<&str>, code: &str) -> Option<Vec<(Range<usize>, Style)>> {
    if code.len() > MAX_HIGHLIGHT_CHARS {
        return None;
    }
    let syntax = resolve(label?)?;
    let h = highlighter();
    let mut lines = HighlightLines::new(syntax, &h.theme);
    let mut out: Vec<(Range<usize>, Style)> = Vec::new();
    let mut offset = 0;
    for line in LinesWithEndings::from(code) {
        let regions = lines.highlight_line(line, &h.syntaxes).ok()?;
        for (style, piece) in regions {
            let range = offset..offset + piece.len();
            offset += piece.len();
            let style = Style {
                color: Color32::from_rgb(
                    style.foreground.r,
                    style.foreground.g,
                    style.foreground.b,
                ),
                italic: style.font_style.contains(FontStyle::ITALIC),
            };
            match out.last_mut() {
                Some((last, last_style)) if *last_style == style && last.end == range.start => {
                    last.end = range.end
                }
                _ => out.push((range, style)),
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_labelled_fences_only() {
        assert!(highlight(None, "fn main() {}").is_none());
        assert!(highlight(Some("text"), "fn main() {}").is_none());
        let spans = highlight(Some("rust"), "fn main() { let x = 1; }\n").unwrap();
        let p = palette();
        assert!(
            spans.iter().any(|(_, s)| s.color == p.term_magenta),
            "keywords"
        );
        assert!(
            spans.iter().any(|(_, s)| s.color == p.term_yellow),
            "numbers"
        );
        assert_eq!(
            spans.last().unwrap().0.end,
            "fn main() { let x = 1; }\n".len()
        );
    }

    #[test]
    fn knows_the_languages_agents_write() {
        for label in [
            "ts",
            "tsx",
            "typescript",
            "toml",
            "dockerfile",
            "shell",
            "json",
            "go",
            "python",
            "yaml",
        ] {
            assert!(resolve(label).is_some(), "{label}");
        }
    }

    #[test]
    fn skips_huge_blocks() {
        let big = "x".repeat(MAX_HIGHLIGHT_CHARS + 1);
        assert!(highlight(Some("rust"), &big).is_none());
    }
}
