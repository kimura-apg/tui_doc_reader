use crate::doc::{Kind, dim, Block, Seg};
use crate::mermaid;
use ratatui::style::{Color, Modifier, Style};
use std::sync::LazyLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

const BG: Color = Color::Rgb(30, 32, 40);

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

pub fn code_blocks(lang: &str, code: &str, indent: &str) -> Vec<Block> {
    let lang = lang.trim();
    if lang.eq_ignore_ascii_case("mermaid") {
        if let Some(lines) = mermaid::render(code) {
            let style = Style::default().fg(Color::Rgb(140, 220, 200));
            return lines
                .into_iter()
                .map(|l| Block { kind: Kind::Fixed, ..Block::nowrap(indent, vec![Seg::new(l, style)], None) })
                .collect();
        }
    }
    let ss = &*SYNTAXES;
    let syn = ss.find_syntax_by_token(lang).unwrap_or_else(|| ss.find_syntax_plain_text());
    let mut h = HighlightLines::new(syn, &THEMES.themes["base16-ocean.dark"]);
    let pad = format!("{indent} ");
    let mut out = vec![Block::nowrap(
        &pad,
        vec![Seg::new(lang.to_string(), dim().add_modifier(Modifier::ITALIC))],
        Some(BG),
    )];
    for line in LinesWithEndings::from(code) {
        let segs = match h.highlight_line(line, ss) {
            Ok(r) => r
                .into_iter()
                .map(|(st, t)| {
                    let c = st.foreground;
                    Seg::new(t.trim_end_matches('\n').replace('\t', "    "), Style::default().fg(Color::Rgb(c.r, c.g, c.b)))
                })
                .collect(),
            Err(_) => vec![Seg::new(line.trim_end_matches('\n').to_string(), Style::default())],
        };
        out.push(Block::nowrap(&pad, segs, Some(BG)));
    }
    out.push(Block::nowrap(&pad, vec![], Some(BG)));
    out
}
