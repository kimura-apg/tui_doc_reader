mod adoc;
mod adoc_pre;
mod adoc_table;
mod code;
mod config;
mod doc;
mod editor;
mod explorer;
mod heading;
mod md;
mod mermaid;
mod palette;
mod rich;
mod table;

use doc::{DLine, Doc, Kind, layout, normalize_anchor};
use editor::{Editor, Outcome};
use palette::{Palette, Step};
use explorer::{Tree, is_doc};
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

    fn edit(&mut self) {
        if self.path.is_dir() {
            return;
        }
        let reusable = self.editor.as_ref().is_some_and(|e| e.path == self.path && (e.dirty() || !e.stale()));
        if !reusable {
            match Editor::open(&self.path) {
                Ok(e) => self.editor = Some(e),
                Err(e) => return self.status = e,
            }
        }
        let Some(editor) = &mut self.editor else { return };
        editor.numbers = self.insert_numbers;
        editor.total = self.lines.len();
        editor.scroll = self.scroll;
        editor.status.clear();
        editor.select_line(self.cursor, self.width.max(10));
        self.visual = None;
        self.insert = true;
    }

    /// Shows the buffer, saved or not, at the place that was being typed.
    fn leave_insert(&mut self) {
        let Some(editor) = self.editor.as_mut().filter(|_| self.insert) else { return };
        self.insert = false;
        self.status = std::mem::take(&mut editor.status);
        let (line, scroll) = (editor.view_line(), editor.scroll);
        let doc = parse(&self.path, &editor.source.serialize());
        self.install(self.path.clone(), doc, line, scroll);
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

    fn quit_unless_dirty(&mut self) {
        if self.dirty() {
            self.notify(UNSAVED);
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
            "wq" | "x" => self.quit = self.save(),
            "e!" if arg.is_empty() => self.reload(),
            "e" | "e!" if self.dirty() && name == "e" => self.notify(UNSAVED),
            "e" | "e!" => {
                let target = self.base().join(arg);
                if !is_doc(&target) || !target.is_file() {
                    return self.notify(format!("開けるファイルではありません: {arg}"));
                }
                self.leave_insert();
                self.editor = None;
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
        (spans.len() >= 2).then(|| {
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
        if self.dirty() {
            return self.status = UNSAVED.into();
        }
        let doc = match load(&path) {
            Ok(d) => d,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        self.history[self.hist_idx].cursor = self.cursor;
        self.history[self.hist_idx].scroll = self.scroll;
        self.history.truncate(self.hist_idx + 1);
        self.history.push(Entry {
            path: path.clone(),
            cursor: 0,
            scroll: 0,
        });
        self.hist_idx += 1;
        self.install(path, doc, 0, 0);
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
        if self.dirty() {
            return self.status = UNSAVED.into();
        }
        let target = self.hist_idx as isize + delta;
        if target < 0 || target as usize >= self.history.len() {
            return;
        }
        self.history[self.hist_idx].cursor = self.cursor;
        self.history[self.hist_idx].scroll = self.scroll;
        self.hist_idx = target as usize;
        let e = &self.history[self.hist_idx];
        let (p, c, s) = (e.path.clone(), e.cursor, e.scroll);
        match load(&p) {
            Ok(d) => self.install(p, d, c, s),
            Err(e) => self.status = e,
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
        if let Some(mut palette) = self.palette.take() {
            let headings = self.headings();
            match palette.key(k, self.base(), &headings) {
                Step::Stay => self.palette = Some(palette),
                Step::Cancel => {}
                Step::Run(line) => self.command(&line),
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
            KeyCode::Char('H') => {
                self.tree_focus = self.tree.is_some() && self.tree_visible;
                return;
            }
            KeyCode::Char('L') => {
                self.tree_focus = false;
                return;
            }
            _ => {}
        }
        if self.tree_focus {
            self.tree_key(k);
            return;
        }
        let page = self.height.max(2) as isize;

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
            KeyCode::Char('y') if self.visual.is_some() => self.yank(),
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

    fn open_tree_file(&mut self, p: PathBuf) {
        self.navigate(p, None);
        self.tree_focus = false;
    }

    fn tree_activate(&mut self, toggle_only: bool) {
        let Some((p, dir)) = self
            .tree
            .as_ref()
            .and_then(|t| t.selected())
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
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('c') if ctrl => self.quit = true,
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
        if let Some(e) = self.editor.as_mut().filter(|_| self.insert) {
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
            match kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let i = t.scroll + row as usize;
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
                let i = self.scroll + row as usize;
                if (row as usize) < self.height && i < self.lines.len() {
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

    fn draw(&mut self, f: &mut Frame) {
        let [body, bar] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        if let Some(e) = self.editor.as_mut().filter(|_| self.insert) {
            e.draw(f, body);
            mode_bar(f, bar, ("INSERT", Color::Green), e.status_line());
            self.draw_overlays(f);
            return;
        }
        let (tarea, docr) = if self.tree.is_some() && self.tree_visible {
            let tw = (body.width / 3).clamp(12, 32).min(body.width);
            let [a, b] =
                Layout::horizontal([Constraint::Length(tw), Constraint::Min(1)]).areas(body);
            (Some(a), b)
        } else {
            (None, body)
        };
        self.tree_w = tarea.map_or(0, |a| a.width);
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

        if let (Some(t), Some(ta)) = (&mut self.tree, tarea) {
            t.keep_visible(ta.height as usize);
            let inner = ta.width.saturating_sub(1) as usize;
            let rows: Vec<Line> = t
                .entries
                .iter()
                .enumerate()
                .skip(t.scroll)
                .take(ta.height as usize)
                .map(|(i, e)| {
                    let name = e
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let icon = if e.is_dir {
                        if t.is_open(&e.path) { "▾ " } else { "▸ " }
                    } else {
                        "  "
                    };
                    let mut text = format!("{}{icon}{name}", "  ".repeat(e.depth));
                    let w = text.width();
                    text.push_str(&" ".repeat(inner.saturating_sub(w)));
                    let mut st = if e.is_dir {
                        Style::default().fg(Color::Cyan)
                    } else {
                        Style::default()
                    };
                    if e.path == self.path {
                        st = st.fg(Color::Yellow).add_modifier(Modifier::BOLD);
                    }
                    if i == t.sel {
                        st = st.bg(if self.tree_focus {
                            Color::Rgb(70, 90, 140)
                        } else {
                            Color::Rgb(50, 52, 64)
                        });
                    }
                    Line::styled(text, st)
                })
                .collect();
            let blk = Block::default()
                .borders(Borders::RIGHT)
                .border_style(Style::default().fg(if self.tree_focus {
                    Color::Cyan
                } else {
                    Color::DarkGray
                }));
            f.render_widget(Paragraph::new(rows).block(blk), ta);
        }

        let mark = if self.dirty() { "●未保存  " } else { "" };
        let status = if self.status.is_empty() {
            format!(
                " {mark}{}  {}/{}  [Enter]操作 [Space]遷移 [n/N]リンク [v/V]選択 [y]ヤンク [H/L]ペイン [w]折返し [i]編集 [?]ヘルプ [q]終了",
                self.path.display(),
                self.cursor + 1,
                self.lines.len()
            )
        } else {
            format!(" {mark}{}", self.status)
        };
        let mode = if self.visual.is_some() { ("VISUAL", Color::Magenta) } else { ("NORMAL", Color::Blue) };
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

    fn draw_overlays(&self, f: &mut Frame) {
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
        let overlay = (app.menu.is_some(), app.help);
        let editing = app.editor.as_ref().filter(|_| app.insert).map(|e| (e.sel, e.scroll));
        let command = app.palette.as_ref().map(|p| (p.input.clone(), p.selected));
        let sig = (command, app.tree_visible, app.path.clone(), overlay, term.size()?, app.cursor, app.scroll, app.hscroll, app.wrap, editing);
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
                if let Some(e) = app.editor.as_mut().filter(|_| app.insert) {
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
        eprintln!("usage: tdr <file.md|file.adoc|dir> | tdr update");
        std::process::exit(2);
    };
    if arg == "update" {
        std::process::exit(self_update());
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
    let images = config.images;
    let font = config.heading_font.clone();
    app.apply(config);
    app.status = warning.unwrap_or_default();
    let mut term = ratatui::init();
    if images && let Some(message) = heading::init(font.as_deref()) {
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
    "v / V, y         選択 (文字 / 行), ヤンク",
    "e                ツリー表示の切り替え",
    "H / L            ツリー / 文書へ移動",
    "i                INSERT (その行を編集)",
    ": / ;            コマンド (:w :q :wq :e! など、Tab で補完)",
    "Ctrl+s           保存",
    "q                終了",
    "",
    "── INSERT ──",
    "Esc              NORMAL へ",
    "Ctrl+o           コマンド",
    "Enter            新しいブロック / リストや表の行を継続",
    "Alt+Enter        ブロック内で改行",
    "/                挿入 (/h1 /table /link など)",
    "Ctrl+k           リンクの挿入・編集",
    "Ctrl+/           ソース表示の切り替え",
    "Tab / Shift+Tab  次 / 前のセル、リストの字下げ",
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
