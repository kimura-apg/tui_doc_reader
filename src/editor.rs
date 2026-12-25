//! Block editor: the block being typed in keeps its rendered look, with markup hidden.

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

use crate::doc::{DLine, image_span, layout};
use crate::heading::{self, Image};
use crate::rich::{Kind, View, project};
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
        // an empty file gains a final newline once something is typed
        let final_newline = src.is_empty() || src.ends_with('\n');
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

/// Renumbers ordered items around `row`, counting each nesting level on its own.
fn renumber(lines: &mut [String], row: usize) {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let is_item = |l: &str| list_marker(l, false).is_some();
    // indented lines continue the item above them
    let inside = |l: &str| is_item(l) || l.starts_with(' ');
    let first = lines[..row].iter().rposition(|l| !inside(l)).map_or(0, |i| i + 1);
    // (indent, next number)
    let mut levels: Vec<(usize, u64)> = vec![];
    for line in lines[first..].iter_mut().take_while(|l| inside(l)) {
        if !is_item(line) {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        while levels.last().is_some_and(|l| l.0 > indent) {
            levels.pop();
        }
        let body = &line[indent..];
        let n = digits(body);
        if n == 0 {
            if levels.last().is_some_and(|l| l.0 == indent) {
                levels.pop();
            }
            continue;
        }
        let number = match levels.last_mut().filter(|l| l.0 == indent) {
            Some(level) => {
                level.1 += 1;
                level.1 - 1
            }
            None => {
                let start = if levels.is_empty() { body[..n].parse().unwrap_or(1) } else { 1 };
                levels.push((indent, start + 1));
                start
            }
        };
        *line = format!("{}{number}{}", &line[..indent], &body[n..]);
    }
}

/// Markup that renders an otherwise empty block.
pub(crate) fn placeholder(adoc: bool) -> &'static str {
    if adoc { "{nbsp}" } else { "&nbsp;" }
}

/// Bytes of the hard line break ending `line`, if it has one.
pub(crate) fn break_len(line: &str, adoc: bool) -> usize {
    if adoc {
        return if line.ends_with(" +") { 2 } else { 0 };
    }
    (line.len() - line.trim_end_matches('\\').len()) % 2
}

/// Newline offsets the renderer would join into one line.
fn soft_breaks(text: &str, adoc: bool) -> Vec<usize> {
    if !adoc {
        use pulldown_cmark::{Event, Tag, TagEnd};
        let mut heading = false;
        let mut out = vec![];
        for (event, range) in pulldown_cmark::Parser::new_ext(text, crate::md::options()).into_offset_iter() {
            match event {
                Event::Start(Tag::Heading { .. }) => heading = true,
                Event::End(TagEnd::Heading(_)) => heading = false,
                Event::SoftBreak if !heading => {
                    if let Some(at) = text[range.start..].find('\n') {
                        out.push(range.start + at);
                    }
                }
                _ => {}
            }
        }
        return out;
    }
    // a paragraph line: nothing that opens a block, an attribute or a directive
    let plain = |l: &str| {
        let t = l.trim_start();
        !t.is_empty() && !t.starts_with(['[', '=', ':', '|', '.', '/', '<', '+']) && !t.contains("::") && list_marker(l, true).is_none() && fence_end(l, true).is_none()
    };
    let mut verbatim: Option<String> = None;
    let mut out = vec![];
    let mut at = 0;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let end = at + line.len();
        at = end + 1;
        let t = line.trim();
        if let Some(close) = &verbatim {
            if t == close {
                verbatim = None;
            }
            continue;
        }
        if let Some(fence) = fence_end(line, true).filter(|f| f.starts_with(['-', '.', '+', '/', '`', '|'])) {
            verbatim = Some(fence);
            continue;
        }
        let opens = plain(line) || list_marker(line, true).is_some();
        if opens && break_len(line, true) == 0 && lines.peek().is_some_and(|next| plain(next)) {
            out.push(end);
        }
    }
    out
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

pub(crate) struct Marker {
    /// text that opens the next item
    next: String,
    pub(crate) len: usize,
}

pub(crate) fn list_marker(line: &str, adoc: bool) -> Option<Marker> {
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cmd {
    /// turns the current line into a prefixed one
    Line(&'static str, &'static str),
    Block(&'static str, &'static str),
    Table,
    Link,
}

/// (name typed after `/`, label, action)
const COMMANDS: [(&str, &str, Cmd); 14] = [
    ("h1", "見出し 1", Cmd::Line("# ", "= ")),
    ("h2", "見出し 2", Cmd::Line("## ", "== ")),
    ("h3", "見出し 3", Cmd::Line("### ", "=== ")),
    ("text", "本文", Cmd::Line("", "")),
    ("bullet", "箇条書き", Cmd::Line("- ", "* ")),
    ("number", "番号付きリスト", Cmd::Line("1. ", ". ")),
    ("todo", "チェックリスト", Cmd::Line("- [ ] ", "* [ ] ")),
    ("quote", "引用", Cmd::Block("> ", "[quote]\n____\n\n____")),
    ("table", "表", Cmd::Table),
    ("link", "リンク", Cmd::Link),
    ("code", "コード", Cmd::Block("```\n\n```", "[source]\n----\n\n----")),
    ("divider", "区切り線", Cmd::Block("---", "'''")),
    ("mermaid", "Mermaid", Cmd::Block("```mermaid\nflowchart TD\n  A --> B\n```", "[mermaid]\n----\nflowchart TD\n  A --> B\n----")),
    ("note", "注記", Cmd::Block("> **Note:** ", "NOTE: ")),
];

fn matching(query: &str) -> Vec<usize> {
    let q = query.to_lowercase();
    let hit = |i: &usize| COMMANDS[*i].0.starts_with(&q) || COMMANDS[*i].1.to_lowercase().contains(&q);
    (0..COMMANDS.len()).filter(hit).collect()
}

fn table_template(adoc: bool, cols: usize, rows: usize) -> String {
    let head: Vec<String> = (1..=cols).map(|i| format!("列{i}")).collect();
    if adoc {
        let row = format!("\n{}", vec!["|"; cols].join(" "));
        format!("[%header]\n|===\n|{}\n{}\n|===", head.join(" |"), row.repeat(rows))
    } else {
        let row = format!("\n|{}", "  |".repeat(cols));
        format!("| {} |\n|{}{}", head.join(" | "), "---|".repeat(cols), row.repeat(rows))
    }
}

struct Large {
    /// view rows the image replaces
    rows: std::ops::Range<usize>,
    image: Image,
    caret: Option<usize>,
    /// display width of the text at normal size
    width: usize,
}

pub enum Outcome {
    Stay,
    Leave,
}

#[derive(PartialEq, Clone, Copy)]
enum FormKind {
    Table,
    Link,
}

#[derive(PartialEq)]
struct Form {
    kind: FormKind,
    fields: [(&'static str, String); 2],
    focus: usize,
    /// source range the result replaces
    range: (usize, usize),
}

#[derive(Default, PartialEq)]
enum Prompt {
    #[default]
    None,
    Slash {
        query: String,
        selected: usize,
    },
    Form(Form),
}

type Snapshot = (Source, usize, usize);

pub struct Editor {
    pub path: PathBuf,
    adoc: bool,
    pub source: Source,
    saved: Source,
    entered: Source,
    disk: String,
    pub sel: usize,
    /// byte offset in the selected block
    pub cursor: usize,
    pub numbers: bool,
    /// line count of the last draw, which sizes the number column
    pub total: usize,
    pub scroll: usize,
    follow: bool,
    prompt: Prompt,
    pub status: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    typing: bool,
    overwrite: bool,
    cache: HashMap<String, Vec<DLine>>,
    /// block whose source is shown verbatim
    raw: Option<usize>,
    width: usize,
    area: Rect,
    /// list area of the `/` menu or form in the last draw, and its first shown item
    menu: (Rect, usize),
    /// (view row, text width, image width) of the large heading being typed
    zoom: Option<(usize, usize, usize)>,
    /// columns the edited block is scrolled sideways
    shift: usize,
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
            entered: source.clone(),
            source,
            disk,
            sel: 0,
            cursor: 0,
            numbers: true,
            total: 0,
            scroll: 0,
            follow: true,
            prompt: Prompt::None,
            status: String::new(),
            undo: vec![],
            redo: vec![],
            typing: false,
            overwrite: false,
            cache: HashMap::new(),
            raw: None,
            width: 80,
            area: Rect::default(),
            menu: (Rect::default(), 0),
            zoom: None,
            shift: 0,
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

    /// Puts the cursor at the end of the text shown on `line` of the full view.
    pub fn select_line(&mut self, line: usize, width: usize) {
        self.width = width;
        let (mut top, mut row) = (0, 0);
        for i in 0..self.source.chunks.len() {
            let len = self.rendered(i).len() + 1;
            (self.sel, row) = (i, line.saturating_sub(top));
            top += len;
            if top > line {
                break;
            }
        }
        let view = self.view();
        let row = row.min(view.rows.len().saturating_sub(1));
        self.cursor = view.offset_at(row, usize::MAX).unwrap_or(self.text().len());
        self.snap();
        self.follow = true;
    }

    pub fn view_line(&mut self) -> usize {
        let above: usize = (0..self.sel).map(|i| self.rendered(i).len() + 1).sum();
        above + self.view().caret(self.cursor).0
    }

    /// Remembers the buffer as INSERT starts.
    pub fn begin(&mut self) {
        self.entered = self.source.clone();
    }

    /// Spells out line breaks and blank blocks that INSERT shows but the renderer would drop.
    /// Does nothing unless this INSERT changed something.
    pub fn format(&mut self) {
        if self.source == self.entered {
            return;
        }
        let before = self.snapshot();
        let adoc = self.adoc;
        let filled = self.source.chunks.iter().rposition(|c| !c.text.is_empty()).unwrap_or(0);
        for (i, chunk) in self.source.chunks.iter_mut().enumerate() {
            if chunk.text.is_empty() {
                if i < filled {
                    chunk.text = placeholder(adoc).into();
                }
                continue;
            }
            // YAML front matter parses as markdown but must stay as written
            if !adoc && i == 0 && chunk.text.starts_with("---\n") {
                continue;
            }
            for at in soft_breaks(&chunk.text, adoc).into_iter().rev() {
                let mark = if adoc { " +" } else { "\\" };
                chunk.text.insert_str(at, mark);
                if i == self.sel && at < self.cursor {
                    self.cursor += mark.len();
                }
            }
        }
        if self.source != before.0 {
            self.undo.push(before);
            self.redo.clear();
            self.typing = false;
        }
    }

    /// Empties a placeholder block before it is typed into.
    fn unfill(&mut self) {
        if self.text() == placeholder(self.adoc) {
            self.source.chunks[self.sel].text.clear();
            self.cursor = 0;
        }
    }

    /// Removes a hard break right after `at`, so splitting there leaves no stray marker.
    fn drop_break(&mut self, at: usize) {
        let line = self.text()[at..].split('\n').next().unwrap_or("");
        let len = break_len(line, self.adoc);
        if len > 0 && len == line.len() && at + len < self.text().len() {
            self.source.chunks[self.sel].text.replace_range(at..at + len, "");
        }
    }

    /// Replaces the whole buffer as one undoable change.
    pub fn set_text(&mut self, text: &str) {
        self.checkpoint();
        self.source = Source::parse(text, self.adoc);
        self.sel = self.sel.min(self.source.chunks.len() - 1);
        self.cursor = 0;
    }

    pub fn undo(&mut self, back: bool) {
        self.time_travel(back);
        self.sel = self.sel.min(self.source.chunks.len() - 1);
    }

    /// Puts the cursor on line `line` of the file, at the end or after any list marker.
    pub fn goto_source(&mut self, line: usize, end: bool) -> bool {
        let mut top = self.source.lead.len();
        for (i, chunk) in self.source.chunks.iter().enumerate() {
            let len = chunk.text.split('\n').count();
            if line >= top && line < top + len {
                self.sel = i;
                let start: usize = chunk.text.split('\n').take(line - top).map(|l| l.len() + 1).sum();
                let text = chunk.text.split('\n').nth(line - top).unwrap_or("");
                let marker = list_marker(text, self.adoc).map_or_else(
                    || {
                        let hashes = text.len() - text.trim_start_matches(['#', '=']).len();
                        if hashes > 0 && text[hashes..].starts_with(' ') { hashes + 1 } else { 0 }
                    },
                    |m| m.len,
                );
                self.cursor = start + if end { text.len() } else { marker.min(text.len()) };
                self.snap();
                self.follow = true;
                return true;
            }
            top += len + chunk.gap.len();
        }
        false
    }

    /// Zero-based file line holding the cursor.
    pub fn source_line(&self) -> usize {
        let above: usize = self.source.chunks[..self.sel].iter().map(|c| c.text.split('\n').count() + c.gap.len()).sum();
        self.source.lead.len() + above + self.text()[..self.cursor].matches('\n').count()
    }

    /// Presses Enter at the cursor: the next list item, table row or block.
    pub fn open_below(&mut self) {
        self.enter();
    }

    pub fn open_above(&mut self) {
        let (start, end) = self.line_at(self.cursor);
        let line = self.text()[start..end].to_string();
        self.checkpoint();
        if let Some(marker) = list_marker(&line, self.adoc) {
            let indent = line.len() - line.trim_start().len();
            let next = if line[indent..].starts_with(|c: char| c.is_ascii_digit()) { &line[..marker.len] } else { &marker.next };
            let prefix = next.replace("[x]", "[ ]");
            self.source.chunks[self.sel].text.insert_str(start, &format!("{prefix}\n"));
            self.cursor = start + prefix.len();
            self.renumber_here();
        } else if start == 0 {
            self.new_block(self.sel, String::new(), 0);
        } else {
            self.source.chunks[self.sel].text.insert_str(start, "\n");
            self.cursor = start;
        }
    }

    /// Empties the cursor line, keeping its list or heading marker.
    pub fn clear_line(&mut self) {
        let (_, end) = self.line_at(self.cursor);
        self.checkpoint();
        self.source.chunks[self.sel].text.replace_range(self.cursor..end, "");
    }

    /// Forgets rendered blocks after a display setting changed.
    pub fn invalidate(&mut self) {
        self.cache.clear();
    }

    pub fn idle(&self) -> bool {
        self.prompt == Prompt::None
    }

    /// True when the file no longer holds what this buffer was read from or saved as.
    pub fn stale(&self) -> bool {
        std::fs::read_to_string(&self.path).is_ok_and(|now| now != self.disk)
    }

    fn text(&self) -> &str {
        &self.source.chunks[self.sel].text
    }

    fn view(&self) -> View {
        project(self.text(), self.adoc, self.width, self.raw == Some(self.sel))
    }

    /// Moves the cursor out of hidden fences and delimiters.
    fn snap(&mut self) {
        let at = self.cursor.min(self.text().len());
        self.cursor = self.view().snap(at);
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
        self.unfill();
        self.source.chunks[self.sel].text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn paste(&mut self, s: &str) {
        if let Prompt::Form(form) = &mut self.prompt {
            form.fields[form.focus].1.push_str(s.trim());
        } else if self.prompt == Prompt::None {
            self.checkpoint();
            self.insert_str(&s.replace("\r\n", "\n").replace('\r', "\n"));
            self.follow = true;
        }
    }

    fn replace_range(&mut self, from: usize, to: usize, with: &str) {
        self.source.chunks[self.sel].text.replace_range(from..to, with);
        self.cursor = from + with.len();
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
        self.cursor = cursor;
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

    /// Adds an empty row below the current one, or leaves the table from an empty last row.
    fn table_enter(&mut self, at: usize) {
        let (start, end) = self.line_at(at);
        let line = self.text()[start..end].trim_end().to_string();
        let blank = line.chars().all(|c| c == '|' || c.is_whitespace());
        let cols = self.view().rows.iter().map(|r| r.regions.len()).max().unwrap_or(1);
        let last = self.text()[end..].lines().all(|l| l.is_empty() || l == "|===");
        if blank && last {
            let rest = self.text()[end..].to_string();
            self.source.chunks[self.sel].text.truncate(start.saturating_sub(1));
            self.source.chunks[self.sel].text.push_str(&rest);
            return self.new_block(self.sel + 1, String::new(), 0);
        }
        let row = if self.adoc { vec!["|"; cols].join(" ") + " " } else { format!("|{}", "  |".repeat(cols)) };
        // a markdown header must stay directly above its separator
        let mut after = end;
        if !self.adoc && self.text()[..start].trim().is_empty() {
            after = self.text()[end + 1..].find('\n').map_or(self.text().len(), |i| end + 1 + i);
        }
        self.source.chunks[self.sel].text.insert_str(after, &format!("\n{row}"));
        let first = self.view().regions().find(|(_, r, _)| r.from > after).map(|(_, r, _)| r.from);
        self.cursor = first.unwrap_or(after + 1);
    }

    fn enter(&mut self) {
        let mut at = self.cursor;
        self.checkpoint();
        let view = self.view();
        let here = view.region(at).and_then(|i| view.nth(i));
        match here.map(|(_, _, k)| k) {
            Some(Kind::Table) => return self.table_enter(at),
            Some(Kind::Raw) => return self.insert_str("\n"),
            _ => {}
        }
        // splitting inside bold, code or a link must not leave half a marker on either side
        if let Some(m) = view.marks.iter().find(|m| at >= m.inner && at <= m.close) {
            if m.url.is_some() || at == m.close {
                at = m.end;
            } else if at == m.inner {
                at = m.open;
            } else {
                let closer = self.text()[m.close..m.end].to_string();
                let opener = self.text()[m.open..m.inner].to_string();
                self.source.chunks[self.sel].text.insert_str(at, &format!("{closer}{opener}"));
                at += closer.len();
            }
            self.cursor = at;
        }
        self.drop_break(at);
        let (start, end) = self.line_at(at);
        let line = self.text()[start..end].to_string();
        let fence = line.trim();
        let opening = !self.in_fence(start) && at == end && self.text()[end..].is_empty();
        if opening && (!self.adoc && fence.starts_with("```") || self.adoc && fence == "----") {
            let close = if self.adoc { fence.to_string() } else { "```".to_string() };
            self.insert_str(&format!("\n\n{close}"));
            self.cursor = at + 1;
            return;
        }
        let (start, end) = self.line_at(at);
        let line = self.text()[start..end].to_string();
        let indent = line.len() - line.trim_start().len();
        if self.in_fence(at) {
            let pad = format!("\n{}", &line[..indent.min(at - start)]);
            return self.insert_str(&pad);
        }
        if let Some(m) = list_marker(&line, self.adoc).filter(|m| at - start >= m.len) {
            if line.len() == m.len {
                let nested = indent > 0 || self.adoc && (line.starts_with("**") || line.starts_with(".."));
                if nested {
                    return self.nest(at, false);
                }
                let cut = start.saturating_sub(1);
                let rest = self.text()[end..].trim_start_matches('\n').to_string();
                self.source.chunks[self.sel].text.truncate(cut);
                let here = if cut == 0 { self.sel } else { self.sel + 1 };
                if cut == 0 {
                    self.cursor = 0;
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
            self.insert_str(&next);
            return self.renumber_here();
        }
        let tail = self.text()[at..].trim_start_matches('\n').to_string();
        let head = self.text()[..at].trim_end_matches('\n').to_string();
        if head.is_empty() && !tail.is_empty() {
            self.source.insert(self.sel, String::new());
            self.sel += 1;
            self.cursor = 0;
            return;
        }
        self.source.chunks[self.sel].text = head;
        self.new_block(self.sel + 1, tail, 0);
    }

    /// Removes one shown character, together with the markup left empty by it.
    fn erase(&mut self, view: &View, mut from: usize, mut to: usize) {
        while let Some(m) = view.marks.iter().find(|m| m.inner == from && m.close == to) {
            (from, to) = (m.open, m.end);
        }
        self.replace_range(from, to, "");
    }

    fn backspace(&mut self) {
        self.unfill();
        let at = self.cursor;
        let view = self.view();
        if let Some((from, to)) = view.before(at) {
            if !self.typing {
                self.checkpoint();
                self.typing = true;
            }
            return self.erase(&view, from, to);
        }
        let Some(index) = view.region(at) else { return };
        let Some((_, region, kind)) = view.nth(index) else { return };
        let previous = index.checked_sub(1).and_then(|i| view.nth(i));
        let (start, end) = self.line_at(region.from);
        match (kind, previous) {
            (Kind::Table, _) => self.cursor = previous.map_or(at, |(_, p, _)| p.to),
            (Kind::Raw, _) if at > 0 => {
                self.checkpoint();
                let from = at - self.text()[..at].chars().next_back().map_or(0, char::len_utf8);
                self.replace_range(from, at, "");
            }
            // a heading, list or quote marker goes first, leaving plain text
            (Kind::Text, _) if region.from > start && self.text()[start..region.from].trim() != "" => {
                self.checkpoint();
                self.replace_range(start, region.from, "");
            }
            (Kind::Text | Kind::Code, Some((_, p, k))) if k == kind && self.text()[p.to..start].trim_matches('\n').is_empty() => {
                self.checkpoint();
                self.replace_range(p.to, region.from, "");
            }
            (Kind::Code, _) if previous.is_none() && self.text().lines().count() <= 3 && region.from == end => {
                self.checkpoint();
                self.source.chunks[self.sel].text.clear();
                self.cursor = 0;
            }
            (_, Some((_, p, _))) => self.cursor = p.to,
            _ => self.join_previous(),
        }
    }

    fn join_previous(&mut self) {
        if self.sel == 0 {
            if self.text().is_empty() && self.source.chunks.len() > 1 {
                self.checkpoint();
                self.source.remove(0);
                self.cursor = 0;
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
        self.cursor = join;
    }

    fn delete(&mut self) {
        let at = self.cursor;
        let view = self.view();
        if let Some((from, to)) = view.after(at) {
            self.checkpoint();
            self.erase(&view, from, to);
        }
    }

    fn tab(&mut self, back: bool) {
        let at = self.cursor;
        let view = self.view();
        if view.region(at).and_then(|i| view.nth(i)).is_some_and(|(_, _, k)| k == Kind::Table) {
            let cells: Vec<usize> = view.regions().filter(|r| r.2 == Kind::Table).map(|r| r.1.from).collect();
            let next = if back { cells.iter().rev().find(|&&c| c < at) } else { cells.iter().find(|&&c| c > at) };
            match next {
                Some(&c) => self.cursor = c,
                None if !back => {
                    self.checkpoint();
                    let body = self.text().trim_end_matches("\n|===").len();
                    let cols = view.rows.iter().map(|r| r.regions.len()).max().unwrap_or(1);
                    let row = if self.adoc { vec!["|"; cols].join(" ") + " " } else { format!("|{}", "  |".repeat(cols)) };
                    self.source.chunks[self.sel].text.insert_str(body, &format!("\n{row}"));
                    self.cursor = self.view().regions().find(|(_, r, _)| r.from > body).map_or(body, |(_, r, _)| r.from);
                }
                None => {}
            }
            return;
        }
        let (start, end) = self.line_at(at);
        let line = &self.text()[start..end];
        if list_marker(line, self.adoc).is_some_and(|m| !m.next.trim_start().starts_with('>')) {
            let first = !self.text()[..start].split('\n').any(|l| list_marker(l, self.adoc).is_some());
            if back || !first {
                return self.nest(at, !back);
            }
            return self.nest_across_blocks();
        }
        if !back {
            self.checkpoint();
            self.insert_str("    ");
        }
    }

    fn toggle_line(&mut self, at: usize) -> bool {
        let (start, end) = self.line_at(at);
        let Some(new) = toggle_box(&self.text()[start..end]) else { return false };
        self.checkpoint();
        self.source.chunks[self.sel].text.replace_range(start..end, &new);
        true
    }

    /// Enters the neighbouring block from its top or bottom edge.
    fn cross(&mut self, down: bool, x: Option<usize>) {
        let next = if down { self.sel + 1 } else { self.sel.wrapping_sub(1) };
        if next >= self.source.chunks.len() {
            return;
        }
        self.sel = next;
        let view = self.view();
        let regions: Vec<_> = view.regions().collect();
        let Some(&(row, region, _)) = (if down { regions.first() } else { regions.last() }) else { return };
        let edge = if down { region.from } else { region.to };
        self.cursor = x.and_then(|x| view.offset_at(row, x)).unwrap_or(edge);
    }

    fn vertical(&mut self, down: bool) {
        let at = self.cursor;
        let view = self.view();
        let (row, x) = view.caret(at);
        let target = view.regions().map(|r| r.0).filter(|&y| if down { y > row } else { y < row });
        let target = if down { target.min() } else { target.max() };
        match target {
            Some(y) => self.cursor = view.offset_at(y, x).unwrap_or(at),
            None => self.cross(down, Some(x)),
        }
    }

    fn horizontal(&mut self, right: bool) {
        let at = self.cursor;
        let view = self.view();
        let step = if right { view.after(at).map(|c| c.1) } else { view.before(at).map(|c| c.0) };
        if let Some(to) = step {
            self.cursor = to;
            return;
        }
        let Some(index) = view.region(at) else { return };
        let next = if right { view.nth(index + 1) } else { index.checked_sub(1).and_then(|i| view.nth(i)) };
        match next {
            Some((_, r, _)) => self.cursor = if right { r.from } else { r.to },
            None => self.cross(right, None),
        }
    }

    fn line_edge(&mut self, end: bool) {
        let at = self.cursor;
        let view = self.view();
        if let Some((_, r, _)) = view.region(at).and_then(|i| view.nth(i)) {
            self.cursor = if end { r.to } else { r.from };
        }
    }

    pub fn save(&mut self) -> bool {
        self.format();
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

    /// Adds `text` as its own block, or fills the current one when it is empty.
    fn insert_block(&mut self, text: String, cursor: usize) {
        if self.text().is_empty() {
            self.source.chunks[self.sel].text = text;
            self.cursor = cursor;
        } else {
            self.new_block(self.sel + 1, text, cursor);
        }
        self.snap();
    }

    fn run_command(&mut self, cmd: Cmd) {
        self.unfill();
        let at = self.cursor;
        match cmd {
            Cmd::Line(md_prefix, adoc_prefix) => {
                self.checkpoint();
                let prefix = if self.adoc { adoc_prefix } else { md_prefix };
                let (start, end) = self.line_at(at);
                let line = &self.text()[start..end];
                let mark = if self.adoc { '=' } else { '#' };
                let level = line.chars().take_while(|&c| c == mark).count();
                let old = if level > 0 && line[level..].starts_with(' ') {
                    level + 1
                } else {
                    list_marker(line, self.adoc).map_or(0, |m| m.len)
                };
                self.source.chunks[self.sel].text.replace_range(start..start + old, prefix);
                self.cursor = at.saturating_sub(old).max(start) + prefix.len();
            }
            Cmd::Block(md_text, adoc_text) => {
                self.checkpoint();
                let text = if self.adoc { adoc_text } else { md_text }.to_string();
                let cursor = text.find("\n\n").map_or(text.len(), |i| i + 1);
                self.insert_block(text, cursor);
            }
            Cmd::Table => {
                self.prompt = Prompt::Form(Form { kind: FormKind::Table, fields: [("列数", "3".into()), ("行数", "2".into())], focus: 0, range: (at, at) });
            }
            Cmd::Link => self.link_form(at),
        }
    }

    /// Opens the link fields, prefilled when the cursor is on a link.
    fn link_form(&mut self, at: usize) {
        let view = self.view();
        let found = view.marks.iter().find(|m| m.url.is_some() && at >= m.open && at <= m.end);
        let (range, label, url) = match found {
            Some(m) => ((m.open, m.end), self.text()[m.inner..m.close].to_string(), m.url.clone().unwrap_or_default()),
            None => ((at, at), String::new(), String::new()),
        };
        self.prompt = Prompt::Form(Form { kind: FormKind::Link, fields: [("表示文字", label), ("URL", url)], focus: 0, range });
    }

    fn submit(&mut self, form: Form) {
        let [(_, first), (_, second)] = form.fields;
        self.checkpoint();
        match form.kind {
            FormKind::Table => {
                let number = |s: &str, most: usize| s.trim().parse::<usize>().unwrap_or(1).clamp(1, most);
                let text = table_template(self.adoc, number(&first, 12), number(&second, 100));
                self.insert_block(text, 0);
                // the first header cell
                self.cursor = self.view().regions().next().map_or(0, |(_, r, _)| r.to);
            }
            FormKind::Link => {
                let url = second.trim().replace(' ', "%20");
                if url.is_empty() {
                    return;
                }
                let label = if first.is_empty() { url.clone() } else { first };
                let text = if !self.adoc {
                    format!("[{label}]({url})")
                } else if url.starts_with('#') {
                    format!("<<{},{label}>>", &url[1..])
                } else if url.contains("://") {
                    format!("{url}[{label}]")
                } else {
                    format!("link:{url}[{label}]")
                };
                let (from, to) = form.range;
                self.replace_range(from, to, &text);
            }
        }
    }

    /// Closes the `/` menu, keeping what was typed as text.
    fn keep_literal(&mut self, text: &str) {
        self.checkpoint();
        self.insert_str(text);
    }

    fn menu_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        let (area, skip) = self.menu;
        let hit = area.contains((col, row).into()).then(|| skip + usize::from(row - area.y));
        match std::mem::take(&mut self.prompt) {
            Prompt::Slash { query, mut selected } => {
                let found = matching(&query);
                match kind {
                    MouseEventKind::ScrollDown => selected = (selected + 1).min(found.len().saturating_sub(1)),
                    MouseEventKind::ScrollUp => selected = selected.saturating_sub(1),
                    MouseEventKind::Down(MouseButton::Left) => match hit {
                        Some(n) if n < found.len() => return self.run_command(COMMANDS[found[n]].2),
                        _ => return self.keep_literal(&format!("/{query}")),
                    },
                    _ => {}
                }
                self.prompt = Prompt::Slash { query, selected };
            }
            Prompt::Form(mut form) => {
                if kind == MouseEventKind::Down(MouseButton::Left) {
                    let Some(n) = hit else { return };
                    form.focus = n.min(1);
                }
                self.prompt = Prompt::Form(form);
            }
            other => self.prompt = other,
        }
    }

    fn slash_key(&mut self, k: KeyEvent, mut query: String, selected: usize) {
        let found = matching(&query);
        let step = |d: usize| if found.is_empty() { 0 } else { (selected + d) % found.len() };
        let selected = match k.code {
            KeyCode::Down => step(1),
            KeyCode::Up => step(found.len().saturating_sub(1)),
            KeyCode::Enter | KeyCode::Tab => return match found.get(selected) {
                Some(&i) => self.run_command(COMMANDS[i].2),
                None => self.keep_literal(&format!("/{query}")),
            },
            KeyCode::Esc => return self.keep_literal(&format!("/{query}")),
            KeyCode::Char(' ') if found.is_empty() || query.is_empty() => return self.keep_literal(&format!("/{query} ")),
            KeyCode::Char('/') if query.is_empty() => return self.keep_literal("/"),
            KeyCode::Backspace => {
                if query.pop().is_none() {
                    return;
                }
                0
            }
            KeyCode::Char(c) => {
                query.push(c);
                0
            }
            _ => selected,
        };
        self.prompt = Prompt::Slash { query, selected };
    }

    fn form_key(&mut self, k: KeyEvent, mut form: Form) {
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => return self.submit(form),
            KeyCode::Tab | KeyCode::Down | KeyCode::Up | KeyCode::BackTab => form.focus = 1 - form.focus,
            KeyCode::Backspace => {
                form.fields[form.focus].1.pop();
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => form.fields[form.focus].1.push(c),
            _ => {}
        }
        self.prompt = Prompt::Form(form);
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        self.follow = true;
        match std::mem::take(&mut self.prompt) {
            Prompt::Slash { query, selected } => {
                self.slash_key(k, query, selected);
                return Outcome::Stay;
            }
            Prompt::Form(form) => {
                self.form_key(k, form);
                return Outcome::Stay;
            }
            Prompt::None => {}
        }
        self.status.clear();
        if ctrl && k.code == KeyCode::Char('s') {
            self.save();
            return Outcome::Stay;
        }
        self.overwrite = false;
        if k.code == KeyCode::Esc || ctrl && k.code == KeyCode::Char('c') {
            self.typing = false;
            return Outcome::Leave;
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
        // terminals report Ctrl+/ as Ctrl+_ or Ctrl+7
        if ctrl && matches!(k.code, KeyCode::Char('/' | '_' | '7')) {
            self.raw = (self.raw != Some(self.sel)).then_some(self.sel);
            self.snap();
            return Outcome::Stay;
        }
        if ctrl && k.code == KeyCode::Char('k') {
            self.link_form(self.cursor);
            return Outcome::Stay;
        }
        self.typing_key(k, self.cursor, ctrl, alt);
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

    fn view_kind(&self, at: usize) -> Option<Kind> {
        let view = self.view();
        view.region(at).and_then(|i| view.nth(i)).map(|r| r.2)
    }

    /// `/` opens commands only where a word begins, so paths and URLs type normally.
    fn starts_word(&self, at: usize) -> bool {
        self.text()[..at].chars().next_back().is_none_or(char::is_whitespace) && !matches!(self.view_kind(at), Some(Kind::Code | Kind::Raw))
    }

    /// Turns a marker typed at the start of a line into its block, as Space is pressed.
    fn shortcut(&mut self, at: usize) -> bool {
        let (start, end) = self.line_at(at);
        if self.in_fence(start) || is_table(self.text()) {
            return false;
        }
        let typed = &self.text()[start..at];
        let indent = typed.len() - typed.trim_start_matches(' ').len();
        // Japanese input methods type these as full-width characters
        let half: String = typed[indent..]
            .chars()
            .map(|c| match c {
                '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
                '”' | '“' => '"',
                'ー' => '-',
                '「' => '[',
                '」' => ']',
                '。' => '.',
                c => c,
            })
            .collect();
        let hashes = !half.is_empty() && half.len() <= 6 && half.chars().all(|c| c == '#');
        let digits = half.strip_suffix('.').is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
        let marker = match half.as_str() {
            _ if hashes => Some(format!("{} ", if self.adoc { "=".repeat(half.len()) } else { half.clone() })),
            "-" | "*" | "+" => Some(if self.adoc { "* ".into() } else { format!("{half} ") }),
            _ if digits => Some(if self.adoc { ". ".into() } else { format!("{half} ") }),
            "[]" | "[ ]" => Some(if self.adoc { "* [ ] ".into() } else { "- [ ] ".into() }),
            "\"" | ">" if !self.adoc => Some("> ".into()),
            _ => None,
        };
        if let Some(marker) = marker {
            self.checkpoint();
            self.replace_range(start + indent, at, &marker);
            return true;
        }
        let name = match half.as_str() {
            "\"" => "quote",
            "```" => "code",
            "---" => "divider",
            _ => return false,
        };
        // only a line with nothing after the marker becomes a block of its own
        if at != end || indent > 0 || end != self.text().len() {
            return false;
        }
        let Some(&(_, _, command)) = COMMANDS.iter().find(|c| c.0 == name) else { return false };
        self.checkpoint();
        self.source.chunks[self.sel].text.truncate(start.saturating_sub(1));
        self.cursor = self.text().len();
        self.run_command(command);
        if name == "divider" {
            self.new_block(self.sel + 1, String::new(), 0);
        }
        true
    }

    /// A blank line puts items in separate blocks, so nesting joins them to the list above first.
    fn nest_across_blocks(&mut self) {
        let blank = |c: &Chunk| c.text.is_empty() || c.text == placeholder(self.adoc);
        let Some(above) = self.source.chunks[..self.sel].iter().rposition(|c| !blank(c)) else { return };
        let text = self.source.chunks[above].text.clone();
        if !text.split('\n').next().is_some_and(|l| list_marker(l, self.adoc).is_some()) {
            return;
        }
        let before = self.snapshot();
        let joined = format!("{text}\n{}", self.text());
        let at = text.len() + 1 + self.cursor;
        let gap = self.source.chunks[self.sel].gap.clone();
        self.source.chunks.drain(above + 1..=self.sel);
        self.source.chunks[above] = Chunk { text: joined.clone(), gap };
        (self.sel, self.cursor) = (above, at);
        let depth = self.undo.len();
        self.nest(at, true);
        if self.undo.len() == depth {
            // nothing to nest under: leave the blocks as they were
            (self.source, self.sel, self.cursor) = before;
        } else {
            // one Tab is one undo step
            self.undo.pop();
            self.undo.push(before);
        }
    }

    /// `renumber_here` for a file line, as part of the change just made.
    pub fn renumber_line(&mut self, line: usize) {
        if self.goto_source(line, true) {
            self.renumber_here();
        }
    }

    /// Numbers the ordered list around the cursor again after items were added or removed.
    pub fn renumber_here(&mut self) {
        let (start, end) = self.line_at(self.cursor);
        if self.adoc || self.in_fence(start) || list_marker(&self.text()[start..end], false).is_none() {
            return;
        }
        let row = self.text()[..start].matches('\n').count();
        let mut lines: Vec<String> = self.text().split('\n').map(str::to_string).collect();
        let from_end = end - self.cursor;
        renumber(&mut lines, row);
        let line_end: usize = lines[..=row].iter().map(|l| l.len() + 1).sum::<usize>() - 1;
        self.source.chunks[self.sel].text = lines.join("\n");
        self.cursor = line_end.saturating_sub(from_end);
    }

    /// Moves a list item and everything nested under it one level, then renumbers.
    fn nest(&mut self, at: usize, deeper: bool) {
        let (start, _) = self.line_at(at);
        let lines: Vec<String> = self.text().split('\n').map(str::to_string).collect();
        let row = self.text()[..start].matches('\n').count();
        let Some(marker) = list_marker(&lines[row], self.adoc) else { return };
        let level = |l: &str| {
            let indent = l.len() - l.trim_start().len();
            match l.trim_start().chars().next() {
                Some(c @ ('*' | '.')) if self.adoc => l.trim_start().chars().take_while(|&x| x == c).count(),
                _ => indent,
            }
        };
        let here = level(&lines[row]);
        let under = lines[row + 1..].iter().take_while(|l| list_marker(l, self.adoc).is_some() && level(l) > here).count();
        let mut changed = lines.clone();
        if self.adoc {
            let c = lines[row].trim_start().chars().next().unwrap_or('*');
            let above = lines[..row].iter().rev().find(|l| list_marker(l, true).is_some());
            if !matches!(c, '*' | '.') || deeper && above.is_none_or(|l| level(l) < here) || !deeper && here == 1 {
                return;
            }
            for line in &mut changed[row..=row + under] {
                let pos = line.len() - line.trim_start().len();
                if deeper {
                    line.insert(pos, c);
                } else {
                    line.remove(pos);
                }
            }
        } else {
            let mut above = lines[..row].iter().rev().filter(|l| list_marker(l, false).is_some());
            let new = if deeper {
                // under the previous sibling, at the column where its text starts
                let Some(sibling) = above.find(|l| level(l) <= here).filter(|l| level(l) == here) else { return };
                let bullet = sibling.trim_start().find(' ').map_or(2, |i| i + 1);
                here + bullet
            } else {
                if here == 0 {
                    return;
                }
                above.find(|l| level(l) < here).map_or(0, |l| level(l))
            };
            for line in &mut changed[row..=row + under] {
                let indent = level(line);
                *line = format!("{}{}", " ".repeat((indent + new).saturating_sub(here)), line.trim_start());
            }
            renumber(&mut changed, row);
        }
        let column = at - start;
        let from_end = lines[row].len() - column.min(lines[row].len());
        self.checkpoint();
        let line_start: usize = changed[..row].iter().map(|l| l.len() + 1).sum();
        let new_len = changed[row].len();
        self.source.chunks[self.sel].text = changed.join("\n");
        self.cursor = line_start + new_len.saturating_sub(from_end).max(marker.len.min(new_len));
    }

    fn typing_key(&mut self, k: KeyEvent, at: usize, ctrl: bool, alt: bool) {
        match k.code {
            KeyCode::Char('t') if ctrl => {
                self.toggle_line(at);
                self.cursor = at;
            }
            KeyCode::Char('a') if ctrl => self.line_edge(false),
            KeyCode::Char('e') if ctrl => self.line_edge(true),
            KeyCode::Home => self.line_edge(false),
            KeyCode::End => self.line_edge(true),
            KeyCode::Up => self.vertical(false),
            KeyCode::Down => self.vertical(true),
            KeyCode::Left => self.horizontal(false),
            KeyCode::Right => self.horizontal(true),
            KeyCode::Enter if alt => {
                self.checkpoint();
                self.drop_break(at);
                self.insert_str("\n");
            }
            KeyCode::Enter => self.enter(),
            KeyCode::Backspace => {
                self.backspace();
                return self.renumber_here();
            }
            KeyCode::Delete => {
                self.delete();
                self.renumber_here();
            }
            KeyCode::Tab => self.tab(false),
            KeyCode::BackTab => self.tab(true),
            KeyCode::Char('/') if !ctrl && self.starts_word(at) => self.prompt = Prompt::Slash { query: String::new(), selected: 0 },
            KeyCode::Char(' ' | '\u{3000}') if !ctrl && self.shortcut(at) => {}
            KeyCode::Char(c) if !ctrl => {
                if !self.typing || c == ' ' {
                    self.checkpoint();
                    self.typing = true;
                }
                let mut buf = [0; 4];
                // a bare bar would add a column to the table
                if c == '|' && self.view_kind(at) == Some(Kind::Table) {
                    return self.insert_str("\\|");
                }
                return self.insert_str(c.encode_utf8(&mut buf));
            }
            _ => {}
        }
        self.typing = false;
    }

    pub fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        if matches!(self.prompt, Prompt::Slash { .. } | Prompt::Form(_)) {
            return self.menu_mouse(kind, col, row);
        }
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
                let x = (col.saturating_sub(self.area.x + 2)) as usize + self.shift;
                if block == self.sel {
                    // a large glyph covers more cells than the text it stands for
                    let x = match self.zoom {
                        Some((row, text, image)) if row == line && image > 0 => x * text / image,
                        _ => x,
                    };
                    self.cursor = self.view().offset_at(line, x).unwrap_or(self.cursor);
                    return;
                }
                let box_index = {
                    let is_box = |l: &DLine| l.segs.iter().any(|s| s.text.starts_with(['☐', '☑']));
                    let lines = self.rendered(block);
                    lines.get(line).filter(|l| is_box(l)).map(|_| lines[..line].iter().filter(|l| is_box(l)).count())
                };
                self.sel = block;
                if let Some(mut n) = box_index {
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
                    self.cursor = self.text().len();
                    self.snap();
                    return;
                }
                let view = self.view();
                self.cursor = view.offset_at(line.min(view.rows.len() - 1), x).unwrap_or(self.text().len());
                self.snap();
            }
            _ => {}
        }
    }

    pub fn status_line(&self) -> String {
        if !self.status.is_empty() {
            return format!(" {}", self.status);
        }
        let mark = if self.dirty() { "●未保存  " } else { "" };
        format!(" {mark}[Esc]NORMAL [/]挿入 [Ctrl+o]:コマンド [Ctrl+k]リンク [Ctrl+s]保存 [Ctrl+z]元に戻す")
    }

    /// The heading around the cursor as an image, when the terminal can show one.
    fn large_heading(&self, view: &View, at: usize) -> Option<Large> {
        let (row, _) = view.caret(at);
        let (level, _) = view.rows.get(row)?.heading?;
        let start = (0..=row).rev().find(|&n| view.rows[n].heading.is_some_and(|h| h.1))?;
        let end = (start + 1..view.rows.len()).find(|&n| view.rows[n].heading.is_none_or(|h| h.1)).unwrap_or(view.rows.len());
        if view.marks.iter().any(|m| m.url.is_some()) {
            return None;
        }
        let (mut text, mut before) = (String::new(), String::new());
        for (n, r) in view.rows[start..end].iter().enumerate() {
            for region in &r.regions {
                for item in r.editable(region) {
                    text.push(item.ch);
                    if start + n < row || start + n == row && item.precedes(at) {
                        before.push(item.ch);
                    }
                }
            }
        }
        let (image, col) = heading::editing(&text, &before, level, self.width)?;
        Some(Large { rows: start..end, image, caret: Some(usize::from(col)), width: text.width() })
    }

    pub fn draw(&mut self, f: &mut Frame, mut area: Rect) {
        let gutter = if self.numbers { (self.total.max(1).to_string().len() + 1) as u16 } else { 0 };
        let number_area = Rect { width: gutter.min(area.width), ..area };
        area.x += number_area.width;
        area.width -= number_area.width;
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
        let mut shift = 0;
        self.zoom = None;
        for i in 0..self.source.chunks.len() {
            let selected = i == self.sel;
            let editing = selected.then_some(self.cursor);
            let bar = if !selected {
                Span::raw("  ")
            } else {
                Span::styled("▎ ", Style::default().fg(Color::Yellow))
            };
            let top = lines.len();
            let back = Style::default().bg(Color::Rgb(40, 44, 58));
            if let Some(at) = editing {
                let view = self.view();
                let (row, x) = view.caret(at);
                // wide tables shift sideways to keep the cursor on screen
                shift = (x + 1).saturating_sub(width);
                let big = self.large_heading(&view, at);
                for (n, r) in view.rows.iter().enumerate() {
                    if let Some(h) = big.as_ref().filter(|h| h.rows.contains(&n)) {
                        if n == h.rows.start {
                            for part in 0..h.image.rows {
                                lines.push(Line::from(vec![bar.clone(), image_span(h.image, part)]).style(back));
                                rows.push((i, n));
                            }
                            self.zoom = Some((n, h.width, usize::from(h.image.cols)));
                            if let Some(col) = h.caret {
                                caret = Some((lines.len() - 1, col));
                                shift = 0;
                            }
                        }
                        continue;
                    }
                    if n == row {
                        caret = Some((lines.len(), x - shift));
                    }
                    let mut spans = vec![bar.clone()];
                    let mut text = String::new();
                    let mut current = Style::default();
                    let mut skip = shift;
                    for item in &r.items {
                        let w = item.ch.width().unwrap_or(0);
                        if skip > 0 {
                            skip = skip.saturating_sub(w);
                            continue;
                        }
                        let style = r.bg.map_or(item.style, |bg| item.style.bg(bg));
                        if style != current && !text.is_empty() {
                            spans.push(Span::styled(std::mem::take(&mut text), current));
                        }
                        current = style;
                        text.push(item.ch);
                    }
                    spans.push(Span::styled(text, current));
                    let empty_heading = r.heading.filter(|_| r.regions.iter().all(|g| g.from == g.to));
                    if let Some((level, _)) = empty_heading {
                        spans.push(Span::styled(format!("見出し {level}"), crate::doc::dim()));
                    } else if self.text().is_empty() {
                        spans.push(Span::styled("入力するか / でコマンド", crate::doc::dim()));
                    }
                    if let Some(bg) = r.bg {
                        spans.push(Span::styled(crate::doc::spaces(width.saturating_sub(r.width())), Style::default().bg(bg)));
                    }
                    lines.push(Line::from(spans).style(back));
                    rows.push((i, n));
                }
                if view.mermaid {
                    for l in self.rendered(i) {
                        let mut spans = vec![bar.clone()];
                        spans.extend(l.segs.iter().map(|s| Span::styled(s.text.clone(), s.style)));
                        spans.extend(l.big.map(|(image, part)| image_span(image, part)));
                        lines.push(Line::from(spans));
                        rows.push((i, usize::MAX));
                    }
                }
            } else {
                let source = self.source.chunks[i].text.clone();
                let rendered = self.rendered(i);
                if rendered.is_empty() {
                    // hidden-only blocks (attributes, comments) still show their source
                    let raw = source.replace('\n', " ");
                    lines.push(Line::from(vec![bar.clone(), Span::styled(raw, crate::doc::dim())]));
                    rows.push((i, 0));
                }
                for (row, l) in rendered.iter().enumerate() {
                    let mut spans = vec![bar.clone()];
                    match l.big {
                        Some((image, part)) => spans.push(image_span(image, part)),
                        None => spans.extend(l.segs.iter().map(|s| {
                            let style = l.bg.map_or(s.style, |bg| s.style.bg(bg));
                            Span::styled(s.text.clone(), style)
                        })),
                    }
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
            let above = usize::from(self.zoom.is_some());
            let (top, bottom) = caret.map_or(focus, |(y, _)| (y.saturating_sub(above), y + 1));
            if top < self.scroll {
                self.scroll = top;
            } else if bottom > self.scroll + height {
                self.scroll = (bottom - height.min(bottom)).min(top);
            }
        }
        self.scroll = self.scroll.min(lines.len().saturating_sub(1));
        self.rows = rows.into_iter().skip(self.scroll).take(height).collect();
        self.shift = shift;
        // the typed `/query` sits in the text at the cursor
        if let (Prompt::Slash { query, .. }, Some((y, x))) = (&self.prompt, caret) {
            // splitting an image row would break it
            let x = if self.zoom.is_some() { usize::MAX - 2 } else { x };
            insert_span(&mut lines[y], x + 2, Span::styled(format!("/{query}"), Style::default().fg(Color::Yellow)));
        }
        let anchor = caret.map_or((focus.0, 0), |(y, x)| {
            let typed = match &self.prompt {
                Prompt::Slash { query, .. } => query.width() + 1,
                _ => 0,
            };
            (y, x + typed)
        });
        self.total = lines.len();
        let current = caret.map(|c| c.0);
        let numbers: Vec<Line> = (self.scroll..self.total.min(self.scroll + height))
            .map(|i| {
                let style = if Some(i) == current { Style::default().fg(Color::Yellow) } else { crate::doc::dim() };
                Line::styled(format!("{:>w$} ", i + 1, w = usize::from(number_area.width.saturating_sub(1))), style)
            })
            .collect();
        f.render_widget(Paragraph::new(numbers), number_area);
        let visible: Vec<Line> = lines.into_iter().skip(self.scroll).take(height).collect();
        f.render_widget(Paragraph::new(visible), area);

        let cursor = caret.map(|_| anchor).filter(|&(y, _)| y >= self.scroll && y - self.scroll < height);
        if let Some((y, x)) = cursor
            && matches!(self.prompt, Prompt::None | Prompt::Slash { .. })
        {
            // the terminal places the IME candidate window at this cursor
            f.set_cursor_position((area.x + 2 + x as u16, area.y + (y - self.scroll) as u16));
        }
        self.draw_menu(f, area, anchor);
    }

    /// Drops the `/` menu or form just below the cursor, or above it when there is more room there.
    fn draw_menu(&mut self, f: &mut Frame, area: Rect, (y, x): (usize, usize)) {
        let selected_bg = Style::default().bg(Color::Rgb(70, 90, 140));
        let (items, at, title, width): (Vec<Line>, usize, &str, u16) = match &self.prompt {
            Prompt::Slash { query, selected } => {
                let mut items: Vec<Line> = matching(query)
                    .into_iter()
                    .enumerate()
                    .map(|(n, i)| {
                        let style = if n == *selected { selected_bg } else { Style::default() };
                        let pad = 16usize.saturating_sub(COMMANDS[i].1.width());
                        Line::styled(format!(" /{:<9}{}{}", COMMANDS[i].0, COMMANDS[i].1, crate::doc::spaces(pad)), style)
                    })
                    .collect();
                if items.is_empty() {
                    items.push(Line::styled(" 該当なし", crate::doc::dim()));
                }
                (items, *selected, "", 30)
            }
            Prompt::Form(form) => {
                let items = form
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(n, (label, value))| {
                        let style = if n == form.focus { selected_bg } else { Style::default() };
                        let cursor = if n == form.focus { "▏" } else { "" };
                        Line::styled(format!(" {label}: {value}{cursor}"), style)
                    })
                    .collect();
                let title = if form.kind == FormKind::Table { " 表 " } else { " リンク " };
                (items, form.focus, title, 44)
            }
            _ => return,
        };
        let row = area.y + y.saturating_sub(self.scroll).min(usize::from(area.height.saturating_sub(1))) as u16;
        let below = area.bottom().saturating_sub(row + 1);
        let above = row - area.y;
        let wanted = items.len() as u16 + 2;
        let under = below >= wanted || below >= above;
        let h = wanted.min(if under { below } else { above });
        let w = width.min(area.width);
        let left = (area.x + 2 + x as u16).min(area.right() - w);
        let popup = Rect::new(left, if under { row + 1 } else { row - h }, w, h);
        let inner = usize::from(h.saturating_sub(2));
        let skip = (at + 1).saturating_sub(inner);
        let block = Block::default().borders(Borders::ALL).border_style(crate::doc::dim()).title(title);
        self.menu = (block.inner(popup), skip);
        crate::doc::clear_popup(f, popup);
        f.render_widget(Paragraph::new(items).scroll((skip as u16, 0)).block(block), popup);
    }
}

/// Puts `span` at display column `col`, pushing the rest of the line right.
fn insert_span(line: &mut Line<'static>, col: usize, span: Span<'static>) {
    let mut left = col;
    for i in 0..line.spans.len() {
        let width = line.spans[i].content.width();
        if left < width {
            let mut used = 0;
            let at = line.spans[i].content.char_indices().find(|(_, c)| {
                used += c.width().unwrap_or(0);
                used > left
            });
            let at = at.map_or(line.spans[i].content.len(), |(n, _)| n);
            let head = Span::styled(line.spans[i].content[..at].to_string(), line.spans[i].style);
            let tail = Span::styled(line.spans[i].content[at..].to_string(), line.spans[i].style);
            line.spans.splice(i..=i, [head, span, tail]);
            return;
        }
        left -= width;
    }
    line.spans.push(span);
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
        e.cursor = e.text().len();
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
        e.cursor = 3;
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
        e.cursor = 0;
        for want in ["a", "b", "1", "2"] {
            press(&mut e, KeyCode::Tab);
            assert!(e.text()[e.cursor..].starts_with(want), "{want}");
        }
        press(&mut e, KeyCode::Tab);
        type_text(&mut e, "3");
        assert!(e.source.serialize().ends_with("| 1 | 2 |\n| 3 |  |\n"), "{}", e.source.serialize());
    }

    #[test]
    fn code_keeps_newlines_and_slash_inserts_templates() {
        let mut e = editing("code.md", "x\n");
        type_text(&mut e, "\n/code\n");
        type_text(&mut e, "a\n\nb");
        assert_eq!(e.source.serialize(), "x\n\n```\na\n\nb\n```\n");
    }

    #[test]
    fn editing_hidden_markup_keeps_it_balanced() {
        let mut e = editing("bold.md", "a **bc** d\n");
        e.cursor = 5;
        press(&mut e, KeyCode::Enter);
        assert_eq!(e.source.serialize(), "a **b**\n\n**c** d\n");
        let mut e = editing("erase.md", "a **b**\n");
        press(&mut e, KeyCode::Backspace);
        assert_eq!(e.source.serialize(), "a \n");
        let mut e = editing("head.md", "## t\n");
        press(&mut e, KeyCode::Home);
        press(&mut e, KeyCode::Backspace);
        assert_eq!(e.source.serialize(), "t\n");
        let mut e = editing("fence.md", "```\nx\n```\n");
        press(&mut e, KeyCode::Home);
        press(&mut e, KeyCode::Backspace);
        assert_eq!(e.source.serialize(), "```\nx\n```\n");
    }

    #[test]
    fn slash_commands_build_headings_links_and_tables() {
        let mut e = editing("slash.md", "- t\n");
        type_text(&mut e, " /h2\n");
        assert_eq!(e.source.serialize(), "## t \n");
        type_text(&mut e, "/link\nx");
        press(&mut e, KeyCode::Tab);
        type_text(&mut e, "a.md\n a/b");
        assert_eq!(e.source.serialize(), "## t [x](a.md) a/b\n");
        for (name, want) in [("t.md", "| 列1 | 列2 |\n|---|---|\n| v |  |\n"), ("t.adoc", "[%header]\n|===\n|列1 |列2\n\n| v|\n|===\n")] {
            let mut e = editing(name, "");
            type_text(&mut e, "/table\n");
            press(&mut e, KeyCode::Backspace);
            type_text(&mut e, "2");
            press(&mut e, KeyCode::Tab);
            press(&mut e, KeyCode::Backspace);
            type_text(&mut e, "1\n");
            for _ in 0..2 {
                press(&mut e, KeyCode::Tab);
            }
            type_text(&mut e, "v");
            assert_eq!(e.source.serialize(), want);
        }
    }

    #[test]
    fn slash_menu_opens_at_the_cursor_and_takes_clicks() {
        let mut e = editing("menu.md", "abc\n");
        type_text(&mut e, " /h");
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
        term.draw(|f| e.draw(f, f.area())).unwrap();
        let screen: String = term.backend().buffer().content.iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("abc /h"), "{screen}");
        // text starts after the number column and bar, so the menu hangs under the cursor after "abc /h"
        assert_eq!((e.menu.0.x, e.menu.0.y), (11, 2));
        e.mouse(MouseEventKind::Down(MouseButton::Left), 12, 3);
        assert_eq!(e.source.serialize(), "## abc \n");
    }

    #[test]
    fn escape_leaves_insert_and_view_lines_round_trip() {
        let mut e = editing("lines.md", "# t\n\nabc\n\ndef\n");
        e.select_line(0, 40);
        assert_eq!((e.sel, e.view_line()), (0, 0));
        let last = (0..3).map(|i| e.rendered(i).len() + 1).sum::<usize>() - 2;
        e.select_line(last, 40);
        assert_eq!((e.sel, e.cursor, e.view_line()), (2, 3, last));
        assert!(matches!(e.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Outcome::Leave));
    }

    #[test]
    fn tab_nests_items_with_their_children_and_renumbers() {
        let mut e = editing("nest.md", "1. a\n2. b\n   - c\n3. d\n");
        e.cursor = e.text().find('b').unwrap() + 1;
        press(&mut e, KeyCode::Tab);
        assert_eq!(e.text(), "1. a\n   1. b\n      - c\n2. d");
        press(&mut e, KeyCode::BackTab);
        assert_eq!(e.text(), "1. a\n2. b\n   - c\n3. d");
        e.cursor = 4;
        press(&mut e, KeyCode::Tab);
        assert_eq!(e.text(), "1. a\n2. b\n   - c\n3. d", "the first item cannot nest");
    }

    #[test]
    fn space_turns_typed_markers_into_blocks() {
        for (name, typed, want) in [
            ("h.md", "## ", "## "),
            ("f.md", "\u{ff03}\u{ff03}\u{3000}", "## "),
            ("a.adoc", "## ", "== "),
            ("t.md", "[] ", "- [ ] "),
            ("q.md", "\" ", "> "),
        ] {
            let mut e = editing(name, "");
            type_text(&mut e, typed);
            assert_eq!(e.text(), want, "{name}");
        }
        let mut e = editing("c.md", "");
        type_text(&mut e, "``` x");
        assert_eq!(e.text(), "```\nx\n```");
        let mut e = editing("d.md", "");
        type_text(&mut e, "--- y");
        assert_eq!(e.source.serialize(), "---\n\ny\n");
    }

    #[test]
    fn leaving_insert_spells_out_breaks_and_blank_blocks() {
        let mut e = editing("fmt.md", "one\ntwo\n\n```\na\nb\n```\n");
        e.format();
        assert!(!e.dirty(), "untouched documents stay as they are");
        e.sel = 0;
        e.cursor = 3;
        type_text(&mut e, "!\n\n");
        e.format();
        assert_eq!(e.source.serialize(), "one!\n\n&nbsp;\n\ntwo\n\n```\na\nb\n```\n");
        let mut e = editing("soft.md", "- a\n  b\n\n> c\n> d\n\nx\ny\n");
        type_text(&mut e, "z");
        e.format();
        assert_eq!(e.source.serialize(), "- a\\\n  b\n\n> c\\\n> d\n\nx\\\nyz\n");
        assert_eq!(project("x\\\ny", false, 40, false).rows[0].text(), "x");
        e.format();
        assert_eq!(e.source.serialize().matches('\\').count(), 3, "formatting twice adds nothing");
        e.sel = 2;
        e.cursor = 1;
        press(&mut e, KeyCode::Enter);
        assert!(e.source.serialize().ends_with("x\n\nyz\n"), "{}", e.source.serialize());
        let mut e = editing("soft.adoc", "a\nb\n\n----\nc\nd\n----\n");
        e.sel = 0;
        e.cursor = 1;
        type_text(&mut e, "!");
        e.format();
        assert_eq!(e.source.serialize(), "a! +\nb\n\n----\nc\nd\n----\n");
    }

    #[test]
    fn blank_placeholders_render_as_blank_lines() {
        for (doc, blank) in [
            (crate::md::parse("a\n\n&nbsp;\n\nb\n"), "md"),
            (crate::adoc::parse("a\n\n{nbsp}\n\nb\n", Path::new(".")), "adoc"),
        ] {
            let rows: Vec<String> = layout(&doc, 40, true).iter().map(|l| l.text().replace('\u{200b}', "").trim().to_string()).collect();
            let a = rows.iter().position(|r| r == "a").unwrap();
            let b = rows.iter().position(|r| r == "b").unwrap();
            assert!(b - a == 4 && rows[a + 1..b].iter().all(String::is_empty), "{blank}: {rows:?}");
        }
    }

    #[test]
    fn tab_reaches_over_blank_lines_and_numbers_follow() {
        let mut e = editing("gap.md", "- a\n\n- b\n");
        press(&mut e, KeyCode::Tab);
        assert_eq!(e.source.serialize(), "- a\n  - b\n");
        e.time_travel(true);
        assert_eq!(e.source.serialize(), "- a\n\n- b\n");
        let mut e = editing("alone.md", "text\n\n- b\n");
        press(&mut e, KeyCode::Tab);
        assert_eq!(e.source.serialize(), "text\n\n- b\n");
        let mut e = editing("num.md", "1. a\n2. b\n");
        e.cursor = 4;
        type_text(&mut e, "\nx");
        assert_eq!(e.text(), "1. a\n2. x\n3. b");
        press(&mut e, KeyCode::Home);
        press(&mut e, KeyCode::Backspace);
        assert_eq!(e.text(), "1. a\nx\n3. b", "a line that stopped being an item ends the list");
        let adoc: Vec<String> = project(". a\n. b\n.. c\n. d", true, 40, false).rows.iter().map(|r| r.text()).collect();
        assert_eq!(adoc, ["1. a", "2. b", "  1. c", "3. d"]);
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
