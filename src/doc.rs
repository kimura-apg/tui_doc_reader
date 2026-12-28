use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Span,
    widgets::Clear,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::heading::{self, Image};
use crate::mermaid;
use crate::table::{Table, UNBOUNDED, table_lines};

#[derive(Clone)]
pub struct Seg {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
}

impl Seg {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Seg { text: text.into(), style, link: None }
    }
}

pub enum Kind {
    Wrap,
    NoWrap,
    Rule(char),
    Table(Table),
    /// wraps like `Wrap`, and may be drawn large
    Heading(u8),
    /// Mermaid source, drawn as a picture or as text art
    Diagram(String),
}

pub struct Block {
    pub prefix: String,
    pub cont: String,
    pub segs: Vec<Seg>,
    pub kind: Kind,
    pub bg: Option<Color>,
    pub anchor: Option<String>,
}

impl Block {
    pub fn blank(prefix: &str) -> Self {
        Block { prefix: prefix.into(), cont: prefix.into(), segs: vec![], kind: Kind::NoWrap, bg: None, anchor: None }
    }
    pub fn nowrap(prefix: &str, segs: Vec<Seg>, bg: Option<Color>) -> Self {
        Block { prefix: prefix.into(), cont: prefix.into(), segs, kind: Kind::NoWrap, bg, anchor: None }
    }
}

pub struct Doc {
    pub blocks: Vec<Block>,
}

pub struct DLine {
    /// image covering this row, and which of its rows
    pub big: Option<(Image, u8)>,
    pub segs: Vec<Seg>,
    pub bg: Option<Color>,
    pub block: usize,
}

impl DLine {
    pub fn text(&self) -> String {
        self.segs.iter().map(|s| s.text.as_str()).collect::<String>().trim().to_string()
    }
    pub fn links(&self) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for s in &self.segs {
            if let Some(l) = &s.link {
                if !v.contains(l) {
                    v.push(l.clone());
                }
            }
        }
        v
    }
}

pub fn code_style() -> Style {
    Style::default().fg(Color::Rgb(230, 180, 100)).bg(Color::Rgb(50, 50, 60))
}

pub fn link_style() -> Style {
    Style::default().fg(Color::Rgb(100, 160, 255)).add_modifier(Modifier::UNDERLINED)
}

pub fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

pub fn normalize_anchor(s: &str) -> String {
    let mapped: String =
        s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    mapped.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

/// Clears a popup plus one column each side, so a wide char underneath cannot overlap its border.
pub fn clear_popup(f: &mut Frame, popup: Rect) {
    let around = Rect::new(popup.x.saturating_sub(1), popup.y, popup.width + 2, popup.height);
    f.render_widget(Clear, around.intersection(f.area()));
}

pub fn spaces(n: usize) -> String {
    " ".repeat(n)
}

pub fn text_width(segs: &[Seg]) -> usize {
    segs.iter().map(|s| s.text.width()).sum()
}

enum Tok<'a> {
    Space,
    Newline,
    Word(&'a str),
}

fn tokenize(s: &str) -> Vec<Tok<'_>> {
    let mut out = vec![];
    let mut start: Option<usize> = None;
    for (i, c) in s.char_indices() {
        let wide = c.width().unwrap_or(0) >= 2;
        if c == '\n' || c.is_whitespace() || wide {
            if let Some(st) = start.take() {
                out.push(Tok::Word(&s[st..i]));
            }
            if c == '\n' {
                out.push(Tok::Newline);
            } else if c.is_whitespace() {
                out.push(Tok::Space);
            } else {
                out.push(Tok::Word(&s[i..i + c.len_utf8()]));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(Tok::Word(&s[st..]));
    }
    out
}

fn wrap(b: &Block, width: usize, bi: usize, out: &mut Vec<DLine>) {
    let pw = b.prefix.width();
    let cw = b.cont.width();
    let mut lines: Vec<Vec<Seg>> = vec![vec![]];
    let mut cur_w = 0usize;
    let mut pending: Option<Seg> = None;
    let avail = |n: usize| width.saturating_sub(if n == 0 { pw } else { cw }).max(1);

    for seg in &b.segs {
        for tok in tokenize(&seg.text) {
            let n = lines.len() - 1;
            match tok {
                Tok::Newline => {
                    lines.push(vec![]);
                    cur_w = 0;
                    pending = None;
                }
                Tok::Space => {
                    if cur_w > 0 {
                        pending = Some(Seg { text: " ".into(), ..seg.clone() });
                    }
                }
                Tok::Word(w) => {
                    let ww = w.width();
                    let sp = pending.as_ref().map_or(0, |_| 1);
                    if cur_w > 0 && cur_w + sp + ww > avail(n) {
                        lines.push(vec![]);
                        cur_w = 0;
                        pending = None;
                    }
                    let n = lines.len() - 1;
                    if let Some(p) = pending.take() {
                        lines[n].push(p);
                        cur_w += 1;
                    }
                    if cur_w + ww <= avail(n) {
                        lines[n].push(Seg { text: w.into(), ..seg.clone() });
                        cur_w += ww;
                    } else {
                        for c in w.chars() {
                            let cwid = c.width().unwrap_or(0);
                            let mut n = lines.len() - 1;
                            if cur_w + cwid > avail(n) {
                                lines.push(vec![]);
                                cur_w = 0;
                                n += 1;
                            }
                            lines[n].push(Seg { text: c.to_string(), ..seg.clone() });
                            cur_w += cwid;
                        }
                    }
                }
            }
        }
    }
    for (i, l) in lines.into_iter().enumerate() {
        let p = if i == 0 { &b.prefix } else { &b.cont };
        let mut segs = vec![Seg::new(p.clone(), dim())];
        segs.extend(l);
        out.push(DLine { big: None, segs, bg: b.bg, block: bi });
    }
}

/// `wrap` false keeps every line at its natural width for horizontal scrolling.
pub fn layout(doc: &Doc, width: usize, wrap: bool) -> Vec<DLine> {
    if wrap { layout_blocks(&doc.blocks, width) } else { layout_with(&doc.blocks, width, UNBOUNDED, false) }
}

pub fn layout_blocks(blocks: &[Block], width: usize) -> Vec<DLine> {
    layout_with(blocks, width, width, true)
}

fn hard_wrap(b: &Block, width: usize, bi: usize, out: &mut Vec<DLine>) {
    let room = width.saturating_sub(b.prefix.width()).max(2);
    let mut segs = vec![Seg::new(b.prefix.clone(), dim())];
    let mut used = 0;
    for seg in &b.segs {
        let mut start = 0;
        for (i, c) in seg.text.char_indices() {
            let w = c.width().unwrap_or(0);
            if used + w > room {
                segs.push(Seg { text: seg.text[start..i].into(), ..seg.clone() });
                out.push(DLine { big: None, segs: std::mem::replace(&mut segs, vec![Seg::new(b.cont.clone(), dim())]), bg: b.bg, block: bi });
                start = i;
                used = 0;
            }
            used += w;
        }
        segs.push(Seg { text: seg.text[start..].into(), ..seg.clone() });
    }
    out.push(DLine { big: None, segs, bg: b.bg, block: bi });
}

fn diagram_lines(src: &str, b: &Block, width: usize, bi: usize, out: &mut Vec<DLine>) {
    let prefix = Seg::new(b.prefix.clone(), dim());
    let image = heading::diagram(src, width.saturating_sub(b.prefix.width()), bi);
    if image.is_none()
        && let Some(problem) = heading::diagram_problem()
    {
        let note = Seg::new(format!("※ 画像にできません: {problem}"), Style::default().fg(Color::Yellow));
        out.push(DLine { big: None, segs: vec![prefix.clone(), note], bg: None, block: bi });
    }
    if let Some(image) = image {
        for row in 0..image.rows {
            out.push(DLine { big: Some((image, row)), segs: vec![], bg: None, block: bi });
        }
        return;
    }
    let Some(art) = mermaid::ascii(src) else {
        let code = crate::code::source_blocks("mermaid", src, &b.prefix);
        out.extend(layout_blocks(&code, width).into_iter().map(|l| DLine { block: bi, ..l }));
        return;
    };
    let style = Style::default().fg(Color::Rgb(140, 220, 200));
    for line in art {
        out.push(DLine { big: None, segs: vec![prefix.clone(), Seg::new(line, style)], bg: None, block: bi });
    }
}

fn heading_image(b: &Block, level: u8, width: usize) -> Option<Image> {
    if b.segs.iter().any(|s| s.link.is_some()) {
        return None;
    }
    let text: String = b.segs.iter().map(|s| s.text.as_str()).collect();
    heading::image(&text, level, width.saturating_sub(b.prefix.width()))
}

pub fn image_span(image: Image, row: u8) -> Span<'static> {
    if !heading::ready(image.id) {
        return Span::raw(spaces(usize::from(image.cols)));
    }
    let [_, r, g, b] = image.id.to_be_bytes();
    Span::styled(heading::placeholder(row, image.cols), Style::default().fg(Color::Rgb(r, g, b)))
}

fn layout_with(blocks: &[Block], width: usize, text_width: usize, wrap_code: bool) -> Vec<DLine> {
    let mut out = vec![];
    for (bi, b) in blocks.iter().enumerate() {
        match &b.kind {
            Kind::Rule(c) => out.push(DLine {
                big: None,
                segs: vec![Seg::new(c.to_string().repeat(width), dim())],
                bg: None,
                block: bi,
            }),
            Kind::NoWrap if wrap_code => hard_wrap(b, width, bi, &mut out),
            Kind::NoWrap => {
                let mut segs = vec![Seg::new(b.prefix.clone(), dim())];
                segs.extend(b.segs.iter().cloned());
                out.push(DLine { big: None, segs, bg: b.bg, block: bi });
            }
            Kind::Wrap => wrap(b, text_width, bi, &mut out),
            Kind::Table(t) => table_lines(t, &b.prefix, text_width, bi, &mut out),
            Kind::Diagram(src) => diagram_lines(src, b, width, bi, &mut out),
            Kind::Heading(level) => match heading_image(b, *level, width) {
                Some(image) => {
                    for row in 0..image.rows {
                        let segs = if row == 0 { b.segs.clone() } else { vec![] };
                        out.push(DLine { big: Some((image, row)), segs, bg: None, block: bi });
                    }
                }
                None => wrap(b, text_width, bi, &mut out),
            },
        }
    }
    out
}
