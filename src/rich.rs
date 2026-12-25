//! Maps a block's source to what is shown while editing, hiding markup but keeping byte offsets.

use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::doc::{code_style, dim, link_style};
use crate::editor::{break_len, list_marker, placeholder};

const HIDDEN: usize = usize::MAX;

#[derive(Clone, Copy)]
pub struct Item {
    pub ch: char,
    pub style: Style,
    start: usize,
    end: usize,
}

/// An editable stretch of source shown on one row.
#[derive(Clone, Copy)]
pub struct Region {
    pub from: usize,
    pub to: usize,
    first: usize,
    len: usize,
}

#[derive(Default)]
pub struct Row {
    pub items: Vec<Item>,
    pub regions: Vec<Region>,
    pub bg: Option<Color>,
    /// heading level of the source line, and whether this row starts it
    pub heading: Option<(u8, bool)>,
}

pub struct Mark {
    pub open: usize,
    pub inner: usize,
    pub close: usize,
    pub end: usize,
    /// `Some` for links
    pub url: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Text,
    Code,
    Table,
    Raw,
}

pub struct View {
    pub rows: Vec<Row>,
    pub marks: Vec<Mark>,
    /// block kind of every region, in order
    kinds: Vec<Kind>,
    pub mermaid: bool,
}

fn width(c: char) -> usize {
    c.width().unwrap_or(0)
}

fn decor(text: &str, style: Style) -> Vec<Item> {
    text.chars().map(|ch| Item { ch, style, start: HIDDEN, end: HIDDEN }).collect()
}

impl View {
    pub fn regions(&self) -> impl Iterator<Item = (usize, Region, Kind)> + '_ {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(y, row)| row.regions.iter().map(move |r| (y, *r)))
            .zip(&self.kinds)
            .map(|((y, r), &k)| (y, r, k))
    }

    /// Index of the region showing `at`, or the nearest one when `at` is inside hidden markup.
    pub fn region(&self, at: usize) -> Option<usize> {
        let distance = |r: &Region| if at < r.from { r.from - at } else { at.saturating_sub(r.to) };
        let mut best: Option<(usize, usize)> = None;
        for (i, (_, r, _)) in self.regions().enumerate() {
            let d = distance(&r);
            // on a tie the later region wins, which puts a wrap point at the start of the next row
            if best.is_none_or(|(b, _)| d <= b) {
                best = Some((d, i));
            }
        }
        best.map(|(_, i)| i)
    }

    pub fn nth(&self, i: usize) -> Option<(usize, Region, Kind)> {
        self.regions().nth(i)
    }

    pub fn snap(&self, at: usize) -> usize {
        match self.region(at).and_then(|i| self.nth(i)) {
            Some((_, r, _)) => at.clamp(r.from, r.to),
            None => at,
        }
    }

    fn items(&self, y: usize, r: Region) -> &[Item] {
        &self.rows[y].items[r.first..r.first + r.len]
    }

    pub fn caret(&self, at: usize) -> (usize, usize) {
        let Some((y, r, _)) = self.region(at).and_then(|i| self.nth(i)) else { return (0, 0) };
        let lead: usize = self.rows[y].items[..r.first].iter().map(|i| width(i.ch)).sum();
        let used: usize = self.items(y, r).iter().take_while(|i| i.start < at).map(|i| width(i.ch)).sum();
        (y, lead + used)
    }

    /// Source range of the visible character before `at` within its region.
    pub fn before(&self, at: usize) -> Option<(usize, usize)> {
        let (y, r, _) = self.nth(self.region(at)?)?;
        self.items(y, r).iter().rev().find(|i| i.start < at).map(|i| (i.start, i.end))
    }

    pub fn after(&self, at: usize) -> Option<(usize, usize)> {
        let (y, r, _) = self.nth(self.region(at)?)?;
        self.items(y, r).iter().find(|i| i.end > at).map(|i| (i.start, i.end))
    }

    pub fn offset_at(&self, y: usize, x: usize) -> Option<usize> {
        let row = self.rows.get(y)?;
        let mut best = None;
        for r in &row.regions {
            let start: usize = row.items[..r.first].iter().map(|i| width(i.ch)).sum();
            if best.is_some() && x < start {
                break;
            }
            let mut left = start;
            let mut at = r.to;
            for item in &row.items[r.first..r.first + r.len] {
                left += width(item.ch);
                if left > x {
                    at = item.start;
                    break;
                }
            }
            best = Some(at);
        }
        best
    }
}

struct Ch {
    ch: char,
    style: Style,
    start: usize,
    end: usize,
}

struct Inline<'a> {
    text: &'a str,
    adoc: bool,
    chars: Vec<Ch>,
    marks: Vec<Mark>,
}

impl Inline<'_> {
    /// First `close` after `from` that can end a span; content must not be empty or padded.
    fn closer(&self, from: usize, end: usize, close: &str) -> Option<usize> {
        let mut at = from;
        while let Some(i) = self.text[at..end].find(close).map(|i| at + i) {
            let inner = &self.text[from..i];
            let longer = close.len() == 1 && self.text[i + 1..end].starts_with(close);
            if !inner.is_empty() && !inner.ends_with(char::is_whitespace) && !inner.starts_with(char::is_whitespace) && !longer {
                return Some(i);
            }
            at = i + close.len() + usize::from(longer);
        }
        None
    }

    fn push(&mut self, at: usize, ch: char, len: usize, style: Style) {
        self.chars.push(Ch { ch, style, start: at, end: at + len });
    }

    fn mark(&mut self, open: usize, inner: usize, close: usize, end: usize, url: Option<String>) {
        self.marks.push(Mark { open, inner, close, end, url });
    }

    /// `[label](url)` or asciidoc `target[label]`; returns the offset after it.
    fn link(&mut self, at: usize, end: usize, style: Style) -> Option<usize> {
        let rest = &self.text[at..end];
        let shown = link_style();
        if !self.adoc {
            let image = rest.starts_with("![");
            let open = at + usize::from(image);
            if !self.text[open..end].starts_with('[') {
                return None;
            }
            let close = open + self.text[open..end].find("](")?;
            let stop = close + 2 + self.text[close + 2..end].find(')')?;
            if close == open + 1 {
                return None;
            }
            if image {
                self.chars.extend("▣ ".chars().map(|ch| Ch { ch, style: dim(), start: open + 1, end: open + 1 }));
            }
            self.walk(open + 1, close, style.patch(shown));
            self.mark(at, open + 1, close, stop + 1, Some(self.text[close + 2..stop].to_string()));
            return Some(stop + 1);
        }
        if rest.starts_with("<<") {
            let stop = at + rest.find(">>")?;
            let comma = at + 2 + self.text[at + 2..stop].find(',')?;
            let lead = comma + 1 + self.text[comma + 1..stop].len() - self.text[comma + 1..stop].trim_start().len();
            self.walk(lead, stop, style.patch(shown));
            self.mark(at, lead, stop, stop + 2, Some(format!("#{}", &self.text[at + 2..comma])));
            return Some(stop + 2);
        }
        let prefix = ["link:", "xref:", "http://", "https://", "mailto:"].into_iter().find(|p| rest.starts_with(p))?;
        let open = at + rest.find('[')?;
        let target = &self.text[at..open];
        if target.contains(char::is_whitespace) {
            return None;
        }
        let close = open + 1 + self.text[open + 1..end].find(']')?;
        if close == open + 1 {
            return None;
        }
        let url = if matches!(prefix, "link:" | "xref:") { &target[prefix.len()..] } else { target };
        self.walk(open + 1, close, style.patch(shown));
        self.mark(at, open + 1, close, close + 1, Some(url.to_string()));
        Some(close + 1)
    }

    fn walk(&mut self, from: usize, end: usize, style: Style) {
        let bold = Modifier::BOLD;
        let italic = Modifier::ITALIC;
        let spans: &[(&str, Style)] = &if self.adoc {
            [
                ("**", Style::default().add_modifier(bold)),
                ("__", Style::default().add_modifier(italic)),
                ("`", code_style()),
                ("*", Style::default().add_modifier(bold)),
                ("_", Style::default().add_modifier(italic)),
                ("#", Style::default().fg(Color::Black).bg(Color::Yellow)),
            ]
        } else {
            [
                ("**", Style::default().add_modifier(bold)),
                ("__", Style::default().add_modifier(bold)),
                ("`", code_style()),
                ("*", Style::default().add_modifier(italic)),
                ("_", Style::default().add_modifier(italic)),
                ("~~", Style::default().add_modifier(Modifier::CROSSED_OUT)),
            ]
        };
        let mut at = from;
        'next: while at < end {
            let rest = &self.text[at..end];
            let c = rest.chars().next().unwrap_or_default();
            if c == '\\' && let Some(escaped) = rest[1..].chars().next().filter(char::is_ascii_punctuation) {
                self.push(at, escaped, 1 + escaped.len_utf8(), style);
                at += 1 + escaped.len_utf8();
                continue;
            }
            if let Some(next) = self.link(at, end, style) {
                at = next;
                continue;
            }
            for &(marker, extra) in spans {
                if !rest.starts_with(marker) {
                    continue;
                }
                let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
                let intraword = marker.starts_with('_') && !self.adoc && word(self.text[..at].chars().next_back());
                let inner = at + marker.len();
                let Some(close) = self.closer(inner, end, marker).filter(|_| !intraword) else { continue };
                let stop = close + marker.len();
                if marker == "`" {
                    for (i, ch) in self.text[inner..close].char_indices() {
                        self.push(inner + i, ch, ch.len_utf8(), style.patch(extra));
                    }
                } else {
                    self.walk(inner, close, style.patch(extra));
                }
                self.mark(at, inner, close, stop, None);
                at = stop;
                continue 'next;
            }
            // an unmatched marker run stays literal as a whole, so `**a` is not read as `*` + `*a`
            let run = if "*_`~#".contains(c) { rest.chars().take_while(|&x| x == c).count() } else { 1 };
            for _ in 0..run {
                self.push(at, c, c.len_utf8(), style);
                at += c.len_utf8();
            }
        }
    }
}

struct Builder<'a> {
    text: &'a str,
    adoc: bool,
    width: usize,
    view: View,
    /// ordered AsciiDoc items seen so far, per depth
    counters: Vec<usize>,
}

impl Builder<'_> {
    fn decor_row(&mut self, text: &str, style: Style) {
        self.view.rows.push(Row { items: decor(text, style), ..Row::default() });
    }

    fn inline(&mut self, from: usize, to: usize, style: Style) -> Vec<Item> {
        let mut inline = Inline { text: self.text, adoc: self.adoc, chars: vec![], marks: vec![] };
        inline.walk(from, to, style);
        self.view.marks.append(&mut inline.marks);
        inline.chars.into_iter().map(|c| Item { ch: c.ch, style: c.style, start: c.start, end: c.end }).collect()
    }

    /// Wraps editable items behind `prefix`, one region per screen row.
    fn flow(&mut self, prefix: Vec<Item>, items: Vec<Item>, from: usize, to: usize, bg: Option<Color>, kind: Kind) {
        let indent: usize = prefix.iter().map(|i| width(i.ch)).sum();
        let room = self.width.saturating_sub(indent).max(2);
        let mut lead = prefix;
        let mut rest = &items[..];
        let mut start = from;
        loop {
            let mut used = 0;
            let mut n = rest.iter().take_while(|i| {
                used += width(i.ch);
                used <= room
            })
            .count();
            if n < rest.len()
                && let Some(space) = rest[..n].iter().rposition(|i| i.ch == ' ').filter(|&s| s > 0)
            {
                n = space + 1;
            }
            let end = if n < rest.len() { rest[n].start } else { to };
            let first = lead.len();
            lead.extend_from_slice(&rest[..n]);
            self.view.rows.push(Row { items: lead, regions: vec![Region { from: start, to: end, first, len: n }], bg, heading: None });
            self.view.kinds.push(kind);
            rest = &rest[n..];
            start = end;
            if rest.is_empty() {
                break;
            }
            lead = decor(&" ".repeat(indent), Style::default());
        }
    }

    fn text_line(&mut self, from: usize, line: &str, bar: &str) {
        let to = from + line.len();
        let mark = if self.adoc { '=' } else { '#' };
        let level = line.chars().take_while(|&c| c == mark).count();
        let mut prefix = decor(bar, dim());
        let mut style = Style::default();
        let mut skip = 0;
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            let color = [Color::Magenta, Color::Cyan, Color::Green, Color::Yellow, Color::Blue, Color::Blue][level - 1];
            style = Style::default().fg(color).add_modifier(Modifier::BOLD);
            skip = level + 1;
        } else if let Some(m) = list_marker(line, self.adoc) {
            let indent = line.len() - line.trim_start().len();
            let marker = line[indent..m.len].trim_end();
            let boxed = if marker.ends_with("[ ]") { Some("☐ ") } else { marker.to_lowercase().ends_with("[x]").then_some("☑ ") };
            let symbol = if let Some(symbol) = boxed {
                symbol.to_string()
            } else if marker == ">" {
                "▎ ".to_string()
            } else if marker.starts_with(|c: char| c.is_ascii_digit()) || marker.starts_with('.') {
                let n = if self.adoc {
                    let level = marker.chars().take_while(|&c| c == '.').count().max(1);
                    self.counters.resize(level, 0);
                    self.counters[level - 1] += 1;
                    format!("{}.", self.counters[level - 1])
                } else {
                    marker.to_string()
                };
                format!("{n} ")
            } else {
                "• ".to_string()
            };
            let depth = if self.adoc { marker.chars().take_while(|&c| c == '*' || c == '.').count().saturating_sub(1) * 2 } else { indent };
            prefix.extend(decor(&format!("{}{symbol}", " ".repeat(depth)), Style::default().fg(Color::Yellow)));
            skip = m.len;
        }
        let items = self.inline(from + skip, to, style);
        let top = self.view.rows.len();
        self.flow(prefix, items, from + skip, to, None, Kind::Text);
        if level > 0 && skip == level + 1 {
            for (n, row) in self.view.rows[top..].iter_mut().enumerate() {
                row.heading = Some((level as u8, n == 0));
            }
        }
        if level <= 2 && skip == level + 1 && level > 0 {
            let rule = if level == 1 { "═" } else { "─" };
            self.decor_row(&rule.repeat(self.width), dim());
        }
    }

    fn verbatim(&mut self, from: usize, line: &str, kind: Kind) {
        let style = Style::default();
        let items = line.char_indices().map(|(i, ch)| Item { ch, style, start: from + i, end: from + i + ch.len_utf8() }).collect();
        let bg = (kind == Kind::Code).then_some(Color::Rgb(40, 40, 52));
        let pad = if kind == Kind::Code { "  " } else { "" };
        self.flow(decor(pad, style), items, from, from + line.len(), bg, kind);
    }

    /// Returns false when the table uses syntax the grid cannot edit.
    fn table(&mut self, rows: &[(usize, &str)], header: bool) -> bool {
        let mut grid: Vec<Vec<(usize, usize, Vec<Item>)>> = vec![];
        let marks = self.view.marks.len();
        for &(base, line) in rows {
            let line = line.trim_end();
            let mut bars: Vec<usize> = line.match_indices('|').map(|(i, _)| i).filter(|&i| !line[..i].ends_with('\\')).collect();
            if bars.first() != Some(&0) {
                self.view.marks.truncate(marks);
                return false;
            }
            if self.adoc || bars.last() != Some(&(line.len() - 1)) || bars.len() == 1 {
                bars.push(line.len());
            }
            let cells = bars
                .windows(2)
                .map(|w| {
                    let raw = &line[w[0] + 1..w[1]];
                    let lead = if raw.trim().is_empty() { raw.len().min(1) } else { raw.len() - raw.trim_start().len() };
                    let from = base + w[0] + 1 + lead;
                    let to = from + raw.trim().len();
                    let style = if header && grid.is_empty() { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
                    (from, to, self.inline(from, to, style))
                })
                .collect();
            grid.push(cells);
        }
        let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 || self.adoc && grid.iter().any(|r| r.len() != cols) {
            self.view.marks.truncate(marks);
            return false;
        }
        let wide: Vec<usize> = (0..cols)
            .map(|c| grid.iter().filter_map(|r| r.get(c)).map(|(_, _, items)| items.iter().map(|i| width(i.ch)).sum()).max().unwrap_or(0).max(3))
            .collect();
        let line = |l: &str, m: &str, r: &str| format!("{l}{}{r}", wide.iter().map(|w| "─".repeat(w + 2)).collect::<Vec<_>>().join(m));
        self.decor_row(&line("┌", "┬", "┐"), dim());
        let count = grid.len();
        for (y, cells) in grid.into_iter().enumerate() {
            let bg = (header && y == 0).then_some(Color::Indexed(238));
            let mut row = Row { bg: None, ..Row::default() };
            let mut cells = cells.into_iter();
            row.items.extend(decor("│", dim()));
            for &w in &wide {
                let cell = cells.next();
                let pad = |n: usize| {
                    let mut style = dim();
                    style.bg = bg;
                    decor(&" ".repeat(n), style)
                };
                row.items.extend(pad(1));
                let mut used = 0;
                if let Some((from, to, items)) = cell {
                    used = items.iter().map(|i| width(i.ch)).sum();
                    row.regions.push(Region { from, to, first: row.items.len(), len: items.len() });
                    self.view.kinds.push(Kind::Table);
                    row.items.extend(items.into_iter().map(|mut i| {
                        i.style.bg = i.style.bg.or(bg);
                        i
                    }));
                }
                row.items.extend(pad(w - used + 1));
                row.items.extend(decor("│", dim()));
            }
            self.view.rows.push(row);
            if header && y == 0 && count > 1 {
                self.decor_row(&line("├", "┼", "┤"), dim());
            }
        }
        self.decor_row(&line("└", "┴", "┘"), dim());
        true
    }

    fn build(&mut self) {
        let mut at = 0;
        let lines: Vec<(usize, &str)> = self
            .text
            .split('\n')
            .map(|l| {
                let start = at;
                at += l.len() + 1;
                (start, l)
            })
            .collect();
        let mut i = 0;
        let mut language = String::new();
        let mut bar = String::new();
        let mut header = false;
        while i < lines.len() {
            let (from, line) = lines[i];
            let t = line.trim();
            let rest = &lines[i + 1..];
            let markdown_fence = !self.adoc && (t.starts_with("```") || t.starts_with("~~~"));
            let adoc_code = self.adoc && t.len() >= 4 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '.')) || self.adoc && t.starts_with("```");
            if markdown_fence || adoc_code {
                let marker: String = if t.starts_with(['`', '~']) { t.chars().take(3).collect() } else { t.to_string() };
                if let Some(n) = rest.iter().position(|(_, l)| l.trim() == marker) {
                    let lang = if t.starts_with(['`', '~']) { t[3..].trim() } else { language.as_str() }.to_string();
                    self.view.mermaid |= lang == "mermaid" || language == "mermaid";
                    self.decor_row(&format!("╭─ {}", if lang.is_empty() { "code" } else { &lang }), dim());
                    for &(from, line) in &rest[..n] {
                        self.verbatim(from, line, Kind::Code);
                    }
                    if n == 0 {
                        // the fences sit on adjacent lines: typing goes between them
                        self.flow(decor("  ", Style::default()), vec![], from + line.len(), from + line.len(), None, Kind::Code);
                    }
                    self.decor_row("╰─", dim());
                    i += n + 2;
                    language.clear();
                    continue;
                }
            }
            if self.adoc && t == "|===" && let Some(n) = rest.iter().position(|(_, l)| l.trim() == "|===") {
                let inner = &rest[..n];
                let first_alone = inner.len() > 1 && !inner[0].1.trim().is_empty() && inner[1].1.trim().is_empty();
                let rows: Vec<(usize, &str)> = inner.iter().filter(|(_, l)| !l.trim().is_empty()).copied().collect();
                if self.table(&rows, header || first_alone) {
                    i += n + 2;
                    continue;
                }
                for &(from, line) in &lines[i..i + n + 2] {
                    self.verbatim(from, line, Kind::Raw);
                }
                i += n + 2;
                continue;
            }
            let separator = |l: &str| l.trim().starts_with('|') && l.contains('-') && l.trim().chars().all(|c| "|-: ".contains(c));
            if !self.adoc && t.starts_with('|') && rest.first().is_some_and(|(_, l)| separator(l)) {
                let n = 1 + rest[1..].iter().take_while(|(_, l)| l.trim().starts_with('|')).count();
                let rows: Vec<(usize, &str)> = std::iter::once(lines[i]).chain(rest[1..n].iter().copied()).collect();
                if self.table(&rows, true) {
                    i += n + 1;
                    continue;
                }
            }
            if self.adoc && ["____", "====", "****", "--"].contains(&t) {
                if bar.is_empty() {
                    bar = "▎ ".into();
                } else {
                    bar.clear();
                }
                i += 1;
                continue;
            }
            if self.adoc && t.starts_with('[') && t.ends_with(']') && !rest.is_empty() {
                header |= t.contains("header");
                let attrs: Vec<&str> = t[1..t.len() - 1].split(',').map(str::trim).collect();
                match attrs[..] {
                    ["source", lang, ..] => language = lang.to_string(),
                    ["mermaid", ..] => language = "mermaid".into(),
                    _ => {}
                }
                i += 1;
                continue;
            }
            // the markup for a blank block or a line break is not shown
            let shown = if line == placeholder(self.adoc) {
                ""
            } else if rest.is_empty() {
                line
            } else {
                &line[..line.len() - break_len(line, self.adoc)]
            };
            self.text_line(from, shown, &bar);
            i += 1;
        }
    }
}

pub fn project(text: &str, adoc: bool, width: usize, raw: bool) -> View {
    let view = View { rows: vec![], marks: vec![], kinds: vec![], mermaid: false };
    let mut builder = Builder { text, adoc, width: width.max(10), view, counters: vec![] };
    if raw {
        let mut at = 0;
        for line in text.split('\n') {
            builder.verbatim(at, line, Kind::Raw);
            at += line.len() + 1;
        }
    } else {
        builder.build();
    }
    // a block that is only hidden lines still needs somewhere to type
    if builder.view.kinds.is_empty() {
        builder.verbatim(0, text.split('\n').next().unwrap_or(""), Kind::Raw);
    }
    builder.view
}

impl Item {
    /// True when the character lies before source offset `at`.
    pub fn precedes(&self, at: usize) -> bool {
        self.start < at
    }
}

impl Row {
    pub fn editable(&self, r: &Region) -> &[Item] {
        &self.items[r.first..r.first + r.len]
    }

    pub fn text(&self) -> String {
        self.items.iter().map(|i| i.ch).collect()
    }

    pub fn width(&self) -> usize {
        self.text().width()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str, adoc: bool) -> Vec<String> {
        project(text, adoc, 60, false).rows.iter().map(|r| r.text().trim_end().to_string()).collect()
    }

    #[test]
    fn markup_is_hidden_and_offsets_survive() {
        assert_eq!(shown("- [x] **太** `c` [l](u)", false), ["☑ 太 c l"]);
        assert_eq!(shown("## h *i*", false)[0], "h i");
        assert_eq!(shown("**a and 2 * 3", false), ["**a and 2 * 3"]);
        assert_eq!(shown("*b* link:x.adoc[t]", true), ["b t"]);
        let view = project("a **b** c", false, 60, false);
        assert_eq!(view.before(8), Some((7, 8)));
        assert_eq!(view.before(7), Some((4, 5)));
        assert_eq!(view.after(2), Some((4, 5)));
        assert_eq!(view.caret(7), (0, 3));
    }

    #[test]
    fn tables_and_code_hide_their_syntax() {
        assert_eq!(shown("| a | b |\n|---|---|\n| 1 |  |", false)[1..4], ["│ a   │ b   │", "├─────┼─────┤", "│ 1   │     │"]);
        assert_eq!(shown("```sh\nls\n```", false), ["╭─ sh", "  ls", "╰─"]);
        assert_eq!(shown("[%header]\n|===\n|a |b\n\n|1 |2\n|===", true).len(), 5);
        assert_eq!(shown("|===\n2+|a\n|===", true), ["|===", "2+|a", "|==="]);
    }
}
