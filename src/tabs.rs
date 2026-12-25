//! barbar.nvim-like tab line: one tab per open file.

use std::path::{Path, PathBuf};

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use crate::editor::Editor;

pub struct Tab {
    pub path: PathBuf,
    pub cursor: usize,
    pub scroll: usize,
    /// parked here while another tab is shown
    pub editor: Option<Editor>,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Tab { path, cursor: 0, scroll: 0, editor: None }
    }
}

/// Screen columns of one drawn tab.
pub struct Hit {
    pub index: usize,
    start: u16,
    close: u16,
    end: u16,
}

/// (tab, whether its close button was hit)
pub fn hit(hits: &[Hit], x: u16) -> Option<(usize, bool)> {
    hits.iter().find(|h| (h.start..h.end).contains(&x)).map(|h| (h.index, x >= h.close))
}

/// File name, with the folder added when two open files share one.
fn label(tabs: &[Tab], i: usize) -> String {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let own = name(&tabs[i].path);
    if tabs.iter().filter(|t| name(&t.path) == own).count() < 2 {
        return own;
    }
    let folder = tabs[i].path.parent().map(name).unwrap_or_default();
    format!("{folder}/{own}")
}

pub fn draw(f: &mut Frame, area: Rect, tabs: &[Tab], active: Option<usize>, dirty: &[bool]) -> Vec<Hit> {
    let labels: Vec<String> = (0..tabs.len()).map(|i| format!(" {}{} ", label(tabs, i), if dirty[i] { " ●" } else { "" })).collect();
    // each tab is its label, "× " and a separator
    let width = |i: usize| labels[i].width() + 3;
    let shown = active.unwrap_or(0);
    let mut first = 0;
    while first < shown && (first..=shown).map(width).sum::<usize>() > usize::from(area.width) {
        first += 1;
    }
    let mut spans = vec![];
    let mut hits = vec![];
    let mut x = area.x;
    for (i, text) in labels.iter().enumerate().skip(first) {
        if x >= area.right() {
            break;
        }
        let style = if Some(i) == active {
            Style::default().bg(Color::Rgb(70, 90, 140)).fg(Color::White).add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(Color::Rgb(40, 40, 50)).fg(Color::Gray)
        };
        let close = x + text.width() as u16;
        let end = close + 2;
        spans.push(Span::styled(text.clone(), if dirty[i] { style.fg(Color::Yellow) } else { style }));
        spans.push(Span::styled("× ", style));
        spans.push(Span::styled("│", Style::default().fg(Color::DarkGray)));
        hits.push(Hit { index: i, start: x, close, end });
        x = end + 1;
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
    hits
}
