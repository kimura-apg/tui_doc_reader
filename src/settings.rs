//! Settings screen for `:config` and `tdr config`; every change is written to the config file.

use std::path::PathBuf;

use ratatui::{
    Frame,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEventKind},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::config::{self, Config};
use crate::doc::{clear_popup, dim, spaces};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Wrap,
    Tree,
    Images,
    Mermaid,
    NvimImages,
    Theme,
    InsertNumbers,
    HeadingFont,
}

/// (section shown above the item, item, label, file key, explanation)
const ITEMS: [(&str, Key, &str, &str, &str); 8] = [
    ("表示", Key::Wrap, "画面内に折り返す", "wrap", "起動時の表示。OFF は横スクロール表示"),
    ("", Key::Tree, "開くときにツリーを表示", "tree", "ファイルを開いたときも左ペインを出す"),
    ("", Key::Images, "見出しを大きく表示", "images", "Ghostty / kitty で見出し 1〜3 を大きく描く"),
    ("", Key::Mermaid, "Mermaid を画像で表示", "mermaid", "Ghostty / kitty で画像にする。OFF は文字で描く (ascii)"),
    ("", Key::Theme, "Mermaid の配色", "mermaid_theme", "画像の配色。細かい色は設定ファイルの [mermaid_colors]"),
    ("", Key::NvimImages, "nvim 内でも画像 (実験的)", "nvim_images", "nvim の :terminal で外側へ直接送る。崩れることあり。次の起動から"),
    ("編集", Key::InsertNumbers, "INSERT の行番号", "insert_numbers", "INSERT 中も行番号を出す"),
    ("フォント", Key::HeadingFont, "見出しのフォント", "heading_font", "フォントファイルのパス。空なら自動。次の起動から反映"),
];

pub enum Step {
    Stay,
    Close,
    Changed(Key),
}

pub struct Settings {
    pub config: Config,
    path: Option<PathBuf>,
    pub selected: usize,
    /// font path being typed
    pub input: Option<String>,
    message: String,
    /// screen area of each item in the last draw
    rows: Vec<Rect>,
}

impl Settings {
    pub fn open() -> Self {
        let (config, warning) = config::load();
        Settings { config, path: config::path(), selected: 0, input: None, message: warning.unwrap_or_default(), rows: vec![] }
    }

    fn flag(config: &mut Config, key: Key) -> Option<&mut bool> {
        match key {
            Key::Wrap => Some(&mut config.wrap),
            Key::Tree => Some(&mut config.tree),
            Key::Images => Some(&mut config.images),
            Key::Mermaid => Some(&mut config.mermaid_image),
            Key::NvimImages => Some(&mut config.nvim_images),
            Key::InsertNumbers => Some(&mut config.insert_numbers),
            Key::HeadingFont | Key::Theme => None,
        }
    }

    /// Writes one value and adopts it only if the file took it. `None` removes the line.
    fn store(&mut self, name: &str, value: Option<String>, next: Config, key: Key) -> Step {
        let Some(path) = &self.path else {
            self.message = "HOME がないため保存できません".into();
            return Step::Stay;
        };
        match config::save(path, name, value.as_deref()) {
            Ok(()) => {
                self.config = next;
                self.message = "保存しました".into();
                Step::Changed(key)
            }
            Err(e) => {
                self.message = format!("保存できません: {e}");
                Step::Stay
            }
        }
    }

    fn change(&mut self, reset: bool) -> Step {
        let (_, key, _, name, _) = ITEMS[self.selected];
        let mut next = self.config.clone();
        let mut fallback = Config::default();
        if key == Key::Theme {
            let themes = crate::mermaid::THEMES;
            let at = themes.iter().position(|t| *t == next.mermaid_theme).unwrap_or(0);
            next.mermaid_theme = themes[if reset { 0 } else { (at + 1) % themes.len() }].to_string();
            let value = (!reset).then(|| format!("\"{}\"", next.mermaid_theme));
            return self.store(name, value, next, key);
        }
        let Some(flag) = Self::flag(&mut next, key) else {
            if reset {
                next.heading_font = None;
                return self.store(name, None, next, key);
            }
            self.input = Some(self.config.heading_font.clone().unwrap_or_default());
            return Step::Stay;
        };
        *flag = if reset { Self::flag(&mut fallback, key).is_some_and(|f| *f) } else { !*flag };
        let value = match key {
            Key::Mermaid if *flag => "\"image\"".into(),
            Key::Mermaid => "\"ascii\"".into(),
            _ => flag.to_string(),
        };
        self.store(name, Some(value), next, key)
    }

    fn input_key(&mut self, code: KeyCode, mut text: String) -> Step {
        match code {
            KeyCode::Esc => return Step::Stay,
            KeyCode::Enter => {
                let font = text.trim().to_string();
                // the config reader treats these as syntax
                if font.contains(['#', '"']) {
                    self.message = "# と \" を含むパスは指定できません".into();
                } else if !font.is_empty() && !std::path::Path::new(&font).is_file() {
                    self.message = "ファイルがありません".into();
                } else {
                    let mut next = self.config.clone();
                    next.heading_font = (!font.is_empty()).then(|| font.clone());
                    let value = next.heading_font.as_ref().map(|f| format!("\"{f}\""));
                    return self.store("heading_font", value, next, Key::HeadingFont);
                }
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) => text.push(c),
            _ => {}
        }
        self.input = Some(text);
        Step::Stay
    }

    pub fn key(&mut self, k: KeyEvent) -> Step {
        if let Some(text) = self.input.take() {
            return self.input_key(k.code, text);
        }
        self.message.clear();
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => return Step::Close,
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1) % ITEMS.len(),
            KeyCode::Char('k') | KeyCode::Up => self.selected = (self.selected + ITEMS.len() - 1) % ITEMS.len(),
            KeyCode::Char(' ' | 'l' | 'h') | KeyCode::Enter | KeyCode::Left | KeyCode::Right => return self.change(false),
            KeyCode::Char('r') => return self.change(true),
            _ => {}
        }
        Step::Stay
    }

    pub fn mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) -> Step {
        if kind != MouseEventKind::Down(MouseButton::Left) || self.input.is_some() {
            return Step::Stay;
        }
        let Some(i) = self.rows.iter().position(|r| r.contains((col, row).into())) else { return Step::Stay };
        self.selected = i;
        self.change(false)
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            input.push_str(text.trim());
        }
    }

    pub fn draw(&mut self, f: &mut Frame) {
        let screen = f.area();
        let width = screen.width.min(66);
        let inner = usize::from(width.saturating_sub(4));
        let mut lines: Vec<Line> = vec![];
        let mut at = vec![];
        for (i, &(section, key, label, _, _)) in ITEMS.iter().enumerate() {
            if !section.is_empty() {
                lines.push(Line::raw(""));
                lines.push(Line::styled(format!(" {section}"), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)));
            }
            let value = match Self::flag(&mut self.config.clone(), key) {
                Some(&mut true) => Span::styled("● ON ", Style::default().fg(Color::Green)),
                Some(&mut false) => Span::styled("○ OFF", dim()),
                None if key == Key::Theme => Span::styled(self.config.mermaid_theme.clone(), Style::default().fg(Color::Yellow)),
                None => {
                    let typed = self.input.as_ref().map(|t| format!("{t}▏"));
                    let text = typed.or_else(|| self.config.heading_font.clone()).unwrap_or_else(|| "(自動)".into());
                    // the end of a long path says which font it is
                    let room = inner.saturating_sub(label.width() + 6);
                    let mut tail = text.as_str();
                    while tail.width() > room {
                        tail = &tail[tail.chars().next().map_or(0, char::len_utf8)..];
                    }
                    Span::styled(tail.to_string(), Style::default().fg(Color::Yellow))
                }
            };
            let selected = i == self.selected;
            let back = if selected { Style::default().bg(Color::Rgb(58, 66, 100)) } else { Style::default() };
            let pad = inner.saturating_sub(3 + label.width() + value.content.width());
            at.push(lines.len() as u16);
            lines.push(
                Line::from(vec![
                    Span::styled(if selected { "▌ " } else { "  " }, Style::default().fg(Color::Cyan)),
                    Span::raw(label),
                    Span::raw(spaces(pad)),
                    value,
                    Span::raw(" "),
                ])
                .style(back),
            );
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("─".repeat(inner), dim()));
        lines.push(Line::raw(format!(" {}", ITEMS[self.selected].4)));
        lines.push(Line::styled(format!(" {}", self.message), Style::default().fg(Color::Yellow)));
        let file = self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        lines.push(Line::styled(format!(" {file}"), dim()));
        let keys = if self.input.is_some() { " Enter 確定  Esc 取消" } else { " j/k 選択  Space 切替  r 既定値  q 閉じる" };
        lines.push(Line::styled(keys, dim()));

        let height = (lines.len() as u16 + 2).min(screen.height);
        let popup = Rect::new((screen.width - width) / 2, (screen.height - height) / 2, width, height);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" 設定 (起動時の値) ");
        let area = block.inner(popup);
        // keep the selected item on screen when the terminal is short
        let scroll = (at[self.selected] + 1).saturating_sub(area.height);
        let area = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
        self.rows = at
            .iter()
            .map(|&y| if y >= scroll && y - scroll < area.height { Rect::new(area.x, area.y + y - scroll, area.width, 1) } else { Rect::default() })
            .collect();
        clear_popup(f, popup);
        f.render_widget(block, popup);
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), area);
    }
}

/// The screen on its own, for `tdr config`.
pub fn run() -> std::io::Result<()> {
    let mut settings = Settings::open();
    let mut term = ratatui::init();
    ratatui::crossterm::execute!(std::io::stdout(), event::EnableMouseCapture, event::EnableBracketedPaste)?;
    let result = loop {
        // wide characters make the diff drift, so every frame is drawn whole
        if let Err(e) = term.clear().and_then(|_| term.draw(|f| settings.draw(f)).map(|_| ())) {
            break Err(e);
        }
        let step = match event::read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => settings.key(k),
            Ok(Event::Mouse(m)) => settings.mouse(m.kind, m.column, m.row),
            Ok(Event::Paste(s)) => {
                settings.paste(&s);
                Step::Stay
            }
            Ok(_) => Step::Stay,
            Err(e) => break Err(e),
        };
        if matches!(step, Step::Close) {
            break Ok(());
        }
    };
    ratatui::crossterm::execute!(std::io::stdout(), event::DisableMouseCapture, event::DisableBracketedPaste)?;
    ratatui::restore();
    result
}
