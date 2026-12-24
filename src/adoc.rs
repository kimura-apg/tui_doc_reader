use crate::code::code_blocks;
use crate::doc::*;
use ratatui::style::{Color, Modifier, Style};

pub fn parse(src: &str) -> Doc {
    let lines: Vec<&str> = src.lines().collect();
    Doc { blocks: parse_lines(&lines) }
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

fn is_delim(t: &str) -> bool {
    let b = t.as_bytes();
    t.len() >= 4 && b.iter().all(|c| *c == b[0]) && matches!(b[0], b'-' | b'.' | b'=' | b'_' | b'*' | b'+')
        || t == "|==="
}

fn list_marker(t: &str) -> Option<(char, usize, &str)> {
    let s = t.trim_start();
    let c = s.chars().next()?;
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

fn is_block_start(t: &str) -> bool {
    t.is_empty()
        || is_delim(t)
        || t.starts_with("//")
        || list_marker(t).is_some()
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

fn plain_block(prefix: &str, cont: &str, segs: Vec<Seg>) -> Block {
    Block { prefix: prefix.into(), cont: cont.into(), segs, kind: Kind::Wrap, bg: None, anchor: None }
}

fn parse_lines(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    let mut i = 0;
    let mut lang: Option<String> = None;
    let mut header_attr = false;
    let mut pending_id: Option<String> = None;
    let mut counters: Vec<usize> = vec![];
    let n = lines.len();

    while i < n {
        let t = lines[i].trim_end();
        let tt = t.trim();
        i += 1;
        if tt.is_empty() {
            continue;
        }
        if tt.starts_with("////") {
            while i < n && !lines[i].trim().starts_with("////") {
                i += 1;
            }
            i += 1;
            continue;
        }
        if tt.starts_with("//") {
            continue;
        }
        if tt.starts_with(':') && tt[1..].contains(':') {
            continue;
        }
        if let Some(id) = tt.strip_prefix("[[").and_then(|r| r.strip_suffix("]]")) {
            pending_id = Some(id.split(',').next().unwrap_or("").to_string());
            continue;
        }
        if tt.starts_with('[') && tt.ends_with(']') {
            let inner = &tt[1..tt.len() - 1];
            let mut parts = inner.split(',').map(str::trim);
            let first = parts.next().unwrap_or("");
            if inner.contains("%header") || (inner.contains("opt") && inner.contains("header")) {
                header_attr = true;
            }
            if first == "source" {
                lang = Some(parts.next().unwrap_or("").to_string());
            } else if first == "mermaid" {
                lang = Some("mermaid".into());
            } else if let Some(id) = first.strip_prefix('#') {
                pending_id = Some(id.to_string());
            }
            continue;
        }
        if let Some((lvl, text)) = heading_level(tt) {
            counters.clear();
            let st = heading_style(lvl);
            let mut b = plain_block("", "", inline(text, st));
            b.anchor = Some(pending_id.take().unwrap_or_else(|| text.to_string()));
            out.push(b);
            if lvl <= 2 {
                out.push(Block { kind: Kind::Rule(if lvl == 1 { '═' } else { '─' }), ..Block::blank("") });
            }
            out.push(Block::blank(""));
            continue;
        }
        if tt.starts_with('.') && !tt.starts_with("..") && !tt.starts_with(". ") && tt.len() > 1 {
            out.push(plain_block("", "", inline(&tt[1..], Style::default().add_modifier(Modifier::BOLD))));
            continue;
        }
        if tt == "'''" || tt == "---" {
            out.push(Block { kind: Kind::Rule('─'), ..Block::blank("") });
            out.push(Block::blank(""));
            continue;
        }
        if is_delim(tt) {
            counters.clear();
            let mut inner: Vec<&str> = vec![];
            while i < n && lines[i].trim_end() != tt {
                inner.push(lines[i]);
                i += 1;
            }
            i += 1;
            match tt.as_bytes()[0] {
                b'-' | b'.' | b'+' => {
                    let l = lang.take().unwrap_or_default();
                    out.extend(code_blocks(&l, &inner.join("\n"), ""));
                }
                b'|' => {
                    out.extend(table(&inner, std::mem::take(&mut header_attr)));
                }
                b'_' | b'=' | b'*' => {
                    let mark = if tt.starts_with('_') { "▎ " } else { "│ " };
                    for mut b in parse_lines(&inner) {
                        b.prefix = format!("{mark}{}", b.prefix);
                        b.cont = format!("{mark}{}", b.cont);
                        out.push(b);
                    }
                }
                _ => {}
            }
            out.push(Block::blank(""));
            lang = None;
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
        if let Some((c, depth, text)) = list_marker(t) {
            let mut text = text.to_string();
            while i < n {
                let nt = lines[i].trim();
                if is_block_start(nt) {
                    break;
                }
                text.push(' ');
                text.push_str(nt);
                i += 1;
            }
            let marker = if c == '.' {
                counters.truncate(depth);
                while counters.len() < depth {
                    counters.push(0);
                }
                counters[depth - 1] += 1;
                format!("{}. ", counters[depth - 1])
            } else {
                "• ".to_string()
            };
            let (marker, text) = if let Some(r) = text.strip_prefix("[x] ").or_else(|| text.strip_prefix("[*] ")) {
                ("☑ ".to_string(), r.to_string())
            } else if let Some(r) = text.strip_prefix("[ ] ") {
                ("☐ ".to_string(), r.to_string())
            } else {
                (marker, text)
            };
            let indent = "  ".repeat(depth - 1);
            let w = unicode_width::UnicodeWidthStr::width(marker.as_str());
            out.push(plain_block(&format!("{indent}{marker}"), &format!("{indent}{}", spaces(w)), inline(&text, Style::default())));
            if !matches!(lines.get(i).map(|l| l.trim()), Some(nt) if list_marker(nt).is_some() || nt.is_empty() && lines.get(i + 1).is_some_and(|l| list_marker(l).is_some())) {
                out.push(Block::blank(""));
            }
            continue;
        }
        counters.clear();
        let mut text = tt.to_string();
        while i < n {
            let nt = lines[i].trim();
            if is_block_start(nt) {
                break;
            }
            text.push(' ');
            text.push_str(nt);
            i += 1;
        }
        let text = text.replace(" + ", "\n");
        let (label, color) = [("NOTE", Color::Blue), ("TIP", Color::Green), ("IMPORTANT", Color::Magenta), ("WARNING", Color::Yellow), ("CAUTION", Color::Red)]
            .into_iter()
            .find(|(l, _)| text.starts_with(&format!("{l}:")))
            .map_or((None, Color::Reset), |(l, c)| (Some(l), c));
        let mut segs = vec![];
        let body = if let Some(l) = label {
            segs.push(Seg::new(format!("{l}: "), Style::default().fg(color).add_modifier(Modifier::BOLD)));
            text[l.len() + 1..].trim_start().to_string()
        } else {
            text
        };
        segs.extend(inline(&body, Style::default()));
        let mut b = plain_block("", "", segs);
        b.anchor = pending_id.take();
        out.push(b);
        out.push(Block::blank(""));
    }
    out
}

fn table(inner: &[&str], mut header: bool) -> Vec<Block> {
    let mut rows: Vec<Vec<Vec<Seg>>> = vec![];
    for (idx, l) in inner.iter().enumerate() {
        let l = l.trim();
        if l.is_empty() {
            if idx == 1 {
                header = true;
            }
            continue;
        }
        if l.starts_with('|') {
            rows.push(l[1..].split('|').map(|c| inline(c.trim(), Style::default())).collect());
        } else if let Some(last) = rows.last_mut().and_then(|r| r.last_mut()) {
            last.extend(inline(&format!(" {l}"), Style::default()));
        }
    }
    render_table(rows, header, "")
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
    while i < s.len() {
        let rest = &s[i..];
        let mut consumed = 0;

        if let Some(r) = rest.strip_prefix("link:").or_else(|| rest.strip_prefix("xref:")) {
            if let Some((target, tail)) = r.split_once('[') {
                if let Some(end) = tail.find(']') {
                    if !target.contains(char::is_whitespace) {
                        flush!();
                        let text = if tail[..end].is_empty() { target } else { &tail[..end] };
                        out.push(link_seg(text, target, base));
                        consumed = rest.len() - tail[end + 1..].len();
                    }
                }
            }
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
        } else if rest.starts_with('`') {
            if let Some(end) = rest[1..].find('`') {
                flush!();
                out.push(Seg::new(&rest[1..1 + end], base.patch(code_style())));
                consumed = end + 2;
            }
        } else if let Some((m, mods)) = ["**", "*", "__", "_"].iter().find(|m| rest.starts_with(**m)).map(|m| {
            (*m, if m.starts_with('*') { Modifier::BOLD } else { Modifier::ITALIC })
        }) {
            if m.len() == 2 || prev_ok(s, i) {
                if let Some((inner, used)) = delimited(rest, m) {
                    flush!();
                    out.extend(inline(&inner, base.add_modifier(mods)));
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

    #[test]
    fn header_attribute_marks_table_header() {
        for attr in ["[%header]", "[options=\"header\"]", "[cols=\"1,1\",opts=header]"] {
            let blocks = parse(&format!("{attr}\n|===\n|a |b\n|c |d\n|===\n"));
            assert!(blocks.blocks.iter().any(|b| matches!(b.kind, Kind::Table { header: true, .. })), "{attr}");
        }
    }
}
