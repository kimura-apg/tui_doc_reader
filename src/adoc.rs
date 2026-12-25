use std::path::Path;

use crate::adoc_pre::Preprocessor;
use crate::adoc_table::parse_table;
use crate::code::code_blocks;
use crate::doc::*;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

const ADMONITIONS: [(&str, Color); 5] = [
    ("NOTE", Color::Blue),
    ("TIP", Color::Green),
    ("IMPORTANT", Color::Magenta),
    ("WARNING", Color::Yellow),
    ("CAUTION", Color::Red),
];

/// Block attribute lines (`[source,rust]`, `[cols="1,2",%header]`) preceding a block.
#[derive(Default)]
pub struct Attrs {
    positional: Vec<String>,
    named: Vec<(String, String)>,
    options: Vec<String>,
    id: Option<String>,
}

impl Attrs {
    fn add(&mut self, inner: &str) {
        let mut parts = vec![String::new()];
        let mut quote = None;
        for c in inner.chars() {
            match c {
                '"' | '\'' if quote.is_none() => quote = Some(c),
                c if Some(c) == quote => quote = None,
                ',' if quote.is_none() => parts.push(String::new()),
                c => parts.last_mut().unwrap().push(c),
            }
        }
        for (i, part) in parts.iter().map(|p| p.trim()).enumerate() {
            if let Some((k, v)) = part.split_once('=') {
                if k == "options" || k == "opts" {
                    self.options.extend(v.split(',').map(|o| o.trim().to_string()));
                } else {
                    self.named.push((k.to_string(), v.to_string()));
                }
                continue;
            }
            let cut = part.find(['%', '#', '.']).filter(|_| i == 0).unwrap_or(part.len());
            let (head, mut shorthand) = part.split_at(cut);
            while let Some(kind) = shorthand.chars().next() {
                let end = shorthand[1..].find(['%', '#', '.']).map_or(shorthand.len(), |e| e + 1);
                match kind {
                    '%' => self.options.push(shorthand[1..end].to_string()),
                    '#' => self.id = Some(shorthand[1..end].to_string()),
                    _ => {}
                }
                shorthand = &shorthand[end..];
            }
            if self.positional.len() <= i {
                self.positional.resize(i + 1, String::new());
            }
            self.positional[i] = head.to_string();
        }
    }

    fn pos(&self, i: usize) -> &str {
        self.positional.get(i).map_or("", String::as_str)
    }

    pub fn named(&self, key: &str) -> Option<&str> {
        self.named.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn option(&self, name: &str) -> bool {
        self.options.iter().any(|o| o == name)
    }

    fn code_lang(&self) -> Option<&str> {
        match self.pos(0) {
            "source" => Some(self.pos(1)),
            "mermaid" => Some("mermaid"),
            "" if !self.pos(1).is_empty() => Some(self.pos(1)),
            _ => None,
        }
    }
}

struct Heading {
    level: usize,
    anchor: String,
    title: String,
}

#[derive(Default)]
pub struct Parser {
    sectnums: bool,
    counters: [usize; 6],
    headings: Vec<Heading>,
}

pub fn parse(src: &str, base: &Path) -> Doc {
    let mut pre = Preprocessor::default();
    pre.run(src, base, 0, 0);
    let mut parser = Parser { sectnums: pre.attrs.contains_key("sectnums") || pre.attrs.contains_key("numbered"), ..Parser::default() };
    let lines: Vec<&str> = pre.out.iter().map(String::as_str).collect();
    let mut blocks = parser.blocks(&lines);

    if let Some(placement) = pre.attrs.get("toc") {
        let depth = pre.attrs.get("toclevels").and_then(|v| v.parse::<usize>().ok()).unwrap_or(2);
        let title = pre.attrs.get("toc-title").map_or("Table of Contents", String::as_str);
        let toc = parser.toc(title, depth);
        let after_title = blocks.len() > 2 && matches!(blocks[1].kind, Kind::Rule('═'));
        let at = if after_title && placement != "macro" { 3 } else { 0 };
        blocks.splice(at..at, toc);
    }
    if !pre.footnotes.is_empty() {
        blocks.push(Block { kind: Kind::Rule('─'), ..Block::blank("") });
        for (i, note) in pre.footnotes.iter().enumerate() {
            let marker = format!("[{}] ", i + 1);
            blocks.push(plain_block(&marker, &spaces(marker.len()), inline(note, Style::default())));
        }
    }
    Doc { blocks }
}

fn heading_style(level: usize) -> Style {
    let c = match level {
        1 => Color::Magenta,
        2 => Color::Cyan,
        3 => Color::Green,
        4 => Color::Yellow,
        _ => Color::Blue,
    };
    Style::default().fg(c).add_modifier(Modifier::BOLD)
}

fn is_table_delim(t: &str) -> bool {
    matches!(t, "|===" | "!===" | ",===" | ":===")
}

fn is_delim(t: &str) -> bool {
    let b = t.as_bytes();
    t.len() >= 4 && b.iter().all(|c| *c == b[0]) && matches!(b[0], b'-' | b'.' | b'=' | b'_' | b'*' | b'+' | b'/')
        || t == "--"
        || is_table_delim(t)
}

fn list_marker(t: &str) -> Option<(char, usize, &str)> {
    let s = t.trim_start();
    let c = s.chars().next()?;
    if c == '<' {
        let (n, rest) = s[1..].split_once("> ")?;
        return (n == "." || !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(('<', 1, rest));
    }
    if !matches!(c, '*' | '-' | '.') {
        return None;
    }
    let n = s.chars().take_while(|x| *x == c).count();
    if c == '-' && n > 1 || n > 5 {
        return None;
    }
    let rest = &s[n..];
    rest.strip_prefix(' ').map(|r| (c, n, r))
}

/// `term:: description` → (term, nesting depth, description)
fn description(t: &str) -> Option<(&str, usize, &str)> {
    ["::::", ":::", "::", ";;"].iter().enumerate().find_map(|(i, marker)| {
        let at = t.find(marker)?;
        let (term, rest) = (&t[..at], &t[at + marker.len()..]);
        let depth = [3, 2, 1, 4][i];
        (!term.trim().is_empty() && (rest.is_empty() || rest.starts_with(' ')) && !term.contains("://"))
            .then(|| (term.trim(), depth, rest.trim()))
    })
}

fn is_block_start(t: &str) -> bool {
    t.is_empty()
        || t == "+"
        || is_delim(t)
        || t.starts_with("//")
        || list_marker(t).is_some()
        || description(t).is_some()
        || heading_level(t).is_some()
        || (t.starts_with('[') && t.ends_with(']'))
        || t.starts_with("image::")
}

fn heading_level(t: &str) -> Option<(usize, &str)> {
    let n = t.chars().take_while(|c| *c == '=').count();
    if (1..=6).contains(&n) {
        t[n..].strip_prefix(' ').map(|r| (n, r.trim()))
    } else {
        None
    }
}

/// Joins paragraph lines; a trailing ` +` is a hard line break.
pub fn join_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        match line.strip_suffix(" +") {
            Some(l) => {
                out.push_str(l.trim_end());
                out.push('\n');
            }
            None => out.push_str(line),
        }
    }
    out
}

fn plain_block(prefix: &str, cont: &str, segs: Vec<Seg>) -> Block {
    Block { prefix: prefix.into(), cont: cont.into(), segs, kind: Kind::Wrap, bg: None, anchor: None }
}

fn indent_blocks(blocks: &mut [Block], mark: &str) {
    for b in blocks {
        b.prefix = format!("{mark}{}", b.prefix);
        b.cont = format!("{mark}{}", b.cont);
    }
}

fn admonition(label: &str, color: Color) -> Block {
    plain_block("", "", vec![Seg::new(format!("{label}:"), Style::default().fg(color).add_modifier(Modifier::BOLD))])
}

fn attribution(attrs: &Attrs) -> Option<Block> {
    let who: Vec<&str> = [attrs.pos(1), attrs.pos(2)].into_iter().filter(|s| !s.is_empty()).collect();
    (!who.is_empty()).then(|| plain_block("▎ ", "▎ ", vec![Seg::new(format!("— {}", who.join(", ")), dim())]))
}

fn verse(lines: &[&str]) -> impl Iterator<Item = Block> {
    lines.iter().map(|l| Block::nowrap("▎ ", inline(l, Style::default()), None))
}

impl Parser {
    fn toc(&self, title: &str, depth: usize) -> Vec<Block> {
        let entries: Vec<&Heading> = self.headings.iter().filter(|h| h.level >= 2 && h.level <= depth + 1).collect();
        if entries.is_empty() {
            return vec![];
        }
        let mut out = vec![plain_block("", "", vec![Seg::new(title, Style::default().add_modifier(Modifier::BOLD))])];
        for h in entries {
            let indent = "  ".repeat(h.level - 2);
            let seg = link_seg(&h.title, &format!("#{}", h.anchor), Style::default());
            out.push(plain_block(&format!("{indent}• "), &format!("{indent}  "), vec![seg]));
        }
        out.push(Block::blank(""));
        out
    }

    fn heading(&mut self, level: usize, text: &str, id: Option<String>, out: &mut Vec<Block>) {
        let mut title = String::new();
        if self.sectnums && (2..=4).contains(&level) {
            self.counters[level - 1] += 1;
            self.counters[level..].fill(0);
            for n in &self.counters[1..level] {
                title.push_str(&format!("{n}."));
            }
            title.push(' ');
        }
        title.push_str(text);
        let segs = inline(&title, heading_style(level));
        let anchor = id.unwrap_or_else(|| text.to_string());
        let shown = segs.iter().map(|s| s.text.as_str()).collect();
        self.headings.push(Heading { level, anchor: anchor.clone(), title: shown });
        let mut b = plain_block("", "", segs);
        b.anchor = Some(anchor);
        b.kind = Kind::Heading(level as u8);
        out.push(b);
        if level <= 2 {
            out.push(Block { kind: Kind::Rule(if level == 1 { '═' } else { '─' }), ..Block::blank("") });
        }
        out.push(Block::blank(""));
    }

    fn delimited_block(&mut self, delim: &str, inner: &[&str], attrs: &Attrs) -> Vec<Block> {
        if is_table_delim(delim) {
            return parse_table(self, inner, delim, attrs);
        }
        let style = attrs.pos(0);
        let lang = attrs.code_lang();
        match delim.as_bytes()[0] {
            b'/' => vec![],
            _ if lang.is_some() => code_blocks(lang.unwrap_or(""), &inner.join("\n"), ""),
            b'-' if delim != "--" => code_blocks("", &inner.join("\n"), ""),
            b'.' | b'+' => code_blocks("", &inner.join("\n"), ""),
            _ => {
                if let Some(&(label, color)) = ADMONITIONS.iter().find(|a| a.0 == style) {
                    let mut body = self.blocks(inner);
                    body.insert(0, admonition(label, color));
                    indent_blocks(&mut body, "▎ ");
                    return body;
                }
                if style == "verse" {
                    return verse(inner).chain(attribution(attrs)).collect();
                }
                let mut body = self.blocks(inner);
                let mark = match delim.as_bytes()[0] {
                    b'_' => "▎ ",
                    _ if style == "quote" => "▎ ",
                    b'-' => "",
                    _ => "│ ",
                };
                indent_blocks(&mut body, mark);
                if mark == "▎ " {
                    body.extend(attribution(attrs));
                }
                body
            }
        }
    }

    pub fn blocks(&mut self, lines: &[&str]) -> Vec<Block> {
        let mut out: Vec<Block> = vec![];
        let mut i = 0;
        let mut attrs = Attrs::default();
        let mut pending_id: Option<String> = None;
        let mut counters: Vec<usize> = vec![];
        let mut item_indent = String::new();
        let mut attached: Option<(usize, String)> = None;
        let n = lines.len();

        while i < n {
            if let Some((start, indent)) = attached.take_if(|a| out.len() > a.0) {
                indent_blocks(&mut out[start..], &indent);
            }
            let t = lines[i].trim_end();
            let tt = t.trim();
            i += 1;
            if tt.is_empty() {
                continue;
            }
            if tt.starts_with("//") && !tt.starts_with("////") {
                continue;
            }
            if let Some(id) = tt.strip_prefix("[[").and_then(|r| r.strip_suffix("]]")) {
                pending_id = Some(id.split(',').next().unwrap_or("").to_string());
                continue;
            }
            if let Some(inner) = tt.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                attrs.add(inner);
                continue;
            }
            if tt.starts_with('.') && !tt.starts_with("..") && !tt.starts_with(". ") && tt.len() > 1 {
                out.push(plain_block("", "", inline(&tt[1..], Style::default().add_modifier(Modifier::BOLD))));
                continue;
            }
            if tt == "+" {
                if out.last().is_some_and(|b| b.segs.is_empty() && matches!(b.kind, Kind::NoWrap)) {
                    out.pop();
                }
                attached = Some((out.len(), item_indent.clone()));
                continue;
            }
            let attrs = std::mem::take(&mut attrs);
            let id = attrs.id.clone().or_else(|| pending_id.take());
            if let Some((level, text)) = heading_level(tt) {
                counters.clear();
                self.heading(level, text, id, &mut out);
                continue;
            }
            if matches!(tt, "'''" | "---" | "***" | "<<<") {
                out.push(Block { kind: Kind::Rule('─'), ..Block::blank("") });
                out.push(Block::blank(""));
                continue;
            }
            if let Some(lang) = tt.strip_prefix("```") {
                let start = i;
                while i < n && lines[i].trim_end() != "```" {
                    i += 1;
                }
                out.extend(code_blocks(lang, &lines[start..i].join("\n"), ""));
                out.push(Block::blank(""));
                i += 1;
                continue;
            }
            if is_delim(tt) {
                counters.clear();
                let start = i;
                while i < n && lines[i].trim_end() != tt {
                    i += 1;
                }
                let inner = &lines[start..i.min(n)];
                i += 1;
                let mut body = self.delimited_block(tt, inner, &attrs);
                if body.is_empty() {
                    continue;
                }
                body[0].anchor = id.or(body[0].anchor.take());
                out.extend(body);
                out.push(Block::blank(""));
                continue;
            }
            if let Some(rest) = tt.strip_prefix("image::") {
                let (target, alt) = rest.split_once('[').unwrap_or((rest, ""));
                let alt = alt.trim_end_matches(']');
                let mut seg = Seg::new(format!("▣ {}", if alt.is_empty() { target } else { alt }), link_style());
                seg.link = Some(target.to_string());
                out.push(plain_block("", "", vec![seg]));
                out.push(Block::blank(""));
                continue;
            }
            let next_is_item = |i: usize| {
                let is_item = |l: &str| list_marker(l).is_some() || description(l.trim()).is_some() || l.trim() == "+";
                matches!(lines.get(i).map(|l| l.trim()), Some(nt) if is_item(nt) || nt.is_empty() && lines.get(i + 1).is_some_and(|l| is_item(l)))
            };
            if let Some((c, depth, text)) = list_marker(t) {
                let mut item = vec![text];
                while i < n && !is_block_start(lines[i].trim()) {
                    item.push(lines[i]);
                    i += 1;
                }
                let text = join_lines(&item);
                let marker = if c == '.' || c == '<' {
                    counters.truncate(depth);
                    counters.resize(depth, 0);
                    counters[depth - 1] += 1;
                    format!("{}. ", counters[depth - 1])
                } else {
                    "• ".to_string()
                };
                let (marker, text) = if let Some(r) = text.strip_prefix("[x] ").or_else(|| text.strip_prefix("[*] ")) {
                    ("☑ ".to_string(), r)
                } else if let Some(r) = text.strip_prefix("[ ] ") {
                    ("☐ ".to_string(), r)
                } else {
                    (marker, text.as_str())
                };
                let indent = "  ".repeat(depth - 1);
                item_indent = format!("{indent}{}", spaces(marker.width()));
                out.push(plain_block(&format!("{indent}{marker}"), &item_indent, inline(text, Style::default())));
                if !next_is_item(i) {
                    out.push(Block::blank(""));
                }
                continue;
            }
            if let Some((term, depth, text)) = description(tt) {
                let indent = "  ".repeat(depth - 1);
                item_indent = format!("{indent}  ");
                out.push(plain_block(&indent, &indent, inline(term, Style::default().add_modifier(Modifier::BOLD))));
                let mut body = if text.is_empty() { vec![] } else { vec![text] };
                while i < n && !is_block_start(lines[i].trim()) {
                    body.push(lines[i]);
                    i += 1;
                }
                if !body.is_empty() {
                    out.push(plain_block(&item_indent, &item_indent, inline(&join_lines(&body), Style::default())));
                }
                if !next_is_item(i) {
                    out.push(Block::blank(""));
                }
                continue;
            }
            counters.clear();
            if tt.starts_with('>') {
                let mut quoted = vec![tt];
                while i < n && !lines[i].trim().is_empty() {
                    quoted.push(lines[i].trim());
                    i += 1;
                }
                let mut stripped: Vec<&str> =
                    quoted.iter().map(|l| l.strip_prefix('>').map_or(*l, |r| r.strip_prefix(' ').unwrap_or(r))).collect();
                let author = stripped.last().and_then(|l| l.strip_prefix("-- "));
                if author.is_some() {
                    stripped.pop();
                }
                let mut body = self.blocks(&stripped);
                if let Some(a) = author {
                    body.push(plain_block("", "", vec![Seg::new(format!("— {a}"), dim())]));
                }
                indent_blocks(&mut body, "▎ ");
                out.extend(body);
                out.push(Block::blank(""));
                continue;
            }
            let mut paragraph = vec![t];
            let lang = attrs.code_lang();
            let literal = t.starts_with([' ', '\t']) || matches!(attrs.pos(0), "literal" | "listing");
            while i < n {
                let nt = lines[i].trim();
                if nt.is_empty() || !(literal || lang.is_some()) && is_block_start(nt) {
                    break;
                }
                paragraph.push(lines[i].trim_end());
                i += 1;
            }
            if literal || lang.is_some() {
                let indent = paragraph.iter().map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
                let body: Vec<&str> = paragraph.iter().map(|l| &l[indent..]).collect();
                out.extend(code_blocks(lang.unwrap_or(""), &body.join("\n"), ""));
                out.push(Block::blank(""));
                continue;
            }
            if attrs.pos(0) == "verse" {
                out.extend(verse(&paragraph).chain(attribution(&attrs)));
                out.push(Block::blank(""));
                continue;
            }
            let text = if attrs.option("hardbreaks") {
                paragraph.iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n")
            } else {
                join_lines(&paragraph)
            };
            if attrs.pos(0) == "quote" {
                out.push(plain_block("▎ ", "▎ ", inline(&text, Style::default())));
                out.extend(attribution(&attrs));
                out.push(Block::blank(""));
                continue;
            }
            let found = ADMONITIONS.iter().find_map(|&(l, c)| {
                if attrs.pos(0) == l {
                    return Some((l, c, text.as_str()));
                }
                text.strip_prefix(l)?.strip_prefix(':').map(|r| (l, c, r.trim_start()))
            });
            let mut segs = vec![];
            let body = match found {
                Some((label, color, body)) => {
                    segs.push(Seg::new(format!("{label}: "), Style::default().fg(color).add_modifier(Modifier::BOLD)));
                    body
                }
                None => &text,
            };
            segs.extend(inline(body, Style::default()));
            let mut b = plain_block("", "", segs);
            b.anchor = id;
            out.push(b);
            out.push(Block::blank(""));
        }
        if let Some((start, indent)) = attached {
            indent_blocks(&mut out[start..], &indent);
        }
        out
    }
}

fn prev_ok(s: &str, at: usize) -> bool {
    !s[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
}

fn delimited(rest: &str, m: &str) -> Option<(String, usize)> {
    let body = rest.strip_prefix(m)?;
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    let end = body.find(m)?;
    if end == 0 || body[..end].ends_with(char::is_whitespace) {
        return None;
    }
    if m.len() == 1 && body[end + 1..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((body[..end].to_string(), m.len() * 2 + end))
}

fn link_seg(text: &str, url: &str, base: Style) -> Seg {
    Seg { text: text.to_string(), style: base.patch(link_style()), link: Some(url.to_string()) }
}

/// `name:target[text]` → (target, text, consumed bytes)
fn inline_macro<'a>(rest: &'a str, name: &str) -> Option<(&'a str, &'a str, usize)> {
    let r = rest.strip_prefix(name)?;
    let (target, tail) = r.split_once('[')?;
    let end = tail.find(']')?;
    (!target.contains(char::is_whitespace)).then(|| (target, &tail[..end], rest.len() - tail.len() + end + 1))
}

fn script(text: &str, superscript: bool) -> String {
    let table = if superscript { "⁰¹²³⁴⁵⁶⁷⁸⁹" } else { "₀₁₂₃₄₅₆₇₈₉" };
    if text.bytes().all(|b| b.is_ascii_digit()) {
        text.bytes().filter_map(|b| table.chars().nth(usize::from(b - b'0'))).collect()
    } else {
        format!("{}{text}", if superscript { '^' } else { '_' })
    }
}

pub fn inline(s: &str, base: Style) -> Vec<Seg> {
    let mut out: Vec<Seg> = vec![];
    let mut buf = String::new();
    let mut i = 0;
    macro_rules! flush {
        () => {
            if !buf.is_empty() {
                out.push(Seg::new(std::mem::take(&mut buf), base));
            }
        };
    }
    let bold = base.add_modifier(Modifier::BOLD);
    while i < s.len() {
        let rest = &s[i..];
        let mut consumed = 0;

        if let Some((target, text, used)) = inline_macro(rest, "link:").or_else(|| inline_macro(rest, "xref:")) {
            flush!();
            out.push(link_seg(if text.is_empty() { target } else { text }, target, base));
            consumed = used;
        } else if let Some((target, text, used)) = inline_macro(rest, "mailto:") {
            flush!();
            out.push(link_seg(if text.is_empty() { target } else { text }, &format!("mailto:{target}"), base));
            consumed = used;
        } else if let Some((target, alt, used)) = inline_macro(rest, "image:").filter(|_| !rest.starts_with("image::")) {
            flush!();
            out.push(link_seg(&format!("▣ {}", if alt.is_empty() { target } else { alt }), target, base));
            consumed = used;
        } else if let Some(("", keys, used)) = inline_macro(rest, "kbd:") {
            flush!();
            out.push(Seg::new(keys, base.patch(code_style())));
            consumed = used;
        } else if let Some(("", label, used)) = inline_macro(rest, "btn:") {
            flush!();
            out.push(Seg::new(format!("[{label}]"), bold));
            consumed = used;
        } else if let Some((menu, items, used)) = inline_macro(rest, "menu:") {
            flush!();
            let path: Vec<&str> = std::iter::once(menu).chain(items.split('>').map(str::trim)).filter(|p| !p.is_empty()).collect();
            out.push(Seg::new(path.join(" ▸ "), bold));
            consumed = used;
        } else if let Some(("", _, used)) = inline_macro(rest, "pass:") {
            buf.push_str(&rest["pass:[".len()..used - 1]);
            consumed = used;
        } else if let Some((_, _, used)) = inline_macro(rest, "anchor:") {
            consumed = used;
        } else if let Some(end) = rest.strip_prefix("[[").and_then(|r| r.find("]]")) {
            consumed = end + 4;
        } else if let Some(r) = rest.strip_prefix("[.").filter(|r| r.split_once(']').is_some_and(|(_, t)| t.starts_with('#'))) {
            consumed = 2 + r.find(']').unwrap_or(0) + 1;
        } else if let Some(r) = rest.strip_prefix("<<") {
            if let Some(end) = r.find(">>") {
                flush!();
                let (target, text) = r[..end].split_once(',').unwrap_or((&r[..end], &r[..end]));
                let url = if target.contains('#') || target.contains('.') { target.to_string() } else { format!("#{target}") };
                out.push(link_seg(text.trim(), &url, base));
                consumed = 2 + end + 2;
            }
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(|c: char| c.is_whitespace() || c == '[' || c == '<' || c == '>').unwrap_or(rest.len());
            let mut url = &rest[..end];
            if rest[end..].starts_with('[') {
                if let Some(close) = rest[end..].find(']') {
                    flush!();
                    let t = &rest[end + 1..end + close];
                    out.push(link_seg(if t.is_empty() { url } else { t }, url, base));
                    consumed = end + close + 1;
                }
            }
            if consumed == 0 {
                url = url.trim_end_matches(['.', ',', ';', ')']);
                flush!();
                out.push(link_seg(url, url, base));
                consumed = url.len();
            }
        } else if let Some(end) = rest.strip_prefix("+++").and_then(|r| r.find("+++")) {
            buf.push_str(&rest[3..3 + end]);
            consumed = end + 6;
        } else if rest.starts_with('+') && prev_ok(s, i) && !s[..i].ends_with('+') {
            if let Some((inner, used)) = delimited(rest, "+") {
                buf.push_str(&inner);
                consumed = used;
            }
        } else if rest.starts_with('`') {
            if let Some(end) = rest[1..].find('`') {
                flush!();
                out.push(Seg::new(&rest[1..1 + end], base.patch(code_style())));
                consumed = end + 2;
            }
        } else if rest.starts_with(['^', '~']) {
            let mark = &rest[..1];
            if let Some(end) = rest[1..].find(mark).filter(|&e| e > 0 && !rest[1..1 + e].contains(char::is_whitespace)) {
                buf.push_str(&script(&rest[1..1 + end], mark == "^"));
                consumed = end + 2;
            }
        } else if let Some(m) = ["**", "*", "__", "_", "##", "#"].into_iter().find(|m| rest.starts_with(m)) {
            if m.len() == 2 || prev_ok(s, i) {
                if let Some((inner, used)) = delimited(rest, m) {
                    flush!();
                    let style = match m.as_bytes()[0] {
                        b'*' => bold,
                        b'_' => base.add_modifier(Modifier::ITALIC),
                        _ => base.fg(Color::Black).bg(Color::Yellow),
                    };
                    out.extend(inline(&inner, style));
                    consumed = used;
                }
            }
        }

        if consumed > 0 {
            i += consumed;
        } else {
            let c = rest.chars().next().unwrap();
            buf.push(c);
            i += c.len_utf8();
        }
    }
    flush!();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(src: &str) -> String {
        let doc = parse(src, Path::new("."));
        layout(&doc, 100, true)
            .iter()
            .map(|l| l.segs.iter().map(|s| s.text.as_str()).collect::<String>().trim_end().to_string())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn header_attribute_marks_table_header() {
        for attr in ["[%header]", "[options=\"header\"]", "[cols=\"1,1\",opts=header]"] {
            let blocks = parse(&format!("{attr}\n|===\n|a |b\n|c |d\n|===\n"), Path::new("."));
            assert!(blocks.blocks.iter().any(|b| matches!(&b.kind, Kind::Table(t) if t.header)), "{attr}");
        }
    }

    #[test]
    fn cell_specifiers_and_line_breaks() {
        let out = render("[cols=\"1,1,1\"]\n|===\ns|x >s|y 3*|z +\nw\nh|k | a\\|b >|r\n|===\n");
        for gone in ["s|", ">s", "3*", " +", "h|"] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        assert!(out.contains("a|b"), "{out}");
    }

    #[test]
    fn one_cell_per_line_csv_and_nested_tables() {
        let grid = "│ a │ b │\n└───┴───┘";
        assert!(render("[cols=2]\n|===\n|a\n|b\n|===\n").contains(grid));
        assert!(render(",===\n\"a\",b\n,===\n").contains(grid));
        assert!(render("[format=csv]\n|===\na,b\n|===\n").contains(grid));
        let nested = render("|===\na|\n* item\n\n!===\n!n1 !n2\n!===\n|===\n");
        assert!(nested.contains("• item") && nested.contains("│ n1 │ n2 │"), "{nested}");
    }

    #[test]
    fn attributes_conditionals_toc_and_section_numbers() {
        let src = "= T\n:toc:\n:toc-title: 目次\n:sectnums:\n:v: 1.2\n\n== One\n\nver {v} {missing}\n\nifdef::nope[]\nhidden\nendif::[]\n\n----\n{v}\n----\n";
        let out = render(src);
        assert!(out.contains("目次\n• 1. One"), "{out}");
        assert!(out.contains("ver 1.2 {missing}") && !out.contains("hidden") && out.contains("{v}"), "{out}");
    }

    #[test]
    fn blocks_lists_and_inline_macros() {
        let src = "[NOTE]\n====\nbody\n====\n\nterm:: desc\n\n* item\n+\n----\ncode\n----\n\nx^2^ kbd:[Esc] menu:File[Save] 1 + 2 footnote:[fine]\n";
        let out = render(src);
        for want in ["▎ NOTE:", "▎ body", "term\n  desc", "• item", "   code", "x² Esc File ▸ Save 1 + 2 [1]", "[1] fine"] {
            assert!(out.contains(want), "{want}: {out}");
        }
    }

    #[test]
    fn include_reads_relative_files_only() {
        let dir = std::env::temp_dir().join(format!("tdr-include-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("part.adoc"), "== Part\n").unwrap();
        let ok = parse("include::part.adoc[leveloffset=+1]\n", &dir);
        assert!(ok.blocks[0].segs.iter().any(|s| s.text == "Part"));
        let absolute = format!("include::{}[]\n", dir.join("part.adoc").display());
        assert!(parse(&absolute, &dir).blocks[0].segs.iter().any(|s| s.text.starts_with("include:")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
