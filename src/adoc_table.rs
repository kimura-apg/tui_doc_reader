use ratatui::style::{Color, Modifier, Style};

use crate::adoc::{Attrs, Parser, inline, join_lines};
use crate::doc::*;
use crate::table::*;

// bounds repeat counts so a typo cannot exhaust memory
const MAX_REPEAT: usize = 1000;

#[derive(Clone, Copy, Default)]
struct Spec {
    repeat: usize,
    colspan: usize,
    rowspan: usize,
    halign: Option<HAlign>,
    valign: Option<VAlign>,
    style: Option<char>,
}

struct Raw {
    spec: Spec,
    text: String,
    line: usize,
}

#[derive(Clone, Copy, Default)]
struct Column {
    weight: Option<u32>,
    halign: HAlign,
    valign: VAlign,
    style: Option<char>,
}

fn number(s: &mut &str) -> Option<usize> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n = s[..end].parse().ok()?;
    *s = &s[end..];
    Some(n)
}

fn aligns(s: &mut &str) -> (Option<HAlign>, Option<VAlign>) {
    let pick = |c: char| match c {
        '<' => Some(0),
        '^' => Some(1),
        '>' => Some(2),
        _ => None,
    };
    let mut h = None;
    if let Some(k) = s.chars().next().and_then(pick) {
        h = Some([HAlign::Left, HAlign::Center, HAlign::Right][k]);
        *s = &s[1..];
    }
    let mut v = None;
    if let Some(k) = s.strip_prefix('.').and_then(|r| r.chars().next()).and_then(pick) {
        v = Some([VAlign::Top, VAlign::Middle, VAlign::Bottom][k]);
        *s = &s[2..];
    }
    (h, v)
}

fn parse_spec(token: &str) -> Option<Spec> {
    let mut s = token;
    let mut spec = Spec { repeat: 1, colspan: 1, rowspan: 1, ..Spec::default() };
    let span = s.find(['+', '*']);
    if let Some(at) = span {
        let (mut head, op) = (&s[..at], s.as_bytes()[at]);
        let a = number(&mut head);
        let b = head.strip_prefix('.').and_then(|r| {
            head = r;
            number(&mut head)
        });
        if !head.is_empty() || a.is_none() && b.is_none() {
            return None;
        }
        let clamp = |n: Option<usize>| n.unwrap_or(1).clamp(1, MAX_REPEAT);
        if op == b'*' {
            spec.repeat = clamp(a);
        } else {
            spec.colspan = clamp(a);
            spec.rowspan = clamp(b);
        }
        s = &s[at + 1..];
    }
    (spec.halign, spec.valign) = aligns(&mut s);
    if let Some(c) = s.chars().next().filter(|c| "adehlmsv".contains(*c)) {
        spec.style = Some(c);
        s = &s[1..];
    }
    (s.is_empty() && !token.is_empty()).then_some(spec)
}

fn parse_cols(value: &str) -> Vec<Column> {
    if let Ok(n) = value.trim().parse::<usize>() {
        return vec![Column::default(); n.min(MAX_REPEAT)];
    }
    let mut out = vec![];
    for entry in value.split([',', ';']) {
        let mut s = entry.trim();
        let mut repeat = 1;
        if let Some((n, rest)) = s.split_once('*') {
            repeat = n.parse().unwrap_or(1);
            s = rest;
        }
        let (h, v) = aligns(&mut s);
        let auto = s.strip_prefix('~');
        s = auto.unwrap_or(s);
        let weight = if auto.is_some() { Some(0) } else { number(&mut s).map(|n| n.min(10_000) as u32) };
        let style = s.trim_start_matches('%').chars().next().filter(|c| "adehlms".contains(*c));
        let column = Column { weight, halign: h.unwrap_or_default(), valign: v.unwrap_or_default(), style };
        out.extend(std::iter::repeat_n(column, repeat.min(MAX_REPEAT.saturating_sub(out.len()))));
    }
    out
}

fn psv(inner: &[&str], sep: char) -> Vec<Raw> {
    let src = inner.join("\n");
    let mut pieces = vec![String::new()];
    let mut lines = vec![0];
    let mut line = 0;
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        let piece = pieces.last_mut().unwrap();
        if c == '\\' && chars.peek() == Some(&sep) {
            piece.push(sep);
            chars.next();
        } else if c == sep {
            pieces.push(String::new());
            lines.push(line);
        } else {
            line += usize::from(c == '\n');
            piece.push(c);
        }
    }
    let count = pieces.len();
    let mut out: Vec<Raw> = vec![];
    let mut next = Spec { repeat: 1, colspan: 1, rowspan: 1, ..Spec::default() };
    for (i, (mut text, line)) in pieces.into_iter().zip(lines).enumerate() {
        let spec = next;
        next = Spec { repeat: 1, colspan: 1, rowspan: 1, ..Spec::default() };
        if i + 1 < count {
            let start = text.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(at, c)| at + c.len_utf8());
            if let Some(found) = parse_spec(&text[start..]) {
                next = found;
                text.truncate(start);
            }
        }
        if i > 0 {
            out.push(Raw { spec, text, line });
        }
    }
    out
}

fn delimited_records(inner: &[&str], sep: char, quoted: bool) -> Vec<Raw> {
    let src = inner.join("\n");
    let mut out: Vec<Raw> = vec![];
    let mut field = String::new();
    let (mut line, mut start, mut in_quotes, mut in_record) = (0, 0, false, false);
    let mut chars = src.chars().peekable();
    let spec = Spec { repeat: 1, colspan: 1, rowspan: 1, ..Spec::default() };
    loop {
        let c = chars.next();
        match c {
            Some('"') if quoted && in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            Some('"') if quoted && (in_quotes || field.trim().is_empty()) => {
                in_quotes = !in_quotes;
                in_record = true;
            }
            Some('\\') if !quoted && chars.peek() == Some(&sep) => {
                field.push(sep);
                chars.next();
                in_record = true;
            }
            Some(c) if c == sep && !in_quotes => {
                out.push(Raw { spec, text: std::mem::take(&mut field), line: start });
                in_record = true;
            }
            Some('\n') | None if !in_quotes || c.is_none() => {
                if in_record || !field.trim().is_empty() {
                    out.push(Raw { spec, text: std::mem::take(&mut field), line: start });
                }
                field.clear();
                in_record = false;
                if c.is_none() {
                    break;
                }
                line += 1;
                start = line;
            }
            Some(c) => {
                line += usize::from(c == '\n');
                field.push(c);
            }
            None => break,
        }
    }
    out
}

fn content(parser: &mut Parser, text: &str, style: Option<char>, footer: bool) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    match style {
        Some('a') => return parser.blocks(&lines),
        Some('l') => return text.trim_matches('\n').lines().map(|l| Block::nowrap("", vec![Seg::new(l.trim_end(), Style::default())], None)).collect(),
        _ => {}
    }
    let mut base = match style {
        Some('s') => Style::default().add_modifier(Modifier::BOLD),
        Some('e') => Style::default().add_modifier(Modifier::ITALIC),
        Some('m') => code_style(),
        Some('h') => Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        _ => Style::default(),
    };
    if footer {
        base = base.add_modifier(Modifier::BOLD);
    }
    let mut out = vec![];
    for paragraph in lines.split(|l| l.trim().is_empty()).filter(|p| !p.is_empty()) {
        if !out.is_empty() {
            out.push(Block::blank(""));
        }
        let segs = inline(&join_lines(paragraph), base);
        out.push(Block { kind: Kind::Wrap, ..Block::nowrap("", segs, None) });
    }
    out
}

pub fn parse_table(parser: &mut Parser, inner: &[&str], delim: &str, attrs: &Attrs) -> Vec<Block> {
    let format = attrs.named("format").unwrap_or(match delim.as_bytes()[0] {
        b',' => "csv",
        b':' => "dsv",
        _ => "psv",
    });
    let separator = attrs.named("separator").and_then(|s| s.chars().next());
    let raw = match format {
        "csv" => delimited_records(inner, separator.unwrap_or(','), true),
        "tsv" => delimited_records(inner, separator.unwrap_or('\t'), true),
        "dsv" => delimited_records(inner, separator.unwrap_or(':'), false),
        _ => psv(inner, separator.unwrap_or(if delim.starts_with('!') { '!' } else { '|' })),
    };
    let columns = attrs.named("cols").map(parse_cols).unwrap_or_default();
    let first_line = raw.first().map(|r| r.line);
    let n = if columns.is_empty() {
        raw.iter()
            .take_while(|r| Some(r.line) == first_line)
            .map(|r| r.spec.repeat * r.spec.colspan)
            .sum::<usize>()
            .min(MAX_REPEAT)
    } else {
        columns.len()
    };
    if n == 0 {
        return vec![];
    }
    let implicit = first_line == Some(0)
        && inner.get(1).is_some_and(|l| l.trim().is_empty())
        && !attrs.option("noheader");
    let header = attrs.option("header") || implicit;

    let mut occupied: Vec<bool> = vec![];
    let mut at = 0;
    let mut placed: Vec<(usize, usize, Spec, usize)> = vec![];
    for (i, r) in raw.iter().enumerate() {
        for _ in 0..r.spec.repeat {
            while occupied.get(at) == Some(&true) {
                at += 1;
            }
            let (row, col) = (at / n, at % n);
            let mut span = 1;
            while span < r.spec.colspan.min(n - col) && occupied.get(at + span) != Some(&true) {
                span += 1;
            }
            let end = (row + r.spec.rowspan - 1) * n + col + span;
            if occupied.len() < end {
                occupied.resize(end, false);
            }
            for k in 0..r.spec.rowspan {
                occupied[at + k * n..at + k * n + span].fill(true);
            }
            placed.push((row, col, Spec { colspan: span, ..r.spec }, i));
            at += span;
        }
    }
    let Some(rows) = placed.iter().map(|p| p.0 + 1).max() else { return vec![] };
    let footer = attrs.option("footer") && rows > 1;
    let cells = placed
        .into_iter()
        .map(|(row, col, spec, i)| {
            let column = columns.get(col).copied().unwrap_or_default();
            let style = if header && row == 0 { None } else { spec.style.or(column.style) };
            Cell {
                row,
                col,
                colspan: spec.colspan,
                rowspan: spec.rowspan.min(rows - row),
                halign: spec.halign.unwrap_or(column.halign),
                valign: spec.valign.unwrap_or(column.valign),
                blocks: content(parser, &raw[i].text, style, footer && row == rows - 1),
            }
        })
        .collect();
    let weights = if columns.iter().any(|c| c.weight.is_some()) && columns.iter().all(|c| c.weight != Some(0)) {
        columns.iter().map(|c| c.weight.unwrap_or(1)).collect()
    } else {
        vec![]
    };
    let table = Table { cols: n, rows, weights, header, footer, cells };
    vec![Block { kind: Kind::Table(table), ..Block::blank("") }]
}
