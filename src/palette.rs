//! nvim-like command window with completion.

use std::path::Path;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::explorer::is_doc;

const COMMANDS: [(&str, &str); 16] = [
    ("w", "保存"),
    ("q", "終了"),
    ("q!", "変更を破棄して終了"),
    ("wq", "保存して終了"),
    ("x", "保存して終了"),
    ("qa", "終了"),
    ("qa!", "変更を破棄して終了"),
    ("e ", "ファイルを開く"),
    ("e!", "変更を破棄して読み直す"),
    ("edit", "編集モード"),
    ("toc ", "見出しへ移動"),
    ("wrap", "画面内に収める"),
    ("nowrap", "横スクロール"),
    ("tree", "ツリー表示の切り替え"),
    ("config", "設定"),
    ("help", "ヘルプ"),
];

const VISIBLE: usize = 8;

pub enum Step {
    Stay,
    Cancel,
    Run(String),
}

#[derive(Default)]
pub struct Palette {
    pub input: String,
    /// highlighted candidate; typing adopts it as the new input
    pub selected: Option<usize>,
}

fn files(typed: &str, base: &Path) -> Vec<String> {
    let cut = typed.rfind('/').map_or(0, |i| i + 1);
    let (dir, prefix) = typed.split_at(cut);
    let Ok(entries) = std::fs::read_dir(base.join(dir)) else { return vec![] };
    let mut out: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let hidden = name.starts_with('.') && !prefix.starts_with('.');
            let is_dir = e.path().is_dir();
            (name.starts_with(prefix) && !hidden && (is_dir || is_doc(&e.path())))
                .then(|| format!("{dir}{name}{}", if is_dir { "/" } else { "" }))
        })
        .collect();
    out.sort();
    out
}

impl Palette {
    /// (full command line, description)
    pub fn candidates(&self, base: &Path, headings: &[String]) -> Vec<(String, &'static str)> {
        if let Some(typed) = self.input.strip_prefix("e ") {
            return files(typed, base).into_iter().map(|f| (format!("e {f}"), "")).collect();
        }
        if let Some(typed) = self.input.strip_prefix("toc ") {
            let needle = typed.to_lowercase();
            return headings
                .iter()
                .filter(|h| h.to_lowercase().contains(&needle))
                .map(|h| (format!("toc {h}"), ""))
                .collect();
        }
        COMMANDS.iter().filter(|c| c.0.starts_with(&self.input)).map(|&(c, d)| (c.to_string(), d)).collect()
    }

    fn adopt(&mut self, candidates: &[(String, &str)]) {
        if let Some((c, _)) = self.selected.take().and_then(|i| candidates.get(i)) {
            self.input = c.clone();
        }
    }

    pub fn key(&mut self, k: KeyEvent, base: &Path, headings: &[String]) -> Step {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let candidates = self.candidates(base, headings);
        let n = candidates.len();
        let step = |from: Option<usize>, back: bool| match (from, back) {
            _ if n == 0 => None,
            (None, false) => Some(0),
            (None, true) => Some(n - 1),
            (Some(i), back) => Some((i + if back { n - 1 } else { 1 }) % n),
        };
        match k.code {
            KeyCode::Esc => return Step::Cancel,
            KeyCode::Char('c') if ctrl => return Step::Cancel,
            KeyCode::Tab if n == 1 => {
                self.selected = Some(0);
                self.adopt(&candidates);
            }
            KeyCode::Tab | KeyCode::Down => self.selected = step(self.selected, false),
            KeyCode::BackTab | KeyCode::Up => self.selected = step(self.selected, true),
            KeyCode::Enter => {
                // an exact command wins over longer ones sharing its prefix
                self.adopt(&candidates);
                let exact = COMMANDS.iter().any(|c| c.0 == self.input);
                if !exact && !self.input.contains(' ') && self.input.parse::<usize>().is_err() {
                    if let Some((first, _)) = candidates.first() {
                        self.input = first.clone();
                    }
                }
                // commands taking an argument wait for it
                if self.input.ends_with(' ') || self.input.starts_with("e ") && self.input.ends_with('/') {
                    return Step::Stay;
                }
                return Step::Run(self.input.clone());
            }
            KeyCode::Backspace => {
                self.adopt(&candidates);
                if self.input.pop().is_none() {
                    return Step::Cancel;
                }
            }
            KeyCode::Char(c) if !ctrl => {
                self.adopt(&candidates);
                self.input.push(c);
            }
            _ => {}
        }
        Step::Stay
    }

    pub fn draw(&self, f: &mut Frame, base: &Path, headings: &[String]) {
        let area = f.area();
        let candidates = self.candidates(base, headings);
        let shown = self.selected.and_then(|i| candidates.get(i)).map_or(self.input.as_str(), |c| c.0.as_str());
        let width = 60.min(area.width);
        let y = area.height / 5;
        let height = (candidates.len().min(VISIBLE) as u16 + 3).min(area.height - y);
        let popup = Rect::new((area.width - width) / 2, y, width, height);
        let first = self.selected.map_or(0, |i| (i + 1).saturating_sub(VISIBLE));
        let mut lines = vec![Line::from(format!(":{shown}"))];
        for (i, (command, about)) in candidates.iter().enumerate().skip(first).take(VISIBLE) {
            let style = if self.selected == Some(i) { Style::default().bg(Color::Rgb(70, 90, 140)) } else { Style::default() };
            lines.push(Line::from(vec![Span::raw(format!("  {command:<14}")), Span::styled(*about, crate::doc::dim())]).style(style));
        }
        crate::doc::clear_popup(f, popup);
        let block = Block::default().borders(Borders::ALL).border_style(Style::default().fg(Color::Cyan)).title(" コマンド ");
        f.render_widget(Paragraph::new(lines).block(block), popup);
        let x = popup.x + 2 + shown.width() as u16;
        f.set_cursor_position((x.min(popup.right().saturating_sub(2)), popup.y + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &str, base: &Path) -> Option<String> {
        let mut p = Palette::default();
        let headings = vec!["Install".to_string(), "Usage".to_string()];
        for c in keys.chars() {
            let code = match c {
                '\t' => KeyCode::Tab,
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            if let Step::Run(s) = p.key(KeyEvent::new(code, KeyModifiers::NONE), base, &headings) {
                return Some(s);
            }
        }
        None
    }

    #[test]
    fn completes_commands_headings_and_files() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(run("w\n", base).as_deref(), Some("w"));
        assert_eq!(run("now\n", base).as_deref(), Some("nowrap"));
        assert_eq!(run("42\n", base).as_deref(), Some("42"));
        assert_eq!(run("toc us\t\n", base).as_deref(), Some("toc Usage"));
        assert_eq!(run("e sam\tind\t\n", base).as_deref(), Some("e samples/index.md"));
        assert_eq!(run("e \n", base), None);
    }
}
