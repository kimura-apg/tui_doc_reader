mod adoc;
mod adoc_pre;
mod adoc_table;
mod code;
mod completion;
mod config;
mod doc;
mod editor;
mod explorer;
mod heading;
mod locate;
mod md;
mod mermaid;
mod palette;
mod rich;
mod settings;
mod table;
mod tabs;

use doc::{DLine, Doc, Kind, layout, normalize_anchor};
use editor::{Editor, Outcome};
use palette::{Palette, Step};
use explorer::{Tree, is_doc};
use tabs::Tab;
use settings::{Key, Settings, Step as SettingStep};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::{
        event::{
            self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
            KeyModifiers, MouseButton, MouseEventKind,
        },
        execute,
    },
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone)]
enum Action {
    OpenUrl(String),
    OpenFile(PathBuf, Option<String>),
    Jump(String),
    Copy(String),
}

struct Menu {
    items: Vec<(String, Action)>,
    state: ListState,
}

struct Entry {
    path: PathBuf,
    cursor: usize,
    scroll: usize,
}

struct App {
    path: PathBuf,
    doc: Doc,
    lines: Vec<DLine>,
    width: usize,
    cursor: usize,
    scroll: usize,
    height: usize,
    history: Vec<Entry>,
    hist_idx: usize,
    menu: Option<Menu>,
    menu_area: Rect,
    tree: Option<Tree>,
    tree_focus: bool,
    /// the tree edits awaiting y/n
    confirm: Option<Vec<String>>,
    pending_d: bool,
    /// NORMAL operator awaiting its second key, and the typed repeat count
    operator: Option<char>,
    count: usize,
    /// lines taken by `yy` / `dd`
    register: Vec<String>,
    tree_w: u16,
    gutter: usize,
    col: usize,
    tree_visible: bool,
    visual: Option<(bool, usize, usize)>,
    status: String,
    quit: bool,
    wrap: bool,
    hscroll: usize,
    hmax: usize,
    help: bool,
    /// kept while viewing so unsaved text and undo history survive Esc
    editor: Option<Editor>,
    insert: bool,
    insert_numbers: bool,
    palette: Option<Palette>,
    tabs: Vec<Tab>,
    tab_hits: Vec<tabs::Hit>,
    /// asking what to do with the unsaved tab being closed
    closing: bool,
    settings: Option<Settings>,
}

fn load(path: &Path) -> Result<Doc, String> {
    if path.is_dir() {
        return Ok(Doc { blocks: vec![] });
    }
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(parse(path, &src))
}

fn parse(path: &Path, src: &str) -> Doc {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if matches!(ext.as_str(), "adoc" | "asciidoc" | "asc") {
        adoc::parse(src, path.parent().unwrap_or(Path::new(".")))
    } else {
        md::parse(src)
    }
}

fn copy(text: &str) -> bool {
    for (cmd, args) in [
        ("pbcopy", &[][..]),
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
    ] {
        if let Ok(mut c) = Command::new(cmd).args(args).stdin(Stdio::piped()).spawn() {
            if let Some(mut si) = c.stdin.take() {
                let _ = si.write_all(text.as_bytes());
            }
            return c.wait().is_ok();
        }
    }
    false
}

impl App {
    fn new(path: PathBuf) -> Result<Self, String> {
        let doc = load(&path)?;
        let is_dir = path.is_dir();
        let root = if is_dir { Some(path.clone()) } else { path.parent().map(Path::to_path_buf) };
        let tree = root.map(|r| {
            let mut t = Tree::new(r);
            t.reveal(&path);
            t
        });
        let tabs = if is_dir { vec![] } else { vec![Tab::new(path.clone())] };
        Ok(App {
            history: vec![Entry {
                path: path.clone(),
                cursor: 0,
                scroll: 0,
            }],
            path,
            doc,
            lines: vec![],
            width: 0,
            cursor: 0,
            scroll: 0,
            height: 0,
            hist_idx: 0,
            menu: None,
            menu_area: Rect::default(),
            tree_focus: is_dir,
            confirm: None,
            pending_d: false,
            operator: None,
            count: 0,
            register: vec![],
            tree,
            tree_w: 0,
            gutter: 0,
            col: 0,
            tree_visible: is_dir,
            visual: None,
            status: String::new(),
            quit: false,
            wrap: true,
            hscroll: 0,
            hmax: 0,
            help: false,
            editor: None,
            insert: false,
            insert_numbers: true,
            palette: None,
            tabs,
            tab_hits: vec![],
            closing: false,
            settings: None,
        })
    }

    fn relayout(&mut self, width: usize) {
        if width == self.width && !self.lines.is_empty() {
            return;
        }
        let block = self.lines.get(self.cursor).map(|l| l.block);
        self.width = width;
        self.lines = layout(&self.doc, width, self.wrap);
        if let Some(b) = block {
            self.cursor = self.lines.iter().position(|l| l.block >= b).unwrap_or(0);
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        let last = self.lines.len().saturating_sub(1);
        self.cursor = self.cursor.min(last);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.height > 0 && self.cursor >= self.scroll + self.height {
            self.scroll = self.cursor + 1 - self.height;
        }
        self.scroll = self.scroll.min(last);
        let n = self.lines.get(self.cursor).map_or(0, nchars);
        self.col = self.col.min(n.saturating_sub(1));
    }

    fn apply(&mut self, config: config::Config) {
        self.wrap = config.wrap;
        self.insert_numbers = config.insert_numbers;
        self.tree_visible |= config.tree && self.tree.is_some();
    }

    /// Puts a just saved setting into effect.
    fn setting_step(&mut self, step: SettingStep) {
        let Some(config) = self.settings.as_ref().map(|s| s.config.clone()) else { return };
        match step {
            SettingStep::Stay => {}
            SettingStep::Close => self.settings = None,
            SettingStep::Changed(Key::Wrap) => {
                if self.wrap != config.wrap {
                    self.toggle_wrap();
                }
            }
            SettingStep::Changed(Key::Tree) => {
                self.tree_visible = config.tree && self.tree.is_some() || self.path.is_dir();
                self.tree_focus &= self.tree_visible;
            }
            SettingStep::Changed(Key::Images | Key::Mermaid | Key::Theme) => {
                mermaid::set_style(&config.mermaid_theme, &config.mermaid_colors);
                heading::forget_diagrams();
                heading::set_enabled(config.images);
                heading::set_diagrams(config.mermaid_image);
                self.width = 0;
                let parked = self.tabs.iter_mut().filter_map(|t| t.editor.as_mut());
                parked.chain(self.editor.as_mut()).for_each(Editor::invalidate);
            }
            SettingStep::Changed(Key::InsertNumbers) => {
                self.insert_numbers = config.insert_numbers;
                if let Some(e) = &mut self.editor {
                    e.numbers = config.insert_numbers;
                }
            }
            SettingStep::Changed(Key::HeadingFont | Key::NvimImages) => {}
        }
    }

    fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        self.width = 0;
        self.hscroll = 0;
        self.visual = None;
        self.status = if self.wrap { "画面内に収めて表示".into() } else { "横スクロール表示".into() };
    }

    fn dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(Editor::dirty)
    }

    /// Makes sure the buffer belongs to the shown file and is current.
    fn open_buffer(&mut self) -> bool {
        if self.path.is_dir() {
            return false;
        }
        let reusable = self.editor.as_ref().is_some_and(|e| e.path == self.path && (e.dirty() || !e.stale()));
        if !reusable {
            match Editor::open(&self.path) {
                Ok(e) => self.editor = Some(e),
                Err(e) => {
                    self.status = e;
                    return false;
                }
            }
        }
        true
    }

    /// File line behind each rendered line.
    fn source_map(&self, text: &str) -> Vec<Option<usize>> {
        let rows: Vec<String> = self
            .lines
            .iter()
            .map(|l| match self.doc.blocks.get(l.block).map(|b| &b.kind) {
                // diagrams do not show their source text line for line
                Some(Kind::Diagram(src)) if mermaid::ascii(src).is_some() => String::new(),
                _ => l.segs.iter().map(|s| s.text.as_str()).collect(),
            })
            .collect();
        locate::source_lines(&rows, &text.split('\n').collect::<Vec<_>>())
    }

    fn edit(&mut self) {
        self.edit_at(None, true);
    }

    fn edit_at(&mut self, source: Option<usize>, end: bool) {
        if !self.open_buffer() {
            return;
        }
        let Some(text) = self.editor.as_ref().map(|e| e.source.serialize()) else { return };
        let source = source.or_else(|| self.source_map(&text).get(self.cursor).copied().flatten());
        let Some(editor) = &mut self.editor else { return };
        editor.numbers = self.insert_numbers;
        editor.total = self.lines.len();
        editor.scroll = self.scroll;
        editor.status.clear();
        editor.select_line(self.cursor, self.width.max(10));
        if let Some(line) = source {
            editor.goto_source(line, end);
        }
        editor.begin();
        self.visual = None;
        self.insert = true;
    }

    /// Shows the buffer, saved or not, at the place that was being typed.
    fn leave_insert(&mut self) {
        let Some(editor) = self.editor.as_mut().filter(|_| self.insert) else { return };
        self.insert = false;
        editor.format();
        self.status = std::mem::take(&mut editor.status);
        let (line, scroll, at) = (editor.view_line(), editor.scroll, editor.source_line());
        let text = editor.source.serialize();
        self.install(self.path.clone(), parse(&self.path, &text), line, scroll);
        if let Some(row) = self.source_map(&text).iter().position(|&s| s == Some(at)) {
            self.cursor = row;
            self.clamp();
        }
    }

    /// Redraws the buffer after a NORMAL edit, staying near file line `at`.
    fn refresh(&mut self, at: usize) {
        let Some(text) = self.editor.as_ref().map(|e| e.source.serialize()) else { return };
        let (cursor, scroll) = (self.cursor, self.scroll);
        self.install(self.path.clone(), parse(&self.path, &text), cursor, scroll);
        let map = self.source_map(&text);
        let row = map.iter().position(|&s| s.is_some_and(|s| s >= at)).or_else(|| map.iter().rposition(Option::is_some));
        if let Some(row) = row {
            self.cursor = row;
            self.clamp();
        }
    }

    /// File lines from `count` lines at the cursor, or from the visual selection.
    fn target(&mut self, count: usize) -> Option<(String, usize, usize)> {
        if !self.open_buffer() {
            return None;
        }
        let text = self.editor.as_ref()?.source.serialize();
        let map = self.source_map(&text);
        let found = match self.visual.take() {
            Some((_, anchor, _)) => {
                let (lo, hi) = (anchor.min(self.cursor), anchor.max(self.cursor));
                let lines = map.get(lo..=hi)?.iter().flatten();
                lines.clone().min().zip(lines.max()).map(|(&a, &b)| (a, b + 1))
            }
            None => map.get(self.cursor).copied().flatten().map(|a| (a, a + count.max(1))),
        };
        let Some((from, to)) = found else {
            self.status = "この行は元の文書と対応しないため操作できません (i で編集)".into();
            return None;
        };
        let to = to.min(text.lines().count());
        Some((text, from, to))
    }

    fn take_lines(&mut self, count: usize, delete: bool) {
        let Some((text, from, to)) = self.target(count) else { return };
        let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
        self.register = lines[from..to].iter().map(|l| l.trim_end_matches(['\r', '\n']).to_string()).collect();
        let copied = copy(&self.register.join("\n"));
        if delete {
            // a list that loses its first item keeps counting from that number
            let number = |l: &str| l.split_once(". ").filter(|p| p.0.trim_start().parse::<u64>().is_ok()).map(|p| p.0.to_string());
            let first = (from == 0 || number(lines[from - 1]).is_none()).then(|| number(lines[from])).flatten();
            lines.drain(from..to);
            let renamed = first.zip(lines.get(from).and_then(|l| number(l).map(|n| l[n.len()..].to_string()))).map(|(n, rest)| n + &rest);
            if let Some(renamed) = &renamed {
                lines[from] = renamed;
            }
            if let Some(e) = &mut self.editor {
                e.set_text(&lines.concat());
                e.renumber_line(from);
            }
            self.refresh(from);
            self.status = format!("{}行削除しました (u で元に戻す)", to - from);
        } else {
            let note = if copied { "" } else { " (クリップボードは使えません)" };
            self.status = format!("{}行コピーしました{note}", to - from);
        }
    }

    fn put(&mut self, below: bool, count: usize) {
        if self.register.is_empty() || !self.open_buffer() {
            return;
        }
        let Some(text) = self.editor.as_ref().map(|e| e.source.serialize()) else { return };
        let map = self.source_map(&text);
        // blank and drawn rows have no line of their own, so paste after what is above them
        let at = match map.get(self.cursor).copied().flatten() {
            Some(line) => line + usize::from(below),
            None => map.iter().take(self.cursor).rev().flatten().next().map_or(0, |&l| l + 1),
        };
        let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
        if let Some(last) = lines.last_mut().filter(|l| !l.ends_with('\n')) {
            last.push('\n');
        }
        let at = at.min(lines.len());
        let block: Vec<String> = std::iter::repeat_n(&self.register, count.max(1)).flatten().map(|l| format!("{l}\n")).collect();
        lines.splice(at..at, block);
        if let Some(e) = &mut self.editor {
            e.set_text(&lines.concat());
            e.renumber_line(at);
        }
        self.refresh(at);
    }

    fn undo(&mut self, back: bool) {
        if !self.open_buffer() {
            return;
        }
        let at = self.cursor_source();
        let Some(e) = &mut self.editor else { return };
        let before = e.source.serialize();
        e.undo(back);
        if before == e.source.serialize() {
            self.status = "これ以上戻せる変更はありません".into();
            return;
        }
        self.refresh(at);
    }

    fn cursor_source(&self) -> usize {
        let Some(text) = self.editor.as_ref().map(|e| e.source.serialize()) else { return 0 };
        self.source_map(&text).get(self.cursor).copied().flatten().unwrap_or(0)
    }

    /// Enters INSERT the way `o`, `O`, `A`, `I` and `cc` do.
    fn open_line(&mut self, key: char) {
        let Some(text) = self.open_buffer().then(|| self.editor.as_ref().map(|e| e.source.serialize())).flatten() else { return };
        let line = self.source_map(&text).get(self.cursor).copied().flatten();
        if line.is_none() && key != 'o' {
            self.status = "この行は元の文書と対応しないため操作できません (i で編集)".into();
            return;
        }
        self.edit_at(line, matches!(key, 'o' | 'A'));
        let Some(e) = &mut self.editor else { return };
        match key {
            'o' => e.open_below(),
            'O' => e.open_above(),
            'c' => e.clear_line(),
            _ => {}
        }
    }

    /// nvim-style editing keys of NORMAL; true when `k` was one of them.
    fn operator_key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let operator = self.operator.take();
        let KeyCode::Char(c) = k.code else {
            self.count = 0;
            return false;
        };
        if ctrl {
            self.count = 0;
            if c == 'r' {
                self.undo(false);
                return true;
            }
            return false;
        }
        if c.is_ascii_digit() && (c != '0' || self.count > 0) {
            self.count = (self.count * 10 + c as usize - '0' as usize).min(100_000);
            self.operator = operator;
            return true;
        }
        let count = std::mem::take(&mut self.count);
        match (operator, c) {
            (Some('d'), 'd') => self.take_lines(count, true),
            (Some('y'), 'y') => self.take_lines(count, false),
            (Some('c'), 'c') => self.open_line('c'),
            (_, 'd' | 'y') if self.visual.is_some() => self.take_lines(count, c == 'd'),
            (_, 'd' | 'y' | 'c') => {
                self.operator = Some(c);
                self.count = count;
            }
            (_, 'p' | 'P') => self.put(c == 'p', count),
            (_, 'u') => self.undo(true),
            (_, 'o' | 'O' | 'A' | 'I') => self.open_line(c),
            (_, 'j') if count > 0 => self.move_by(count as isize),
            (_, 'k') if count > 0 => self.move_by(-(count as isize)),
            (_, 'G') if count > 0 => self.move_by(count as isize - 1 - self.cursor as isize),
            _ => return false,
        }
        true
    }

    fn save(&mut self) -> bool {
        let Some(editor) = self.editor.as_mut().filter(|e| e.dirty()) else {
            self.notify("保存する変更はありません");
            return true;
        };
        let saved = editor.save();
        if !self.insert {
            self.status = editor.status.clone();
        }
        saved
    }

    fn tree_dirty(&self) -> bool {
        self.tree.as_ref().is_some_and(|t| !t.pending.is_empty())
    }

    fn naming(&self) -> bool {
        self.tree.as_ref().is_some_and(|t| t.naming.is_some())
    }

    fn tab_index(&self) -> Option<usize> {
        self.tabs.iter().position(|t| t.path == self.path)
    }

    fn tab_dirty(&self, i: usize) -> bool {
        let tab = &self.tabs[i];
        if tab.path == self.path { self.dirty() } else { tab.editor.as_ref().is_some_and(Editor::dirty) }
    }

    /// Switches to the tab of `path`, adding one next to the current tab for a new file.
    fn show(&mut self, path: PathBuf, position: Option<(usize, usize)>) -> bool {
        self.leave_insert();
        let found = self.tabs.iter().position(|t| t.path == path);
        let parked = found.and_then(|i| self.tabs[i].editor.as_ref()).filter(|e| e.dirty());
        let same = path == self.path;
        let doc = match (same && self.dirty(), parked) {
            (true, _) => None,
            (false, Some(e)) => Some(parse(&path, &e.source.serialize())),
            (false, None) => match load(&path) {
                Ok(d) => Some(d),
                Err(e) => {
                    self.status = e;
                    return false;
                }
            },
        };
        let current = self.tab_index();
        if !same {
            if let Some(i) = current {
                let tab = &mut self.tabs[i];
                (tab.cursor, tab.scroll, tab.editor) = (self.cursor, self.scroll, self.editor.take());
            }
        }
        let index = found.unwrap_or_else(|| {
            let at = current.map_or(self.tabs.len(), |i| i + 1);
            self.tabs.insert(at, Tab::new(path.clone()));
            at
        });
        let tab = &mut self.tabs[index];
        if !same {
            self.editor = tab.editor.take();
        }
        let (cursor, scroll) = position.unwrap_or(if same { (self.cursor, self.scroll) } else { (tab.cursor, tab.scroll) });
        match doc {
            Some(doc) => self.install(path, doc, cursor, scroll),
            None => {
                (self.cursor, self.scroll) = (cursor, scroll);
                self.clamp();
            }
        }
        true
    }

    fn step_tab(&mut self, delta: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let n = self.tabs.len() as isize;
        let next = self.tab_index().map_or(0, |i| (i as isize + delta).rem_euclid(n) as usize);
        self.show(self.tabs[next].path.clone(), None);
    }

    /// Closes tab `i`; an unsaved one is shown first and asked about.
    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tab_dirty(i) {
            if self.show(self.tabs[i].path.clone(), None) {
                self.closing = true;
            }
            return;
        }
        let active = self.tab_index() == Some(i);
        if active {
            self.leave_insert();
        }
        self.tabs.remove(i);
        if active {
            self.editor = None;
            self.show_neighbour(i);
        }
    }

    /// Shows the tab now at `i` after the shown one went away, or the empty folder view.
    fn show_neighbour(&mut self, i: usize) {
        let next = self.tabs.get(i).or_else(|| self.tabs.last()).map(|t| t.path.clone());
        let Some(root) = self.tree.as_ref().map(|t| t.root.clone()) else {
            self.quit = true;
            return;
        };
        match next {
            Some(path) => {
                // the old path is gone, so nothing must be parked under it
                self.path = root;
                self.show(path, None);
            }
            None => {
                self.install(root, Doc { blocks: vec![] }, 0, 0);
                self.tree_visible = true;
                self.tree_focus = true;
            }
        }
    }

    fn closing_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('s') => {
                if !self.save() {
                    self.closing = false;
                    return;
                }
            }
            KeyCode::Char('d') => self.editor = None,
            KeyCode::Esc => return self.closing = false,
            _ => return,
        }
        self.closing = false;
        if let Some(i) = self.tab_index() {
            self.close_tab(i);
        }
    }

    fn focus_pane(&mut self, tree: bool) {
        if let Some(t) = &mut self.tree
            && let Some(problem) = t.finish_naming()
        {
            self.status = problem.into();
        }
        self.leave_insert();
        self.tree_focus = tree && self.tree.is_some() && self.tree_visible;
    }

    fn quit_unless_dirty(&mut self) {
        if let Some(i) = (0..self.tabs.len()).find(|&i| self.tab_dirty(i)) {
            if !self.dirty() {
                self.show(self.tabs[i].path.clone(), None);
            }
            self.notify(UNSAVED);
        } else if self.tree_dirty() {
            self.notify("左ペインに未適用の変更があります (Space で適用 / :q! で破棄して終了)");
        } else {
            self.quit = true;
        }
    }

    /// Drops the buffer and shows the file as it is on disk.
    fn reload(&mut self) {
        self.leave_insert();
        match load(&self.path) {
            Ok(doc) => {
                self.editor = None;
                self.install(self.path.clone(), doc, self.cursor, self.scroll);
                self.status = "読み直しました".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn base(&self) -> &Path {
        if self.path.is_dir() { &self.path } else { self.path.parent().unwrap_or(Path::new(".")) }
    }

    fn headings(&self) -> Vec<String> {
        self.doc.blocks.iter().filter_map(|b| b.anchor.clone()).collect()
    }

    fn notify(&mut self, message: impl Into<String>) {
        match &mut self.editor {
            Some(e) if self.insert => e.status = message.into(),
            _ => self.status = message.into(),
        }
    }

    fn command(&mut self, line: &str) {
        let (name, arg) = line.trim().split_once(' ').map_or((line.trim(), ""), |(n, a)| (n, a.trim()));
        match name {
            "" => {}
            "w" => {
                self.save();
            }
            "q" | "qa" => self.quit_unless_dirty(),
            "q!" | "qa!" => self.quit = true,
            "wq" | "x" if self.tree_dirty() => self.quit_unless_dirty(),
            "wq" | "x" => {
                if self.save() {
                    self.quit_unless_dirty();
                }
            }
            "e!" if arg.is_empty() => self.reload(),
            "e" | "e!" => {
                let target = self.base().join(arg);
                if !is_doc(&target) || !target.is_file() {
                    return self.notify(format!("開けるファイルではありません: {arg}"));
                }
                self.leave_insert();
                self.tree_focus = false;
                self.navigate(target.canonicalize().unwrap_or(target), None);
            }
            "edit" if !self.insert => self.edit(),
            "edit" => {}
            "toc" => {
                self.leave_insert();
                self.jump_anchor(arg);
            }
            "wrap" | "nowrap" => {
                if self.wrap != (name == "wrap") {
                    self.toggle_wrap();
                }
            }
            "tree" if self.tree.is_some() => {
                self.leave_insert();
                self.tree_visible = !self.tree_visible;
                self.tree_focus = self.tree_visible;
            }
            "help" => self.help = true,
            "config" => self.settings = Some(Settings::open()),
            _ => match name.parse::<usize>() {
                Ok(n) => {
                    self.leave_insert();
                    self.cursor = n.saturating_sub(1);
                    self.clamp();
                    self.snap_link();
                }
                Err(_) => self.notify(format!("使えないコマンドです: {name}")),
            },
        }
    }

    /// Rules already fit the screen, so they stay put while the rest scrolls.
    fn shift(&self, l: &DLine) -> usize {
        match self.doc.blocks.get(l.block).map(|b| &b.kind) {
            Some(Kind::Rule(_)) => 0,
            _ => self.hscroll,
        }
    }

    /// Scrolls sideways so the character at `col` on the cursor line is visible.
    fn reveal_col(&mut self) {
        let Some(line) = self.lines.get(self.cursor).filter(|_| !self.wrap) else { return };
        let x: usize = line
            .segs
            .iter()
            .flat_map(|s| s.text.chars())
            .take(self.col)
            .map(|c| c.width().unwrap_or(0))
            .sum();
        let view = self.width.max(1);
        if x < self.hscroll {
            self.hscroll = x;
        } else if x + 2 > self.hscroll + view {
            self.hscroll = (x + 2).saturating_sub(view);
        }
    }

    fn horizontal(&mut self, dir: isize) {
        if self.link_step(dir) {
            self.reveal_col();
        } else if self.wrap || self.visual.is_some() {
            self.col = self.col.saturating_add_signed(dir);
            self.clamp();
            self.reveal_col();
        } else {
            self.hscroll = self.hscroll.saturating_add_signed(dir * HSTEP).min(self.hmax);
        }
    }

    fn line_edge(&mut self, end: bool) {
        if self.wrap || self.visual.is_some() {
            self.col = if end { usize::MAX } else { 0 };
            self.clamp();
            self.reveal_col();
        } else {
            self.hscroll = if end { self.hmax } else { 0 };
        }
    }

    fn move_by(&mut self, d: isize) {
        self.cursor = (self.cursor as isize + d)
            .clamp(0, self.lines.len().saturating_sub(1) as isize) as usize;
        self.clamp();
        self.snap_link();
    }

    fn snap_link(&mut self) {
        if self.visual.is_none() {
            if let Some(s) = self.lines.get(self.cursor).and_then(|l| link_spans(l).first().map(|s| s.0)) {
                self.col = s;
            }
        }
    }

    fn link_step(&mut self, dir: isize) -> bool {
        if self.visual.is_some() {
            return false;
        }
        let Some(spans) = self.lines.get(self.cursor).map(link_spans).filter(|s| s.len() >= 2) else { return false };
        let i = (cur_link(&spans, self.col) as isize + dir).clamp(0, spans.len() as isize - 1) as usize;
        self.col = spans[i].0;
        true
    }

    fn link_sel(&self, i: usize) -> Option<(usize, usize)> {
        if self.visual.is_some() || i != self.cursor {
            return None;
        }
        let spans = link_spans(&self.lines[i]);
        (!spans.is_empty()).then(|| {
            let s = &spans[cur_link(&spans, self.col)];
            (s.0, s.1)
        })
    }

    fn jump_link(&mut self, dir: isize) {
        let mut i = self.cursor as isize + dir;
        while i >= 0 && (i as usize) < self.lines.len() {
            if !self.lines[i as usize].links().is_empty() {
                self.cursor = i as usize;
                self.clamp();
                self.snap_link();
                self.reveal_col();
                return;
            }
            i += dir;
        }
    }

    fn resolve(&self, url: &str) -> Action {
        if url.contains("://") || url.starts_with("mailto:") {
            return Action::OpenUrl(url.into());
        }
        if let Some(a) = url.strip_prefix('#') {
            return Action::Jump(a.into());
        }
        let (file, frag) = match url.split_once('#') {
            Some((f, a)) => (f, Some(a.to_string())),
            None => (url, None),
        };
        let p = self.path.parent().unwrap_or(Path::new(".")).join(file);
        if is_doc(&p) && p.is_file() {
            Action::OpenFile(p, frag)
        } else {
            Action::OpenUrl(p.to_string_lossy().into_owned())
        }
    }

    fn open_menu(&mut self) {
        let Some(line) = self.lines.get(self.cursor) else {
            return;
        };
        let mut items = vec![];
        for url in line.links() {
            let a = self.resolve(&url);
            let label = match &a {
                Action::OpenUrl(u) if u.contains("://") || u.starts_with("mailto:") => {
                    format!("ブラウザで開く: {u}")
                }
                Action::OpenUrl(u) => format!("既定のアプリで開く: {u}"),
                Action::OpenFile(p, _) => format!("ファイルを表示: {}", p.display()),
                Action::Jump(a) => format!("見出しへ移動: #{a}"),
                Action::Copy(_) => unreachable!(),
            };
            items.push((label, a));
            items.push((format!("リンクをコピー: {url}"), Action::Copy(url)));
        }
        items.push(("行のテキストをコピー".into(), Action::Copy(line.text())));
        let mut state = ListState::default();
        state.select(Some(0));
        self.menu = Some(Menu { items, state });
    }

    fn run(&mut self, a: Action) {
        match a {
            Action::OpenUrl(u) => {
                self.status = match open::that(&u) {
                    Ok(_) => format!("開きました: {u}"),
                    Err(e) => format!("開けません: {e}"),
                }
            }
            Action::Copy(t) => {
                self.status = if copy(&t) {
                    "コピーしました".into()
                } else {
                    "クリップボードのコマンドがありません".into()
                }
            }
            Action::Jump(a) => self.jump_anchor(&a),
            Action::OpenFile(p, frag) => self.navigate(p, frag),
        }
    }

    fn jump_anchor(&mut self, a: &str) {
        let want = normalize_anchor(a);
        let found = self.doc.blocks.iter().position(|b| {
            b.anchor
                .as_deref()
                .is_some_and(|x| normalize_anchor(x) == want)
        });
        match found.and_then(|bi| self.lines.iter().position(|l| l.block == bi)) {
            Some(i) => {
                self.cursor = i;
                self.scroll = i;
                self.clamp();
            }
            None => self.status = format!("アンカーが見つかりません: #{a}"),
        }
    }

    fn navigate(&mut self, path: PathBuf, frag: Option<String>) {
        self.leave_insert();
        let previous = (self.cursor, self.scroll);
        if !self.show(path.clone(), None) {
            return;
        }
        let entry = &mut self.history[self.hist_idx];
        (entry.cursor, entry.scroll) = previous;
        self.history.truncate(self.hist_idx + 1);
        self.history.push(Entry { path, cursor: self.cursor, scroll: self.scroll });
        self.hist_idx += 1;
        if let Some(f) = frag {
            self.jump_anchor(&f);
        }
    }

    fn toggle_visual(&mut self, linewise: bool) {
        self.visual = match self.visual {
            Some((lw, ..)) if lw == linewise => None,
            Some((_, l, c)) => Some((linewise, l, c)),
            None => Some((linewise, self.cursor, self.col)),
        };
    }

    fn sel_range(&self, i: usize) -> Option<(usize, usize)> {
        let (linewise, al, ac) = self.visual?;
        let (lo, hi) = if (al, ac) <= (self.cursor, self.col) { ((al, ac), (self.cursor, self.col)) } else { ((self.cursor, self.col), (al, ac)) };
        if i < lo.0 || i > hi.0 {
            return None;
        }
        if linewise {
            return Some((0, usize::MAX));
        }
        Some((if i == lo.0 { lo.1 } else { 0 }, if i == hi.0 { hi.1 + 1 } else { usize::MAX }))
    }

    /// Copies the shown text of a character selection.
    fn yank(&mut self) {
        let Some((_, al, _)) = self.visual else { return };
        let mut out = vec![];
        for i in al.min(self.cursor)..=al.max(self.cursor) {
            let Some((a, b)) = self.sel_range(i) else { continue };
            let t: String = self.lines[i].segs.iter().flat_map(|s| s.text.chars()).skip(a).take(b.saturating_sub(a)).collect();
            out.push(t.trim_end().to_string());
        }
        self.visual = None;
        self.status = if copy(&out.join("\n")) { format!("{}行ヤンクしました", out.len()) } else { "クリップボードのコマンドがありません".into() };
    }

    fn install(&mut self, path: PathBuf, doc: Doc, cursor: usize, scroll: usize) {
        if let Some(t) = &mut self.tree {
            t.reveal(&path);
        }
        self.visual = None;
        self.col = 0;
        self.hscroll = 0;
        self.path = path;
        self.doc = doc;
        self.lines.clear();
        self.cursor = cursor;
        self.scroll = scroll;
        let w = self.width;
        self.width = 0;
        self.relayout(w);
        self.cursor = cursor.min(self.lines.len().saturating_sub(1));
        self.scroll = scroll;
        self.clamp();
    }

    fn travel(&mut self, delta: isize) {
        let target = self.hist_idx as isize + delta;
        if target < 0 || target as usize >= self.history.len() {
            return;
        }
        self.history[self.hist_idx].cursor = self.cursor;
        self.history[self.hist_idx].scroll = self.scroll;
        let e = &self.history[target as usize];
        let (path, position) = (e.path.clone(), (e.cursor, e.scroll));
        // a folder has no tab
        if !path.is_dir() && self.show(path, Some(position)) {
            self.hist_idx = target as usize;
        }
    }

    fn key(&mut self, k: KeyEvent) {
        if k.kind == KeyEventKind::Release {
            return;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(m) = &mut self.menu {
            let n = m.items.len();
            let cur = m.state.selected().unwrap_or(0);
            match k.code {
                KeyCode::Char('j') | KeyCode::Down => m.state.select(Some((cur + 1) % n)),
                KeyCode::Char('k') | KeyCode::Up => m.state.select(Some((cur + n - 1) % n)),
                KeyCode::Enter => {
                    let a = m.items[cur].1.clone();
                    self.menu = None;
                    self.run(a);
                }
                KeyCode::Esc | KeyCode::Char('q') => self.menu = None,
                _ => {}
            }
            return;
        }
        if self.help {
            if matches!(k.code, KeyCode::Char('?' | 'q') | KeyCode::Esc) {
                self.help = false;
            }
            return;
        }
        if self.confirm.is_some() {
            match k.code {
                KeyCode::Char('y') => self.apply_tree(),
                KeyCode::Char('n' | 'q') | KeyCode::Esc => self.confirm = None,
                _ => {}
            }
            return;
        }
        if let Some(s) = &mut self.settings {
            let step = s.key(k);
            return self.setting_step(step);
        }
        if self.closing {
            return self.closing_key(k.code);
        }
        // macOS terminals send ˙ and ¬ for Option+h/l unless Option is set to act as Alt
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let pane = match k.code {
            KeyCode::Char('h') if alt => Some(true),
            KeyCode::Char('l') if alt => Some(false),
            KeyCode::Char('˙') => Some(true),
            KeyCode::Char('¬') => Some(false),
            _ => None,
        };
        if let Some(tree) = pane
            && self.palette.is_none()
        {
            return self.focus_pane(tree);
        }
        if self.tree_focus && self.naming() {
            self.naming_key(k);
            return;
        }
        if let Some(mut palette) = self.palette.take() {
            let headings = self.headings();
            match palette.key(k, self.base(), &headings) {
                Step::Stay => self.palette = Some(palette),
                Step::Cancel => {}
                Step::Run(line) => self.command(&line),
            }
            return;
        }
        if ctrl && k.code == KeyCode::Char('w') {
            if let Some(i) = self.tab_index() {
                self.close_tab(i);
            }
            return;
        }
        if let Some(e) = self.editor.as_mut().filter(|_| self.insert) {
            if ctrl && k.code == KeyCode::Char('o') && e.idle() {
                self.palette = Some(Palette::default());
            } else if matches!(e.key(k), Outcome::Leave) {
                self.leave_insert();
            }
            return;
        }
        if matches!(k.code, KeyCode::Char(':' | ';')) {
            self.palette = Some(Palette::default());
            return;
        }
        if ctrl && k.code == KeyCode::Char('s') {
            self.save();
            return;
        }
        self.status.clear();
        match k.code {
            KeyCode::Char('i') if !ctrl && !self.tree_focus => {
                self.edit();
                return;
            }
            KeyCode::Char('?') => {
                self.help = true;
                return;
            }
            KeyCode::Char('e') if self.tree.is_some() => {
                self.tree_visible = !self.tree_visible;
                self.tree_focus = self.tree_visible;
                return;
            }
            KeyCode::Char('H') => return self.step_tab(-1),
            KeyCode::Char('L') => return self.step_tab(1),
            _ => {}
        }
        if self.tree_focus {
            self.tree_key(k);
            return;
        }
        let page = self.height.max(2) as isize;
        // a character selection yanks what is shown; everything else works on file lines
        if k.code == KeyCode::Char('y') && self.visual.is_some_and(|v| !v.0) {
            return self.yank();
        }
        if self.operator_key(k) {
            return;
        }

        match k.code {
            KeyCode::Char('q') => self.quit_unless_dirty(),
            KeyCode::Char('c') if ctrl => self.quit_unless_dirty(),
            KeyCode::Char('o') if ctrl => self.travel(-1),
            KeyCode::Char('i') if ctrl => self.travel(1),
            KeyCode::Tab => self.travel(1),
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1),
            KeyCode::Esc => self.visual = None,
            KeyCode::Char('v') => self.toggle_visual(false),
            KeyCode::Char('V') => self.toggle_visual(true),
            KeyCode::Char('h') | KeyCode::Left => self.horizontal(-1),
            KeyCode::Char('l') | KeyCode::Right => self.horizontal(1),
            KeyCode::Char('0') => self.line_edge(false),
            KeyCode::Char('$') => self.line_edge(true),
            KeyCode::Char('w') => self.toggle_wrap(),
            KeyCode::Char('n') => self.jump_link(1),
            KeyCode::Char('N') => self.jump_link(-1),
            KeyCode::Char('d') if ctrl => self.move_by(page / 2),
            KeyCode::Char('u') if ctrl => self.move_by(-page / 2),
            KeyCode::Char(' ') => match self.lines.get(self.cursor).and_then(|l| link_at(l, self.col)) {
                Some(url) => {
                    let act = self.resolve(&url);
                    self.run(act);
                }
                None => self.move_by(page),
            },
            KeyCode::PageDown => self.move_by(page),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::Char('g') | KeyCode::Home => self.move_by(isize::MIN / 2),
            KeyCode::Char('G') | KeyCode::End => self.move_by(isize::MAX / 2),
            KeyCode::Enter => self.open_menu(),
            _ => {}
        }
    }

    fn naming_key(&mut self, k: KeyEvent) {
        let Some(t) = &mut self.tree else { return };
        let Some(n) = &mut t.naming else { return };
        let before = n.text[..n.cursor].chars().next_back().map_or(0, char::len_utf8);
        let after = n.text[n.cursor..].chars().next().map_or(0, char::len_utf8);
        match k.code {
            KeyCode::Esc | KeyCode::Enter => {
                if let Some(problem) = t.finish_naming() {
                    self.status = problem.into();
                }
            }
            KeyCode::Left => n.cursor -= before,
            KeyCode::Right => n.cursor += after,
            KeyCode::Home => n.cursor = 0,
            KeyCode::End => n.cursor = n.text.len(),
            KeyCode::Backspace if before > 0 => {
                n.cursor -= before;
                n.text.remove(n.cursor);
            }
            KeyCode::Delete if after > 0 => {
                n.text.remove(n.cursor);
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                n.text.insert(n.cursor, c);
                n.cursor += c.len_utf8();
            }
            _ => {}
        }
    }

    fn confirm_tree(&mut self) {
        let Some(t) = &self.tree else { return };
        let changes = t.summary();
        if changes.is_empty() {
            self.status = "適用する変更はありません".into();
        } else if (0..self.tabs.len()).any(|i| self.tab_dirty(i) && t.pending.touches(&self.tabs[i].path)) {
            self.status = "編集中の文書が変更対象です。先に :w で保存してください".into();
        } else {
            self.confirm = Some(changes);
        }
    }

    /// Applies the tree edits and follows the open document to its new place.
    fn apply_tree(&mut self) {
        self.confirm = None;
        let Some(t) = &mut self.tree else { return };
        let Some(home) = std::env::var_os("HOME") else {
            self.status = "HOME がないためゴミ箱を作れません".into();
            return;
        };
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let trash = PathBuf::from(home).join(".local/share/tdr/trash").join(stamp.to_string());
        let pending = t.pending.clone();
        let result = t.apply(&trash);
        for entry in &mut self.history {
            entry.path = pending.renamed(&entry.path);
        }
        let open = self.tab_index();
        for tab in &mut self.tabs {
            if pending.touches(&tab.path) {
                tab.path = pending.renamed(&tab.path);
                tab.editor = None;
            }
        }
        if pending.touches(&self.path) {
            self.editor = None;
            self.path = pending.renamed(&self.path);
        }
        self.tabs.retain(|t| t.path.exists());
        if self.path.exists() {
            match load(&self.path) {
                Ok(doc) if !self.dirty() => self.install(self.path.clone(), doc, self.cursor, self.scroll),
                Ok(_) => {}
                Err(e) => self.status = e,
            }
        } else {
            self.show_neighbour(open.unwrap_or(0));
        }
        self.status = result.err().unwrap_or_else(|| "変更を適用しました".into());
    }

    fn open_tree_file(&mut self, p: PathBuf) {
        self.navigate(p, None);
        self.tree_focus = false;
    }

    fn tree_activate(&mut self, toggle_only: bool) {
        let Some((p, dir)) = self
            .tree
            .as_ref()
            .and_then(|t| t.selected())
            .filter(|e| e.new.is_none())
            .map(|e| (e.path.clone(), e.is_dir))
        else {
            return;
        };
        if dir {
            if let Some(t) = &mut self.tree {
                t.toggle();
            }
        } else if !toggle_only {
            self.open_tree_file(p);
        }
    }

    fn tree_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let Some(t) = &mut self.tree else { return };
        let page = self.height.max(2) as isize;
        let delete = std::mem::take(&mut self.pending_d);
        match k.code {
            KeyCode::Char('q') => self.quit_unless_dirty(),
            KeyCode::Char('c') if ctrl => self.quit_unless_dirty(),
            KeyCode::Char('i') if !ctrl => t.start_naming(false),
            KeyCode::Char('a') => t.start_naming(true),
            KeyCode::Char('o') if !ctrl => t.create(),
            KeyCode::Char('d') if !ctrl && delete => t.delete(),
            KeyCode::Char('d') if !ctrl => self.pending_d = true,
            KeyCode::Char('u') if !ctrl => t.undo(),
            KeyCode::Char(' ') => self.confirm_tree(),
            KeyCode::Char('o') if ctrl => self.travel(-1),
            KeyCode::Tab => self.travel(1),
            KeyCode::Char('j') | KeyCode::Down => t.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => t.move_by(-1),
            KeyCode::Char('d') if ctrl => t.move_by(page / 2),
            KeyCode::Char('u') if ctrl => t.move_by(-page / 2),
            KeyCode::Char('g') | KeyCode::Home => t.move_by(isize::MIN / 2),
            KeyCode::Char('G') | KeyCode::End => t.move_by(isize::MAX / 2),
            KeyCode::Enter => self.tree_activate(false),
            KeyCode::Char('l') | KeyCode::Right => {
                if t.selected().is_some_and(|e| e.is_dir) {
                    t.set_expanded(true);
                } else {
                    self.tree_activate(false);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if t.selected().is_some_and(|e| e.is_dir && t.is_open(&e.path)) {
                    t.set_expanded(false);
                } else {
                    t.select_parent();
                }
            }
            _ => {}
        }
    }

    fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        if let Some(s) = &mut self.settings {
            let step = s.mouse(kind, col, row);
            return self.setting_step(step);
        }
        if self.help {
            if matches!(kind, MouseEventKind::Down(_)) {
                self.help = false;
            }
            return;
        }
        if self.palette.is_some() {
            if matches!(kind, MouseEventKind::Down(_)) {
                self.palette = None;
            }
            return;
        }
        if self.confirm.is_some() || self.closing {
            return;
        }
        let top = u16::from(!self.tabs.is_empty());
        if row < top {
            if matches!(kind, MouseEventKind::Down(MouseButton::Left))
                && let Some((i, close)) = tabs::hit(&self.tab_hits, col)
            {
                if close {
                    self.close_tab(i);
                } else {
                    self.show(self.tabs[i].path.clone(), None);
                }
            }
            return;
        }
        if self.insert && col < self.tree_w && matches!(kind, MouseEventKind::Down(_)) {
            self.leave_insert();
        }
        if let Some(e) = self.editor.as_mut().filter(|_| self.insert && col >= self.tree_w) {
            e.mouse(kind, col, row);
            return;
        }
        if let Some(m) = &self.menu {
            if let MouseEventKind::Down(MouseButton::Left) = kind {
                let a = self.menu_area;
                let inside =
                    col > a.x && col + 1 < a.x + a.width && row > a.y && row + 1 < a.y + a.height;
                let idx = row.saturating_sub(a.y + 1) as usize;
                match (inside, m.items.get(idx)) {
                    (true, Some((_, act))) => {
                        let act = act.clone();
                        self.menu = None;
                        self.run(act);
                    }
                    (true, None) => {}
                    _ => self.menu = None,
                }
            }
            return;
        }
        if self.tree.is_some() && col < self.tree_w {
            self.tree_focus = true;
            let Some(t) = &mut self.tree else { return };
            if matches!(kind, MouseEventKind::Down(_)) && let Some(problem) = t.finish_naming() {
                self.status = problem.into();
            }
            match kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let i = t.scroll + usize::from(row - top);
                    if i < t.entries.len() {
                        t.sel = i;
                        self.tree_activate(false);
                    }
                }
                MouseEventKind::ScrollDown => {
                    t.scroll = (t.scroll + 3).min(t.entries.len().saturating_sub(1))
                }
                MouseEventKind::ScrollUp => t.scroll = t.scroll.saturating_sub(3),
                _ => {}
            }
            return;
        }
        if self.tree.is_some() {
            self.tree_focus = false;
        }
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let row = usize::from(row - top);
                let i = self.scroll + row;
                if row < self.height && i < self.lines.len() {
                    self.cursor = i;
                    let x = (col - self.tree_w) as usize;
                    let (ci, link) = hit(&self.lines[i], x.saturating_sub(self.gutter + 1) + self.shift(&self.lines[i]));
                    self.col = ci;
                    self.clamp();
                    if let Some(url) = link.filter(|_| x > self.gutter) {
                        let act = self.resolve(&url);
                        self.run(act);
                    }
                }
            }
            MouseEventKind::ScrollDown => {
                self.scroll = (self.scroll + 3).min(self.lines.len().saturating_sub(1))
            }
            MouseEventKind::ScrollUp => self.scroll = self.scroll.saturating_sub(3),
            MouseEventKind::ScrollRight => self.hscroll = (self.hscroll + 3).min(self.hmax),
            MouseEventKind::ScrollLeft => self.hscroll = self.hscroll.saturating_sub(3),
            _ => {}
        }
    }

    fn draw_tree(&mut self, f: &mut Frame, area: Option<Rect>) {
        let (Some(t), Some(ta)) = (&mut self.tree, area) else { return };
        t.keep_visible(ta.height as usize);
        let inner = ta.width.saturating_sub(1) as usize;
        let mut cursor = None;
        let rows: Vec<Line> = t
            .entries
            .iter()
            .enumerate()
            .skip(t.scroll)
            .take(ta.height as usize)
            .map(|(i, e)| {
                let icon = match e.is_dir {
                    true if e.new.is_none() && t.is_open(&e.path) => "▾ ",
                    true => "▸ ",
                    false => "  ",
                };
                let naming = t.naming.as_ref().filter(|_| i == t.sel);
                let name = naming.map_or_else(|| t.name(e), |n| n.text.clone());
                let mark = if t.is_deleted(e) {
                    "- "
                } else if e.new.is_some() {
                    "+ "
                } else if t.is_renamed(e) {
                    "~ "
                } else {
                    ""
                };
                let lead = format!("{}{icon}{mark}", "  ".repeat(e.depth));
                if let Some(n) = naming {
                    let x = (lead.width() + n.text[..n.cursor].width()).min(inner.saturating_sub(1));
                    cursor = Some((ta.x + x as u16, ta.y + (i - t.scroll) as u16));
                }
                let mut text = format!("{lead}{name}");
                let w = text.width();
                text.push_str(&" ".repeat(inner.saturating_sub(w)));
                let mut st = if e.is_dir { Style::default().fg(Color::Cyan) } else { Style::default() };
                if e.path == self.path {
                    st = st.fg(Color::Yellow).add_modifier(Modifier::BOLD);
                }
                st = match mark {
                    "- " => st.fg(Color::Red).add_modifier(Modifier::CROSSED_OUT),
                    "+ " => st.fg(Color::Green),
                    "~ " => st.fg(Color::Magenta),
                    _ => st,
                };
                if i == t.sel {
                    st = st.bg(if self.tree_focus { Color::Rgb(70, 90, 140) } else { Color::Rgb(50, 52, 64) });
                }
                Line::styled(text, st)
            })
            .collect();
        let border = if self.tree_focus { Color::Cyan } else { Color::DarkGray };
        let block = Block::default().borders(Borders::RIGHT).border_style(Style::default().fg(border));
        f.render_widget(Paragraph::new(rows).block(block), ta);
        if let Some(position) = cursor.filter(|_| self.tree_focus) {
            f.set_cursor_position(position);
        }
    }

    fn draw(&mut self, f: &mut Frame) {
        let top = u16::from(!self.tabs.is_empty());
        let [line, body, bar] =
            Layout::vertical([Constraint::Length(top), Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        let dirty: Vec<bool> = (0..self.tabs.len()).map(|i| self.tab_dirty(i)).collect();
        self.tab_hits = tabs::draw(f, line, &self.tabs, self.tab_index(), &dirty);
        let (tarea, docr) = if self.tree.is_some() && self.tree_visible {
            let tw = (body.width / 3).clamp(12, 32).min(body.width);
            let [a, b] =
                Layout::horizontal([Constraint::Length(tw), Constraint::Min(1)]).areas(body);
            (Some(a), b)
        } else {
            (None, body)
        };
        self.tree_w = tarea.map_or(0, |a| a.width);
        if let Some(e) = self.editor.as_mut().filter(|_| self.insert) {
            e.draw(f, docr);
            mode_bar(f, bar, ("INSERT", Color::Green), e.status_line());
            self.draw_tree(f, tarea);
            self.draw_overlays(f);
            return;
        }
        self.height = docr.height as usize;
        let digits = |n: usize| n.max(1).to_string().len() + 1;
        let text_width = |g: usize| (docr.width as usize).saturating_sub(g + 1).max(10);
        let mut gutter = digits(self.lines.len());
        self.relayout(text_width(gutter));
        // the line count is only known after layout, so a wider number column needs one more pass
        if digits(self.lines.len()) != gutter {
            gutter = digits(self.lines.len());
            self.relayout(text_width(gutter));
        }
        self.gutter = gutter;
        let view = (docr.width as usize).saturating_sub(gutter + 1);
        self.hmax = if self.wrap {
            0
        } else {
            let widest = self.lines.iter().map(|l| l.segs.iter().map(|s| s.text.width()).sum()).max().unwrap_or(0);
            usize::saturating_sub(widest, view)
        };
        self.hscroll = self.hscroll.min(self.hmax);
        let sel_gutter = Style::default()
            .bg(Color::Rgb(58, 62, 78))
            .fg(Color::Rgb(200, 200, 215));
        let num = Style::default().fg(Color::DarkGray);
        let rows: Vec<Line> = self
            .lines
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(self.height)
            .map(|(i, l)| {
                let sel = self.sel_range(i).or_else(|| self.link_sel(i));
                let n = format!("{:>w$} ", i + 1, w = gutter - 1);
                let mut spans = vec![
                    Span::styled(n, if i == self.cursor || sel.is_some() { sel_gutter } else { num }),
                    Span::raw(" "),
                ];
                let cur = (self.visual.is_some() && i == self.cursor).then_some(self.col);
                match l.big {
                    Some((image, row)) => spans.push(doc::image_span(image, row)),
                    None => spans.extend(skip_columns(spans_for(l, sel, cur, Color::Rgb(70, 76, 110)), self.shift(l))),
                }
                if let Some(bg) = l.bg {
                    let used: usize = l.segs.iter().map(|s| s.text.width()).sum();
                    let pad = view.saturating_sub(used.saturating_sub(self.shift(l)));
                    spans.push(Span::styled(" ".repeat(pad), Style::default().bg(bg)));
                }
                Line::from(spans)
            })
            .collect();
        f.render_widget(Paragraph::new(rows), docr);

        self.draw_tree(f, tarea);

        let mark = if self.dirty() { "●未保存  " } else { "" };
        let status = if self.status.is_empty() {
            format!(
                " {mark}{}  {}/{}  [Enter]操作 [Space]遷移 [n/N]リンク [v/V]選択 [y]ヤンク [H/L]タブ [⌥h/l]ペイン [w]折返し [i]編集 [?]ヘルプ [q]終了",
                self.path.display(),
                self.cursor + 1,
                self.lines.len()
            )
        } else {
            format!(" {mark}{}", self.status)
        };
        let status = if self.tree_focus && self.status.is_empty() {
            format!(" {mark}[i/a]名前 [o]追加 [dd]削除 [u]取消 [Space]適用 [l]開く [⌥l]文書へ")
        } else {
            status
        };
        let mode = if self.tree_focus && self.naming() {
            ("INSERT", Color::Green)
        } else if self.visual.is_some() {
            ("VISUAL", Color::Magenta)
        } else {
            ("NORMAL", Color::Blue)
        };
        let status = if self.closing { " 未保存のタブです  s: 保存して閉じる  d: 破棄して閉じる  Esc: 戻る".into() } else { status };
        mode_bar(f, bar, mode, status);

        if let Some(m) = &mut self.menu {
            let w = (m.items.iter().map(|(l, _)| l.width()).max().unwrap_or(10) as u16 + 6)
                .min(docr.width);
            let h = (m.items.len() as u16 + 2).min(docr.height);
            let area = Rect::new(
                docr.x + (docr.width - w) / 2,
                docr.y + (docr.height - h) / 2,
                w,
                h,
            );
            self.menu_area = area;
            let items: Vec<ListItem> = m
                .items
                .iter()
                .map(|(l, _)| ListItem::new(l.clone()))
                .collect();
            let list = List::new(items)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" 操作 (Enter/クリック 実行 / Esc 閉じる) "),
                )
                .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
                .highlight_symbol("▶ ");
            doc::clear_popup(f, area);
            f.render_stateful_widget(list, area, &mut m.state);
        }

        self.draw_overlays(f);
    }

    fn draw_overlays(&mut self, f: &mut Frame) {
        if let Some(s) = &mut self.settings {
            s.draw(f);
        }
        if let Some(changes) = &self.confirm {
            let area = f.area();
            let room = usize::from(area.height.saturating_sub(6));
            let mut text: Vec<Line> = changes.iter().take(room).map(|c| Line::raw(format!(" {c}"))).collect();
            if changes.len() > room {
                text.push(Line::raw(format!(" 他 {} 件", changes.len() - room)));
            }
            text.push(Line::raw(""));
            text.push(Line::raw(" 削除はゴミ箱 ~/.local/share/tdr/trash へ移動"));
            let w = (text.iter().map(Line::width).max().unwrap_or(0) as u16 + 4).max(36).min(area.width);
            let h = (text.len() as u16 + 2).min(area.height);
            let popup = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
            let block = Block::default().borders(Borders::ALL).title(" 適用しますか? (y / n) ");
            crate::doc::clear_popup(f, popup);
            f.render_widget(Paragraph::new(text).block(block), popup);
        }
        if let Some(p) = &self.palette {
            p.draw(f, self.base(), &self.headings());
        }
        if self.help {
            let area = f.area();
            let w = (HELP.iter().map(|l| l.width()).max().unwrap_or(0) as u16 + 4).min(area.width);
            let h = (HELP.len() as u16 + 2).min(area.height);
            let popup = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
            let text: Vec<Line> = HELP.iter().map(|l| Line::raw(format!(" {l}"))).collect();
            let block = Block::default().borders(Borders::ALL).title(" ヘルプ (? / Esc / q で閉じる) ");
            crate::doc::clear_popup(f, popup);
            f.render_widget(Paragraph::new(text).block(block), popup);
        }
    }
}

fn run(term: &mut DefaultTerminal, mut app: App) -> std::io::Result<()> {
    let mut last = None;
    while !app.quit {
        // wide chars make ratatui's diff drift from the terminal when the pane layout changes
        let overlay = (app.menu.is_some(), app.help, app.confirm.is_some(), app.closing, app.tabs.len());
        let tree = app.tree.as_ref().map(|t| (t.sel, t.scroll, t.entries.len(), t.naming.as_ref().map(|n| n.text.clone())));
        let editing = app.editor.as_ref().filter(|_| app.insert).map(|e| (e.sel, e.scroll));
        let command = app.palette.as_ref().map(|p| (p.input.clone(), p.selected));
        let settings = app.settings.as_ref().map(|s| (s.selected, s.input.clone(), s.config.clone()));
        let sig = (settings, tree, command, app.tree_visible, app.path.clone(), overlay, term.size()?, app.cursor, app.scroll, app.hscroll, app.wrap, editing);
        if last.as_ref() != Some(&sig) {
            term.clear()?;
            last = Some(sig);
        }
        // layout happens while drawing, so images it created are sent and the frame redrawn once
        term.draw(|f| app.draw(f))?;
        if heading::flush(&mut std::io::stdout())? {
            term.clear()?;
            term.draw(|f| app.draw(f))?;
        }
        match event::read()? {
            Event::Key(k) => app.key(k),
            Event::Mouse(m) => app.mouse(m.kind, m.column, m.row),
            Event::Paste(s) => {
                if let Some(settings) = &mut app.settings {
                    settings.paste(&s);
                } else if let Some(e) = app.editor.as_mut().filter(|_| app.insert) {
                    e.paste(&s);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn step(cmd: &mut Command) -> bool {
    eprintln!("$ {cmd:?}");
    cmd.status().is_ok_and(|s| s.success())
}

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

fn self_update() -> i32 {
    let explicit = std::env::var_os("TDR_DIR").map(PathBuf::from);
    let required = explicit.is_some();
    let dir = explicit
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Development/tui_doc_reader")))
        .unwrap_or_default();
    let mut install = Command::new("cargo");
    install.arg("install");
    let ok = if dir.join(".git").is_dir() {
        step(Command::new("git").arg("-C").arg(&dir).args(["pull", "--ff-only"]))
            && step(install.arg("--path").arg(&dir).args(["--locked", "--force"]))
    } else if required {
        eprintln!("clone not found: {} (check TDR_DIR)", dir.display());
        false
    } else {
        step(install.args(["--git", REPOSITORY, "--locked", "--force"]))
    };
    i32::from(!ok)
}

fn main() -> std::io::Result<()> {
    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: tdr <file.md|file.adoc|dir> | tdr config | tdr update | tdr icons add <name> | tdr completions zsh | tdr -v");
        std::process::exit(2);
    };
    if arg == "-v" || arg == "--version" {
        let commit = env!("TDR_COMMIT");
        let commit = if commit.is_empty() { String::new() } else { format!(" ({commit})") };
        println!("tdr {}{commit}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if arg == "icons" {
        let args: Vec<String> = std::env::args().skip(2).collect();
        let ("add", Some(name)) = (args.first().map_or("", String::as_str), args.get(1)) else {
            eprintln!("usage: tdr icons add <name>   (e.g. logos)");
            std::process::exit(2);
        };
        match mermaid::add_icons(name).map(|p| p.display().to_string()) {
            Ok(path) => println!("追加しました: {path}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if arg == "completions" {
        if std::env::args().nth(2).as_deref() != Some("zsh") {
            eprintln!("usage: tdr completions zsh");
            std::process::exit(2);
        }
        print!("{}", completion::ZSH);
        return Ok(());
    }
    if arg == "update" {
        std::process::exit(self_update());
    }
    if arg == "config" {
        if let Some(notice) = completion::auto_setup() {
            eprintln!("{notice}");
        }
        return settings::run();
    }
    let path = std::fs::canonicalize(&arg).unwrap_or_else(|_| PathBuf::from(&arg));
    let mut app = match App::new(path) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let (config, warning) = config::load();
    let (images, diagrams, through_nvim) = (config.images, config.mermaid_image, config.nvim_images);
    let font = config.heading_font.clone();
    mermaid::set_style(&config.mermaid_theme, &config.mermaid_colors);
    app.apply(config);
    app.status = warning.or_else(completion::auto_setup).unwrap_or_default();
    let mut term = ratatui::init();
    // prepared even when off, so the settings screen can turn it on
    heading::set_enabled(images);
    heading::set_diagrams(diagrams);
    if let Some(message) = heading::init(font.as_deref(), through_nvim).filter(|_| images) {
        app.status = message;
    }
    execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let res = run(&mut term, app);
    heading::cleanup(&mut std::io::stdout())?;
    execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste)?;
    ratatui::restore();
    res
}

fn skip_columns(spans: Vec<Span<'static>>, mut skip: usize) -> Vec<Span<'static>> {
    let mut out = vec![];
    for span in spans {
        if skip == 0 {
            out.push(span);
            continue;
        }
        let mut chars = span.content.chars();
        let mut cut_wide = 0;
        while skip > 0 {
            let Some(c) = chars.next() else { break };
            let w = c.width().unwrap_or(0);
            cut_wide = w.saturating_sub(skip);
            skip = skip.saturating_sub(w);
        }
        // a half-hidden wide char leaves blank cells so columns stay aligned
        let text = format!("{}{}", " ".repeat(cut_wide), chars.as_str());
        out.push(Span::styled(text, span.style));
    }
    out
}

const HSTEP: isize = 8;

const HELP: &[&str] = &[
    "j / k, ↑ / ↓     行移動",
    "g / G            先頭 / 末尾",
    "Ctrl+d / Ctrl+u  半ページ移動",
    "PageUp / Down    ページ移動",
    "h / l, ← / →     リンク選択・横移動",
    "0 / $            行頭 / 行末、左端 / 右端",
    "w                画面内に収める / 横スクロール",
    "n / N            次 / 前のリンク行",
    "Space            リンクへ移動 (なければページ送り)",
    "Enter            操作リスト",
    "Ctrl+o / Ctrl+i  戻る / 進む",
    "v / V, y / d     選択 (文字 / 行), コピー / 削除",
    "dd / yy / p P    行の削除 / コピー / 貼り付け",
    "o O / A I / cc   行を追加 / 行末・行頭から / 書き直して INSERT",
    "u / Ctrl+r       元に戻す / やり直し",
    "3dd, 5j          回数指定",
    "e                ツリー表示の切り替え",
    "H / L            前 / 次のタブ",
    "Option+h / l     ツリー / 文書へ移動",
    "Ctrl+w, ×        タブを閉じる",
    ":config          設定画面 (シェルからは tdr config)",
    "i                INSERT (その行を編集、右ペインのみ)",
    ": / ;            コマンド (:w :q :wq :e! など、Tab で補完)",
    "Ctrl+s           保存",
    "q                終了",
    "",
    "── 左ペイン ──",
    "i / a            名前を編集 (Esc で確定)",
    "o                追加 (末尾 / でフォルダ)",
    "dd / u           削除予定 / 取り消し",
    "Space            変更を確認して適用",
    "",
    "── INSERT ──",
    "Esc              NORMAL へ",
    "Ctrl+o           コマンド",
    "Enter            新しいブロック / リストや表の行を継続",
    "Alt+Enter        ブロック内で改行",
    "/                挿入 (/h1 /table /link など)",
    "Ctrl+k           リンクの挿入・編集",
    "Ctrl+/           ソース表示の切り替え",
    "Tab / Shift+Tab  次 / 前のセル、リストを深く / 浅く",
    "## [] \" ``` ---  行頭で入力して Space で変換",
    "Ctrl+t           チェックの切り替え",
    "Alt+↑↓           ブロックを移動",
    "Ctrl+s           保存",
    "Ctrl+z / Ctrl+y  元に戻す / やり直し",
    "",
    "設定: ~/.config/tdr/config.toml",
    "  wrap = true    起動時に画面内に収める",
    "  tree = false   ファイルを開くときにツリーを表示",
    "  insert_numbers = true  INSERT 中に行番号を表示",
];

const UNSAVED: &str = "未保存の変更があります (:w で保存 / :q! で破棄して終了 / :e! で読み直す)";

fn mode_bar(f: &mut Frame, area: Rect, (mode, color): (&str, Color), text: String) {
    let badge = Style::default().bg(color).fg(Color::Black).add_modifier(Modifier::BOLD);
    let line = Line::from(vec![Span::styled(format!(" {mode} "), badge), Span::raw(text)]);
    f.render_widget(Paragraph::new(line).style(status_style()), area);
}

fn status_style() -> Style {
    Style::default().bg(Color::Rgb(40, 40, 50)).fg(Color::Gray)
}

fn nchars(l: &DLine) -> usize {
    l.segs.iter().map(|s| s.text.chars().count()).sum()
}

fn hit(l: &DLine, x: usize) -> (usize, Option<String>) {
    let (mut at, mut idx) = (0, 0);
    for s in &l.segs {
        let w = s.text.width();
        if x < at + w {
            let mut cw = at;
            for (k, c) in s.text.chars().enumerate() {
                cw += c.width().unwrap_or(0);
                if x < cw {
                    return (idx + k, s.link.clone());
                }
            }
        }
        at += w;
        idx += s.text.chars().count();
    }
    (idx.saturating_sub(1), None)
}

fn link_at(l: &DLine, col: usize) -> Option<String> {
    let mut idx = 0;
    for s in &l.segs {
        let n = s.text.chars().count();
        if col < idx + n {
            if s.link.is_some() {
                return s.link.clone();
            }
            break;
        }
        idx += n;
    }
    l.links().into_iter().next()
}

fn spans_for(l: &DLine, sel: Option<(usize, usize)>, cur: Option<usize>, hl: Color) -> Vec<Span<'static>> {
    let mut out = vec![];
    let mut idx = 0usize;
    for s in &l.segs {
        let mut base = s.style;
        if let Some(bg) = l.bg {
            base = base.bg(bg);
        }
        let style_of = |f: u8| {
            let mut st = base;
            if f & 1 != 0 {
                st = st.bg(hl);
            }
            if f & 2 != 0 {
                st = st.add_modifier(Modifier::REVERSED);
            }
            st
        };
        let mut run = String::new();
        let mut flag = 0u8;
        for c in s.text.chars() {
            let f = (sel.is_some_and(|(a, b)| idx >= a && idx < b) as u8) | ((cur == Some(idx)) as u8) << 1;
            if f != flag && !run.is_empty() {
                out.push(Span::styled(std::mem::take(&mut run), style_of(flag)));
            }
            flag = f;
            run.push(c);
            idx += 1;
        }
        if !run.is_empty() {
            out.push(Span::styled(run, style_of(flag)));
        }
    }
    out
}

fn link_spans(l: &DLine) -> Vec<(usize, usize, String)> {
    let mut out: Vec<(usize, usize, String)> = vec![];
    let mut idx = 0;
    for s in &l.segs {
        let n = s.text.chars().count();
        if let Some(u) = &s.link {
            match out.last_mut() {
                Some(last) if last.1 == idx && &last.2 == u => last.1 = idx + n,
                _ => out.push((idx, idx + n, u.clone())),
            }
        }
        idx += n;
    }
    out
}

fn cur_link(spans: &[(usize, usize, String)], col: usize) -> usize {
    spans.iter().rposition(|s| s.0 <= col).unwrap_or(0)
}
