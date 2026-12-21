use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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

#[derive(Clone, Copy)]
pub enum Kind {
    Wrap,
    NoWrap,
    Rule(char),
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
        out.push(DLine { segs, bg: b.bg, block: bi });
    }
}

pub fn layout(doc: &Doc, width: usize) -> Vec<DLine> {
    let mut out = vec![];
    for (bi, b) in doc.blocks.iter().enumerate() {
        match b.kind {
            Kind::Rule(c) => out.push(DLine {
                segs: vec![Seg::new(c.to_string().repeat(width), dim())],
                bg: None,
                block: bi,
            }),
            Kind::NoWrap => {
                let mut segs = vec![Seg::new(b.prefix.clone(), dim())];
                segs.extend(b.segs.iter().cloned());
                out.push(DLine { segs, bg: b.bg, block: bi });
            }
            Kind::Wrap => wrap(b, width, bi, &mut out),
        }
    }
    out
}

pub fn render_table(rows: Vec<Vec<Vec<Seg>>>, header: bool, prefix: &str) -> Vec<Block> {
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return vec![];
    }
    let mut widths = vec![0usize; cols];
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(text_width(c));
        }
    }
    let line = |l: &str, m: &str, r: &str| {
        let body: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        Block::nowrap(prefix, vec![Seg::new(format!("{l}{}{r}", body.join(m)), dim())], None)
    };
    let mut out = vec![line("┌", "┬", "┐")];
    let n = rows.len();
    for (ri, r) in rows.into_iter().enumerate() {
        let mut segs = vec![Seg::new("│ ", dim())];
        for i in 0..cols {
            let mut cell = r.get(i).cloned().unwrap_or_default();
            if header && ri == 0 {
                for s in &mut cell {
                    s.style = s.style.add_modifier(Modifier::BOLD);
                }
            }
            let pad = widths[i] - text_width(&cell);
            segs.extend(cell);
            segs.push(Seg::new(format!("{} {}", spaces(pad), if i + 1 < cols { "│ " } else { "│" }), dim()));
        }
        out.push(Block::nowrap(prefix, segs, None));
        if header && ri == 0 && n > 1 {
            out.push(line("├", "┼", "┤"));
        }
    }
    out.push(line("└", "┴", "┘"));
    out
}
