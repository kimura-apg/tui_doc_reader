//! Block editor: every block stays rendered except the one being typed in, which shows its source.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind},
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::doc::{DLine, layout};
use crate::{adoc, md};

const UNDO_LIMIT: usize = 200;

#[derive(Clone, PartialEq, Debug)]
pub struct Chunk {
    pub text: String,
    /// blank lines that followed this chunk in the file, kept verbatim
    gap: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Source {
    lead: Vec<String>,
    pub chunks: Vec<Chunk>,
    newline: &'static str,
    final_newline: bool,
}

fn fence_end(line: &str, adoc: bool) -> Option<String> {
    let t = line.trim();
    if t.starts_with("```") || t.starts_with("~~~") {
        let c = t.chars().next()?;
        return Some(t.chars().take_while(|&x| x == c).collect());
    }
    let delimiter = matches!(t, "--" | "|===" | "!===" | ",===" | ":===")
        || t.len() >= 4 && "-.=*_+/".chars().any(|c| t.chars().all(|x| x == c));
    (adoc && delimiter).then(|| t.to_string())
}

fn is_heading(line: &str, adoc: bool) -> bool {
    let mark = if adoc { '=' } else { '#' };
    let n = line.chars().take_while(|&c| c == mark).count();
    (1..=6).contains(&n) && line[n..].starts_with(' ')
}

impl Source {
    pub fn parse(src: &str, adoc: bool) -> Self {
        let newline = if src.contains("\r\n") { "\r\n" } else { "\n" };
        let final_newline = src.ends_with('\n');
        let mut lines: Vec<&str> = src.split('\n').collect();
        if final_newline {
            lines.pop();
        }
        if newline == "\r\n" {
            lines.iter_mut().for_each(|l| *l = l.strip_suffix('\r').unwrap_or(l));
        }
        let mut lead = vec![];
        let mut chunks: Vec<Chunk> = vec![];
        let mut current: Vec<&str> = vec![];
        let mut fence: Option<String> = None;
        let flush = |current: &mut Vec<&str>, chunks: &mut Vec<Chunk>| {
            if !current.is_empty() {
                chunks.push(Chunk { text: current.join("\n"), gap: vec![] });
                current.clear();
            }
        };
        for (i, &line) in lines.iter().enumerate() {
            if let Some(end) = &fence {
                current.push(line);
                let t = line.trim();
                let closed = t == end || (end.starts_with("``") || end.starts_with("~~")) && t.starts_with(end.as_str()) && t.chars().all(|c| end.starts_with(c));
                if closed {
                    fence = None;
                }
                continue;
            }
            if line.trim().is_empty() {
                flush(&mut current, &mut chunks);
                match chunks.last_mut() {
                    Some(c) => c.gap.push(line.to_string()),
                    None => lead.push(line.to_string()),
                }
                continue;
            }
            // markdown front matter may contain blank lines
            if let Some(end) = fence_end(line, adoc).or_else(|| (!adoc && i == 0 && line == "---").then(|| "---".into())) {
                current.push(line);
                fence = Some(end);
                continue;
            }
            if is_heading(line, adoc) {
                flush(&mut current, &mut chunks);
                current.push(line);
                flush(&mut current, &mut chunks);
                continue;
            }
            current.push(line);
        }
        flush(&mut current, &mut chunks);
        if chunks.is_empty() {
            chunks.push(Chunk { text: String::new(), gap: vec![] });
        }
        Source { lead, chunks, newline, final_newline }
    }

    pub fn serialize(&self) -> String {
        let mut lines: Vec<&str> = self.lead.iter().map(String::as_str).collect();
        for (i, c) in self.chunks.iter().enumerate() {
            // an untouched empty file or a freshly added, never typed block writes nothing
            if c.text.is_empty() && (i + 1 == self.chunks.len() || self.chunks.len() == 1) {
                continue;
            }
            lines.extend(c.text.split('\n'));
            lines.extend(c.gap.iter().map(String::as_str));
        }
        let mut out = lines.join(self.newline);
        if self.final_newline && !lines.is_empty() {
            out.push_str(self.newline);
        }
        out
    }

    /// Keeps a blank line after `i` so neighbouring blocks do not merge when reloaded.
    fn separate(&mut self, i: usize) {
        if i + 1 < self.chunks.len() && self.chunks[i].gap.is_empty() {
            self.chunks[i].gap.push(String::new());
        }
    }

    fn insert(&mut self, at: usize, text: String) {
        self.chunks.insert(at, Chunk { text, gap: vec![] });
        if at > 0 {
            self.separate(at - 1);
        }
        self.separate(at);
    }

    fn remove(&mut self, at: usize) {
        let removed = self.chunks.remove(at);
        if self.chunks.is_empty() {
            self.chunks.push(Chunk { text: String::new(), gap: vec![] });
        } else if at == self.chunks.len() {
            self.chunks[at - 1].gap = removed.gap;
        }
    }
}

/// Writes via a sibling temp file so a failed write cannot truncate the document.
fn write_atomically(path: &Path, content: &str) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.tdr-{}", std::process::id()));
    let result = std::fs::write(&temp, content)
        .and_then(|_| std::fs::metadata(path))
        .and_then(|m| std::fs::set_permissions(&temp, m.permissions()))
        .and_then(|_| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

struct Marker {
    /// text that opens the next item
    next: String,
    len: usize,
}

fn list_marker(line: &str, adoc: bool) -> Option<Marker> {
    let indent = line.len() - line.trim_start().len();
    let s = &line[indent..];
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let (mut len, mut next) = if s.starts_with("> ") {
        (2, "> ".to_string())
    } else if !adoc && digits > 0 && digits < 10 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") ")) {
        let n: u64 = s[..digits].parse().ok()?;
        (digits + 2, format!("{}{}", n + 1, &s[digits..digits + 2]))
    } else {
        let c = s.chars().next()?;
        if !matches!(c, '-' | '*' | '+') && !(adoc && c == '.') {
            return None;
        }
        let n = if adoc { s.chars().take_while(|&x| x == c).count() } else { 1 };
        if !s[n..].starts_with(' ') {
            return None;
        }
        (n + 1, s[..n + 1].to_string())
    };
    if ["[ ] ", "[x] ", "[X] "].iter().any(|b| s[len..].starts_with(b)) {
        len += 4;
        next.push_str("[ ] ");
    }
    Some(Marker { next: format!("{}{next}", &line[..indent]), len: indent + len })
}

fn toggle_box(line: &str) -> Option<String> {
    let at = ["[ ]", "[x]", "[X]"].iter().filter_map(|b| line.find(b)).min()?;
    list_marker(line, line.trim_start().starts_with("**")).filter(|m| at < m.len)?;
    let new = if &line[at..at + 3] == "[ ]" { "[x]" } else { "[ ]" };
    Some(format!("{}{new}{}", &line[..at], &line[at + 3..]))
}

fn is_table(text: &str) -> bool {
    text.lines().any(|l| l.trim() == "|===") || text.lines().next().is_some_and(|l| l.trim_start().starts_with('|'))
}

fn empty_row(row: &str) -> String {
    let cells = row.matches('|').count().saturating_sub(1).max(1);
    format!("|{}", "  |".repeat(cells))
}

/// Byte offset of the first character of every table cell in the block.
fn cell_starts(text: &str) -> Vec<usize> {
    let mut out = vec![];
    let mut at = 0;
    for line in text.split('\n') {
        let t = line.trim();
        let rule = !t.is_empty() && t.chars().all(|c| "|-: ".contains(c));
        if t != "|===" && !rule {
            let closed = t.ends_with('|') && t.starts_with('|') && t.len() > 1;
            for (i, _) in line.match_indices('|') {
                if closed && i + 1 == line.trim_end().len() {
                    continue;
                }
                let after = i + 1;
                out.push(at + after + usize::from(line[after..].starts_with(' ')));
            }
        }
        at += line.len() + 1;
    }
    out
}

const INSERTS: [(&str, &str, &str); 11] = [
    ("見出し 1", "# ", "= "),
    ("見出し 2", "## ", "== "),
    ("見出し 3", "### ", "=== "),
    ("箇条書き", "- ", "* "),
    ("番号付きリスト", "1. ", ". "),
    ("チェックリスト", "- [ ] ", "* [ ] "),
    ("引用", "> ", "[quote]\n____\n\n____"),
    ("コード", "```\n\n```", "[source]\n----\n\n----"),
    ("表", "| 列1 | 列2 |\n|---|---|\n|  |  |", "[%header]\n|===\n|列1 |列2\n\n| |\n|==="),
    ("区切り線", "---", "'''"),
    ("Mermaid", "```mermaid\nflowchart TD\n  A --> B\n```", "[mermaid]\n----\nflowchart TD\n  A --> B\n----"),
];

/// Where typing should start after inserting a template.
fn template_cursor(text: &str) -> usize {
    text.find("\n\n").map(|i| i + 1).or_else(|| text.find("  |").map(|i| i + 1)).unwrap_or(text.len())
}

pub enum Outcome {
    Stay,
    Help,
    Close,
    Quit,
}

#[derive(Default, PartialEq)]
enum Prompt {
    #[default]
    None,
    Insert(usize),
    Unsaved {
        quit: bool,
    },
}

type Snapshot = (Source, usize, Option<usize>);

pub struct Editor {
    path: PathBuf,
    adoc: bool,
    pub source: Source,
    saved: Source,
    disk: String,
    pub sel: usize,
    /// byte offset in the selected block while typing
    pub cursor: Option<usize>,
    pub scroll: usize,
    follow: bool,
    prompt: Prompt,
    pub status: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    typing: bool,
    overwrite: bool,
    cache: HashMap<String, Vec<DLine>>,
    width: usize,
    area: Rect,
    /// (block, rendered line within it) for every screen row of the last draw
    rows: Vec<(usize, usize)>,
}

impl Editor {
    pub fn open(path: &Path) -> Result<Self, String> {
        let disk = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let adoc = matches!(ext.as_str(), "adoc" | "asciidoc" | "asc");
        let source = Source::parse(&disk, adoc);
        Ok(Editor {
            path: path.to_path_buf(),
            adoc,
            saved: source.clone(),
            source,
            disk,
            sel: 0,
            cursor: None,
            scroll: 0,
            follow: true,
            prompt: Prompt::None,
            status: String::new(),
            undo: vec![],
            redo: vec![],
            typing: false,
            overwrite: false,
            cache: HashMap::new(),
            width: 80,
            area: Rect::default(),
            rows: vec![],
        })
    }

    pub fn dirty(&self) -> bool {
        self.source != self.saved
    }

    fn rendered(&mut self, i: usize) -> &[DLine] {
        let text = &self.source.chunks[i].text;
        if !self.cache.contains_key(text) {
            let base = self.path.parent().unwrap_or(Path::new("."));
            let doc = if self.adoc { adoc::parse(text, base) } else { md::parse(text) };
            let mut lines = layout(&doc, self.width, true);
            let blank = |l: &DLine| l.bg.is_none() && l.text().is_empty();
            while lines.last().is_some_and(blank) {
                lines.pop();
            }
            let lead = lines.iter().take_while(|l| blank(l)).count();
            lines.drain(..lead);
            self.cache.insert(text.clone(), lines);
        }
        &self.cache[&self.source.chunks[i].text]
    }

    /// Picks the block shown around `line` of the full view.
    pub fn select_line(&mut self, line: usize, width: usize) {
        self.width = width;
        let mut top = 0;
        for i in 0..self.source.chunks.len() {
            top += self.rendered(i).len() + 1;
            self.sel = i;
            if top > line {
                break;
            }
        }
        self.cursor = Some(self.source.chunks[self.sel].text.len());
    }

    pub fn view_line(&mut self) -> usize {
        (0..self.sel).map(|i| self.rendered(i).len() + 1).sum()
    }

    fn text(&self) -> &str {
        &self.source.chunks[self.sel].text
    }

    fn snapshot(&self) -> Snapshot {
        (self.source.clone(), self.sel, self.cursor)
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = false;
    }

    fn time_travel(&mut self, back: bool) {
        let now = self.snapshot();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((source, sel, cursor)) = from.pop() else { return };
        to.push(now);
        (self.source, self.sel, self.cursor) = (source, sel, cursor);
        self.typing = false;
    }

    pub fn insert_str(&mut self, s: &str) {
        let Some(at) = self.cursor else { return };
        self.source.chunks[self.sel].text.insert_str(at, s);
        self.cursor = Some(at + s.len());
    }

    pub fn paste(&mut self, s: &str) {
        if self.cursor.is_some() && self.prompt == Prompt::None {
            self.checkpoint();
            self.insert_str(&s.replace("\r\n", "\n").replace('\r', "\n"));
            self.follow = true;
        }
    }

    fn replace_range(&mut self, from: usize, to: usize, with: &str) {
        self.source.chunks[self.sel].text.replace_range(from..to, with);
        self.cursor = Some(from + with.len());
    }

    /// Byte range of the source line holding `at`.
    fn line_at(&self, at: usize) -> (usize, usize) {
        let text = self.text();
        let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
        (start, end)
    }

    fn new_block(&mut self, at: usize, text: String, cursor: usize) {
        self.source.insert(at, text);
        self.sel = at;
        self.cursor = Some(cursor);
    }

    fn in_fence(&self, at: usize) -> bool {
        let mut open: Option<String> = None;
        for line in self.text()[..at].split('\n') {
            match &open {
                Some(end) if line.trim() == end => open = None,
                Some(_) => {}
                None => open = fence_end(line, self.adoc).filter(|e| !e.ends_with("===") || e.len() > 4),
            }
        }
        open.is_some()
    }

    fn enter(&mut self) {
        let Some(at) = self.cursor else { return };
        self.checkpoint();
        let (start, end) = self.line_at(at);
        let line = self.text()[start..end].to_string();
        let indent = line.len() - line.trim_start().len();
        if self.in_fence(at) {
            let pad = format!("\n{}", &line[..indent.min(at - start)]);
            return self.insert_str(&pad);
        }
        if is_table(self.text()) {
            if at == self.text().len() && line.trim() == empty_row(&line) {
                // a second Enter on an empty last row leaves the table
                let cut = start.saturating_sub(1);
                self.source.chunks[self.sel].text.truncate(cut);
                return self.new_block(self.sel + 1, String::new(), 0);
            }
            if line.starts_with('|') && line.trim_end().ends_with('|') && line.trim() != "|===" {
                let row = format!("\n{}", empty_row(&line));
                self.cursor = Some(end);
                self.insert_str(&row);
                self.cursor = Some(end + 3.min(row.len()));
                return;
            }
            return self.insert_str("\n");
        }
        if let Some(m) = list_marker(&line, self.adoc).filter(|m| at - start >= m.len) {
            if line.len() == m.len {
                let cut = start.saturating_sub(1);
                let rest = self.text()[end..].trim_start_matches('\n').to_string();
                self.source.chunks[self.sel].text.truncate(cut);
                let here = if cut == 0 { self.sel } else { self.sel + 1 };
                if cut == 0 {
                    self.cursor = Some(0);
                    self.source.chunks[self.sel].text = rest;
                    return;
                }
                self.new_block(here, String::new(), 0);
                if !rest.is_empty() {
                    self.source.insert(here + 1, rest);
                }
                return;
            }
            let next = format!("\n{}", m.next);
            return self.insert_str(&next);
        }
        let tail = self.text()[at..].trim_start_matches('\n').to_string();
        let head = self.text()[..at].trim_end_matches('\n').to_string();
        if head.is_empty() && !tail.is_empty() {
            self.source.insert(self.sel, String::new());
            self.sel += 1;
            self.cursor = Some(0);
            return;
        }
        self.source.chunks[self.sel].text = head;
        self.new_block(self.sel + 1, tail, 0);
    }

    fn backspace(&mut self) {
        let Some(at) = self.cursor else { return };
        if let Some(c) = self.text()[..at].chars().next_back() {
            if !self.typing {
                self.checkpoint();
                self.typing = true;
            }
            return self.replace_range(at - c.len_utf8(), at, "");
        }
        if self.sel == 0 {
            if self.text().is_empty() && self.source.chunks.len() > 1 {
                self.checkpoint();
                self.source.remove(0);
            }
            return;
        }
        self.checkpoint();
        let text = self.text().to_string();
        let previous = &self.source.chunks[self.sel - 1].text;
        let sealed = previous.lines().last().is_some_and(|l| fence_end(l, self.adoc).is_some() || is_heading(l, self.adoc) && text.contains('\n'))
            || is_table(previous);
        let join = previous.len();
        if text.is_empty() {
            self.source.remove(self.sel);
        } else if !sealed {
            self.source.chunks[self.sel - 1].text.push_str(&text);
            self.source.chunks[self.sel - 1].gap = self.source.chunks[self.sel].gap.clone();
            self.source.chunks.remove(self.sel);
        }
        self.sel -= 1;
        self.cursor = Some(join);
    }

    fn delete(&mut self) {
        let Some(at) = self.cursor else { return };
        if let Some(c) = self.text()[at..].chars().next() {
            self.checkpoint();
            self.replace_range(at, at + c.len_utf8(), "");
        }
    }

    fn tab(&mut self, back: bool) {
        let Some(at) = self.cursor else { return };
        if is_table(self.text()) && !self.in_fence(at) {
            let cells = cell_starts(self.text());
            let next = if back { cells.iter().rev().find(|&&c| c < at) } else { cells.iter().find(|&&c| c > at) };
            if let Some(&c) = next {
                self.cursor = Some(c);
                return;
            }
            let markdown_row = self.text().lines().last().filter(|l| l.starts_with('|') && l.trim_end().ends_with('|')).map(empty_row);
            if let Some(row) = markdown_row.filter(|_| !back) {
                self.checkpoint();
                let end = self.text().len();
                self.cursor = Some(end);
                self.insert_str(&format!("\n{row}"));
                self.cursor = Some(end + 3);
            }
            return;
        }
        let (start, end) = self.line_at(at);
        let line = self.text()[start..end].to_string();
        let marker = list_marker(&line, self.adoc).filter(|m| !m.next.trim_start().starts_with('>'));
        self.checkpoint();
        let Some(marker) = marker else {
            return self.insert_str("    ");
        };
        let s = line.trim_start();
        // asciidoc nests by repeating the marker, markdown by indenting
        let (pos, add) = if self.adoc && !s.starts_with('-') {
            (line.len() - s.len(), s[..1].to_string())
        } else {
            let digits = s.bytes().take_while(u8::is_ascii_digit).count();
            (0, " ".repeat(if digits > 0 { digits + 2 } else { 2 }))
        };
        if !back {
            self.source.chunks[self.sel].text.insert_str(start + pos, &add);
            self.cursor = Some(at + add.len());
        } else if line[pos..].starts_with(&add) && (pos == 0 && line.starts_with(&add) || marker.next.trim_start().find(' ') > Some(1)) {
            self.source.chunks[self.sel].text.replace_range(start + pos..start + pos + add.len(), "");
            self.cursor = Some(at.saturating_sub(add.len()).max(start));
        }
    }

    fn toggle_line(&mut self, at: usize) -> bool {
        let (start, end) = self.line_at(at);
        let Some(new) = toggle_box(&self.text()[start..end]) else { return false };
        self.checkpoint();
        self.source.chunks[self.sel].text.replace_range(start..end, &new);
        true
    }

    fn vertical(&mut self, down: bool) {
        let Some(at) = self.cursor else { return };
        let (start, end) = self.line_at(at);
        let x = self.text()[start..at].width();
        let target = if down {
            (end < self.text().len()).then(|| self.line_at(end + 1))
        } else {
            (start > 0).then(|| self.line_at(start - 1))
        };
        let (start, end) = match target {
            Some(range) => range,
            None => {
                let next = if down { self.sel + 1 } else { self.sel.wrapping_sub(1) };
                if next >= self.source.chunks.len() {
                    return;
                }
                self.sel = next;
                let edge = if down { 0 } else { self.text().len() };
                self.line_at(edge)
            }
        };
        let mut used = 0;
        let offset = self.text()[start..end]
            .char_indices()
            .find(|(_, c)| {
                used += c.width().unwrap_or(0);
                used > x
            })
            .map_or(end - start, |(i, _)| i);
        self.cursor = Some(start + offset);
    }

    fn horizontal(&mut self, right: bool) {
        let Some(at) = self.cursor else { return };
        let step = if right { self.text()[at..].chars().next() } else { self.text()[..at].chars().next_back() };
        match step {
            Some(c) => self.cursor = Some(if right { at + c.len_utf8() } else { at - c.len_utf8() }),
            None if right && self.sel + 1 < self.source.chunks.len() => {
                self.sel += 1;
                self.cursor = Some(0);
            }
            None if !right && self.sel > 0 => {
                self.sel -= 1;
                self.cursor = Some(self.text().len());
            }
            None => {}
        }
    }

    /// True when keys are commands rather than text being typed.
    pub fn commandable(&self) -> bool {
        self.cursor.is_none() && self.prompt == Prompt::None
    }

    pub fn save(&mut self) -> bool {
        let now = std::fs::read_to_string(&self.path).unwrap_or_default();
        if now != self.disk && !self.overwrite {
            self.overwrite = true;
            self.status = "ファイルが外部で変更されています。上書きするにはもう一度保存してください".into();
            return false;
        }
        let content = self.source.serialize();
        match write_atomically(&self.path, &content) {
            Ok(()) => {
                self.disk = content;
                self.saved = self.source.clone();
                self.overwrite = false;
                self.status = "保存しました".into();
                true
            }
            Err(e) => {
                self.status = format!("保存できません: {e}");
                false
            }
        }
    }

    fn leave(&mut self, quit: bool) -> Outcome {
        if self.dirty() {
            self.prompt = Prompt::Unsaved { quit };
            return Outcome::Stay;
        }
        if quit { Outcome::Quit } else { Outcome::Close }
    }

    fn choose(&mut self, index: usize) {
        let (_, md_text, adoc_text) = INSERTS[index];
        let text = if self.adoc { adoc_text } else { md_text }.to_string();
        let cursor = template_cursor(&text);
        self.checkpoint();
        if self.text().is_empty() {
            self.source.chunks[self.sel].text = text;
            self.cursor = Some(cursor);
        } else {
            self.new_block(self.sel + 1, text, cursor);
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        self.follow = true;
        match self.prompt {
            Prompt::Insert(i) => {
                match k.code {
                    KeyCode::Down | KeyCode::Char('j') => self.prompt = Prompt::Insert((i + 1) % INSERTS.len()),
                    KeyCode::Up | KeyCode::Char('k') => self.prompt = Prompt::Insert((i + INSERTS.len() - 1) % INSERTS.len()),
                    KeyCode::Enter => {
                        self.prompt = Prompt::None;
                        self.choose(i);
                    }
                    KeyCode::Char('/') if self.cursor.is_some() => {
                        self.prompt = Prompt::None;
                        self.checkpoint();
                        self.insert_str("/");
                    }
                    KeyCode::Esc | KeyCode::Char('q') => self.prompt = Prompt::None,
                    _ => {}
                }
                return Outcome::Stay;
            }
            Prompt::Unsaved { quit } => {
                let done = match k.code {
                    KeyCode::Char('s') => self.save(),
                    KeyCode::Char('d') => true,
                    KeyCode::Esc => false,
                    _ => return Outcome::Stay,
                };
                self.prompt = Prompt::None;
                return match (done, quit) {
                    (false, _) => Outcome::Stay,
                    (true, true) => Outcome::Quit,
                    (true, false) => Outcome::Close,
                };
            }
            Prompt::None => {}
        }
        self.status.clear();
        if ctrl && k.code == KeyCode::Char('s') {
            self.save();
            return Outcome::Stay;
        }
        self.overwrite = false;
        if ctrl && k.code == KeyCode::Char('c') {
            return self.leave(true);
        }
        if ctrl && matches!(k.code, KeyCode::Char('z')) {
            self.time_travel(true);
            return Outcome::Stay;
        }
        if ctrl && matches!(k.code, KeyCode::Char('y' | 'r')) {
            self.time_travel(false);
            return Outcome::Stay;
        }
        if alt && matches!(k.code, KeyCode::Up | KeyCode::Down) {
            self.move_block(k.code == KeyCode::Down);
            return Outcome::Stay;
        }
        match self.cursor {
            Some(at) => self.typing_key(k, at, ctrl, alt),
            None => return self.block_key(k),
        }
        Outcome::Stay
    }

    fn move_block(&mut self, down: bool) {
        let other = if down { self.sel + 1 } else { self.sel.wrapping_sub(1) };
        if other >= self.source.chunks.len() {
            return;
        }
        self.checkpoint();
        let a = std::mem::take(&mut self.source.chunks[self.sel].text);
        let b = std::mem::replace(&mut self.source.chunks[other].text, a);
        self.source.chunks[self.sel].text = b;
        let low = self.sel.min(other);
        for i in low.saturating_sub(1)..=low + 1 {
            self.source.separate(i);
        }
        self.sel = other;
    }

    fn typing_key(&mut self, k: KeyEvent, at: usize, ctrl: bool, alt: bool) {
        match k.code {
            KeyCode::Esc => self.cursor = None,
            KeyCode::Char('t') if ctrl => {
                self.toggle_line(at);
                self.cursor = Some(at);
            }
            KeyCode::Char('a') if ctrl => self.cursor = Some(self.line_at(at).0),
            KeyCode::Char('e') if ctrl => self.cursor = Some(self.line_at(at).1),
            KeyCode::Home => self.cursor = Some(self.line_at(at).0),
            KeyCode::End => self.cursor = Some(self.line_at(at).1),
            KeyCode::Up => self.vertical(false),
            KeyCode::Down => self.vertical(true),
            KeyCode::Left => self.horizontal(false),
            KeyCode::Right => self.horizontal(true),
            KeyCode::Enter if alt => {
                self.checkpoint();
                self.insert_str("\n");
            }
            KeyCode::Enter => self.enter(),
            KeyCode::Backspace => return self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Tab => self.tab(false),
            KeyCode::BackTab => self.tab(true),
            KeyCode::Char('/') if self.text().is_empty() => self.prompt = Prompt::Insert(0),
            KeyCode::Char(c) if !ctrl => {
                if !self.typing || c == ' ' {
                    self.checkpoint();
                    self.typing = true;
                }
                let mut buf = [0; 4];
                return self.insert_str(c.encode_utf8(&mut buf));
            }
            _ => {}
        }
        self.typing = false;
    }

    fn block_key(&mut self, k: KeyEvent) -> Outcome {
        let last = self.source.chunks.len() - 1;
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => return self.leave(false),
            KeyCode::Char('?') => return Outcome::Help,
            KeyCode::Char('j') | KeyCode::Down => self.sel = (self.sel + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => self.sel = 0,
            KeyCode::Char('G') | KeyCode::End => self.sel = last,
            KeyCode::Char('J') => self.move_block(true),
            KeyCode::Char('K') => self.move_block(false),
            KeyCode::Enter | KeyCode::Char('i') => self.cursor = Some(self.text().len()),
            KeyCode::Char('o') => {
                self.checkpoint();
                self.new_block(self.sel + 1, String::new(), 0);
            }
            KeyCode::Char('O') => {
                self.checkpoint();
                self.new_block(self.sel, String::new(), 0);
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                self.checkpoint();
                self.source.remove(self.sel);
                self.sel = self.sel.min(self.source.chunks.len() - 1);
                self.status = "削除しました (u で元に戻す)".into();
            }
            KeyCode::Char('D') => {
                self.checkpoint();
                let copy = self.text().to_string();
                self.source.insert(self.sel + 1, copy);
                self.sel += 1;
            }
            KeyCode::Char('u') => self.time_travel(true),
            KeyCode::Char(' ') => {
                let mut at = 0;
                for line in self.text().to_string().split('\n') {
                    if self.toggle_line(at) {
                        break;
                    }
                    at += line.len() + 1;
                }
            }
            KeyCode::Char('/') => self.prompt = Prompt::Insert(0),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        match kind {
            MouseEventKind::ScrollDown => {
                self.scroll += 3;
                self.follow = false;
            }
            MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(3);
                self.follow = false;
            }
            MouseEventKind::Down(MouseButton::Left) if self.prompt == Prompt::None => {
                let Some(y) = row.checked_sub(self.area.y).map(usize::from) else { return };
                let Some(&(block, line)) = self.rows.get(y) else { return };
                self.follow = true;
                if self.cursor.is_some() && block == self.sel {
                    let (at, _) = self.locate(block, line, (col.saturating_sub(self.area.x + 2)) as usize);
                    self.cursor = Some(at);
                    return;
                }
                let box_index = {
                    let is_box = |l: &DLine| l.segs.iter().any(|s| s.text.starts_with(['☐', '☑']));
                    let lines = self.rendered(block);
                    lines.get(line).filter(|l| is_box(l)).map(|_| lines[..line].iter().filter(|l| is_box(l)).count())
                };
                self.sel = block;
                if let Some(mut n) = box_index {
                    self.cursor = None;
                    let mut at = 0;
                    for source_line in self.text().to_string().split('\n') {
                        if toggle_box(source_line).is_some() {
                            if n == 0 {
                                self.toggle_line(at);
                                break;
                            }
                            n -= 1;
                        }
                        at += source_line.len() + 1;
                    }
                    return;
                }
                self.cursor = Some(self.text().len());
            }
            _ => {}
        }
    }

    /// Source offset shown at (visual row, column) of a block being edited.
    fn locate(&self, block: usize, row: usize, x: usize) -> (usize, usize) {
        let text = &self.source.chunks[block].text;
        let wrapped = wrap_source(text, self.width);
        let &(start, end) = &wrapped[row.min(wrapped.len() - 1)];
        let mut used = 0;
        let at = text[start..end]
            .char_indices()
            .find(|(_, c)| {
                used += c.width().unwrap_or(0);
                used > x
            })
            .map_or(end, |(i, _)| start + i);
        (at, row)
    }

    pub fn status_line(&self) -> String {
        if let Prompt::Unsaved { .. } = self.prompt {
            return " 未保存の変更があります  s: 保存して閉じる  d: 破棄して閉じる  Esc: 戻る".into();
        }
        if !self.status.is_empty() {
            return format!(" {}", self.status);
        }
        let mark = if self.dirty() { " ●未保存" } else { "" };
        let keys = if self.cursor.is_some() {
            "[Esc]ブロック選択 [/]挿入(空行) [Ctrl+s]保存 [Ctrl+z]元に戻す"
        } else {
            "[Enter]編集 [o]追加 [/]挿入 [J/K]移動 [d]削除 [Esc]閉じる [?]ヘルプ"
        };
        format!(" 編集 {}/{}{mark}  {keys}", self.sel + 1, self.source.chunks.len())
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect) {
        self.area = area;
        let width = (area.width as usize).saturating_sub(3).max(10);
        if width != self.width {
            self.width = width;
            self.cache.clear();
        }
        let mut lines: Vec<Line> = vec![];
        let mut rows = vec![];
        let mut focus = (0, 0);
        let mut caret = None;
        for i in 0..self.source.chunks.len() {
            let selected = i == self.sel;
            let editing = self.cursor.filter(|_| selected);
            let bar = if !selected {
                Span::raw("  ")
            } else {
                Span::styled("▎ ", Style::default().fg(if editing.is_some() { Color::Yellow } else { Color::Cyan }))
            };
            let top = lines.len();
            let back = Style::default().bg(Color::Rgb(40, 44, 58));
            if let Some(at) = editing {
                let text = &self.source.chunks[i].text;
                for (row, (start, end)) in wrap_source(text, width).into_iter().enumerate() {
                    if caret.is_none() && at >= start && at <= end {
                        caret = Some((lines.len(), text[start..at].width()));
                    }
                    let shown = if text.is_empty() { Span::styled("入力するか / でブロックを挿入", crate::doc::dim()) } else { Span::raw(text[start..end].to_string()) };
                    lines.push(Line::from(vec![bar.clone(), shown]).style(back));
                    rows.push((i, row));
                }
            } else {
                let source = self.source.chunks[i].text.clone();
                let rendered = self.rendered(i);
                if rendered.is_empty() {
                    let raw = if source.is_empty() { "(空のブロック)".to_string() } else { source.replace('\n', " ") };
                    lines.push(Line::from(vec![bar.clone(), Span::styled(raw, crate::doc::dim())]));
                    rows.push((i, 0));
                }
                for (row, l) in rendered.iter().enumerate() {
                    let mut spans = vec![bar.clone()];
                    spans.extend(l.segs.iter().map(|s| {
                        let style = l.bg.map_or(s.style, |bg| s.style.bg(bg));
                        Span::styled(s.text.clone(), style)
                    }));
                    lines.push(Line::from(spans));
                    rows.push((i, row));
                }
            }
            if selected {
                focus = (top, lines.len());
            }
            lines.push(Line::default());
            rows.push((i, usize::MAX));
        }

        let height = area.height as usize;
        if self.follow {
            let (top, bottom) = caret.map_or(focus, |(y, _)| (y, y + 1));
            if top < self.scroll {
                self.scroll = top;
            } else if bottom > self.scroll + height {
                self.scroll = (bottom - height.min(bottom)).min(top);
            }
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(1));
        self.rows = rows.into_iter().skip(self.scroll).take(height).collect();
        let visible: Vec<Line> = lines.into_iter().skip(self.scroll).take(height).collect();
        f.render_widget(Paragraph::new(visible), area);

        if let Prompt::Insert(index) = self.prompt {
            let items: Vec<Line> = INSERTS
                .iter()
                .enumerate()
                .map(|(i, (name, ..))| {
                    let style = if i == index { Style::default().bg(Color::Rgb(70, 90, 140)) } else { Style::default() };
                    Line::styled(format!(" {name:<20}"), style)
                })
                .collect();
            let w = 30.min(area.width);
            let h = (INSERTS.len() as u16 + 2).min(area.height);
            let popup = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
            let skip = (index + 1).saturating_sub(h.saturating_sub(2) as usize) as u16;
            crate::doc::clear_popup(f, popup);
            f.render_widget(
                Paragraph::new(items).scroll((skip, 0)).block(Block::default().borders(Borders::ALL).title(" 挿入 ")),
                popup,
            );
        } else if let Some((y, x)) = caret
            && y >= self.scroll
            && y - self.scroll < height
        {
            // the terminal places the IME candidate window at this cursor
            f.set_cursor_position((area.x + 2 + x as u16, area.y + (y - self.scroll) as u16));
        }
    }
}

/// Byte ranges of the screen rows a block's source occupies.
fn wrap_source(text: &str, width: usize) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut base = 0;
    for line in text.split('\n') {
        let (mut start, mut used) = (0, 0);
        for (i, c) in line.char_indices() {
            let w = c.width().unwrap_or(0);
            if used + w > width {
                out.push((base + start, base + i));
                start = i;
                used = 0;
            }
            used += w;
        }
        out.push((base + start, base + line.len()));
        base += line.len() + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str, content: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tdr-editor-{}-{name}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        path
    }

    fn press(e: &mut Editor, code: KeyCode) {
        e.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(e: &mut Editor, s: &str) {
        for c in s.chars() {
            press(e, if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) });
        }
    }

    fn editing(name: &str, content: &str) -> Editor {
        let path = temp(name, content);
        let mut e = Editor::open(&path).unwrap();
        e.sel = e.source.chunks.len() - 1;
        e.cursor = Some(e.text().len());
        e
    }

    #[test]
    fn unchanged_documents_round_trip_byte_for_byte() {
        for (adoc, src) in [
            (false, "\n\n---\na: 1\n\nb: 2\n---\n# T\ntext\n  \n\n```\n\n# not a heading\n```\n\n- a\n- b\n"),
            (false, "a\r\n\r\nb"),
            (true, "= T\n:toc:\n\n|===\n|a\n\n|b\n|===\n\n----\n\nx\n----\n"),
            (false, ""),
            (false, "\n"),
        ] {
            assert_eq!(Source::parse(src, adoc).serialize(), src, "{src:?}");
        }
        let readme = include_str!("../README.md");
        assert_eq!(Source::parse(readme, false).serialize(), readme);
    }

    #[test]
    fn enter_continues_lists_and_leaves_them_when_empty() {
        let mut e = editing("list.md", "1. a\n");
        type_text(&mut e, "\nb\n\nafter");
        assert_eq!(e.source.serialize(), "1. a\n2. b\n\nafter\n");
        let mut e = editing("check.md", "- [x] a\n");
        type_text(&mut e, "\nb");
        assert_eq!(e.source.serialize(), "- [x] a\n- [ ] b\n");
    }

    #[test]
    fn enter_splits_paragraphs_and_backspace_joins_them() {
        let mut e = editing("split.md", "onetwo\n");
        e.cursor = Some(3);
        press(&mut e, KeyCode::Enter);
        assert_eq!(e.source.serialize(), "one\n\ntwo\n");
        press(&mut e, KeyCode::Backspace);
        assert_eq!(e.source.serialize(), "onetwo\n");
        e.time_travel(true);
        assert_eq!(e.source.serialize(), "one\n\ntwo\n");
    }

    #[test]
    fn tables_tab_between_cells_and_grow() {
        let mut e = editing("table.md", "| a | b |\n|---|---|\n| 1 | 2 |\n");
        e.cursor = Some(0);
        for want in ["a", "b", "1", "2"] {
            press(&mut e, KeyCode::Tab);
            assert!(e.text()[e.cursor.unwrap()..].starts_with(want), "{want}");
        }
        press(&mut e, KeyCode::Tab);
        type_text(&mut e, "3");
        assert!(e.source.serialize().ends_with("| 1 | 2 |\n| 3 |  |\n"), "{}", e.source.serialize());
    }

    #[test]
    fn code_keeps_newlines_and_slash_inserts_templates() {
        let mut e = editing("code.md", "x\n");
        type_text(&mut e, "\n/");
        for _ in 0..7 {
            press(&mut e, KeyCode::Down);
        }
        press(&mut e, KeyCode::Enter);
        type_text(&mut e, "a\n\nb");
        assert_eq!(e.source.serialize(), "x\n\n```\na\n\nb\n```\n");
    }

    #[test]
    fn save_keeps_external_changes_until_confirmed() {
        let mut e = editing("save.md", "a\n");
        type_text(&mut e, "b");
        std::fs::write(&e.path, "other\n").unwrap();
        assert!(!e.save());
        assert_eq!(std::fs::read_to_string(&e.path).unwrap(), "other\n");
        assert!(e.save());
        assert_eq!(std::fs::read_to_string(&e.path).unwrap(), "ab\n");
        std::fs::remove_file(&e.path).unwrap();
    }
}
