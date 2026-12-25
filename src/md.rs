use crate::code::code_blocks;
use crate::doc::*;
use crate::table::render_table;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
struct B {
    blocks: Vec<Block>,
    segs: Vec<Seg>,
    styles: Vec<Style>,
    link: Option<String>,
    lists: Vec<Option<u64>>,
    quote: usize,
    marker: Option<String>,
    heading: Option<HeadingLevel>,
    code: Option<(String, String)>,
    rows: Vec<Vec<Vec<Seg>>>,
    row: Vec<Vec<Seg>>,
}

fn heading_style(l: HeadingLevel) -> Style {
    let c = match l {
        HeadingLevel::H1 => Color::Magenta,
        HeadingLevel::H2 => Color::Cyan,
        HeadingLevel::H3 => Color::Green,
        HeadingLevel::H4 => Color::Yellow,
        _ => Color::Blue,
    };
    Style::default().fg(c).add_modifier(Modifier::BOLD)
}

impl B {
    fn cur_style(&self) -> Style {
        self.styles.iter().fold(Style::default(), |a, s| a.patch(*s))
    }

    fn push(&mut self, text: &str, extra: Option<Style>) {
        let mut style = self.cur_style();
        if self.link.is_some() {
            style = style.patch(link_style());
        }
        if let Some(e) = extra {
            style = style.patch(e);
        }
        self.segs.push(Seg { text: text.to_string(), style, link: self.link.clone() });
    }

    fn base_prefix(&self) -> String {
        let indent = "  ".repeat(self.lists.len().saturating_sub(1));
        let list = if self.lists.is_empty() { "" } else { "  " };
        format!("{}{indent}{list}", "▎ ".repeat(self.quote))
    }

    fn flush(&mut self) {
        if self.segs.is_empty() {
            return;
        }
        let (prefix, cont) = match self.marker.take() {
            Some(m) => {
                let indent = "  ".repeat(self.lists.len().saturating_sub(1));
                let head = format!("{}{indent}", "▎ ".repeat(self.quote));
                (format!("{head}{m}"), format!("{head}{}", spaces(m.width())))
            }
            None => (self.base_prefix(), self.base_prefix()),
        };
        let segs = std::mem::take(&mut self.segs);
        let kind = self.heading.map_or(Kind::Wrap, |l| Kind::Heading(l as u8));
        self.blocks.push(Block { prefix, cont, segs, kind, bg: None, anchor: None });
    }

    fn gap(&mut self) {
        if self.lists.is_empty() {
            let p = "▎ ".repeat(self.quote);
            self.blocks.push(Block::blank(&p));
        }
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(t) => self.start(t),
            Event::End(t) => self.end(t),
            Event::Text(t) => {
                if let Some((_, buf)) = &mut self.code {
                    buf.push_str(&t);
                } else {
                    self.push(&t, None);
                }
            }
            Event::Code(t) => self.push(&t, Some(code_style())),
            Event::SoftBreak => self.push(" ", None),
            Event::HardBreak => self.push("\n", None),
            Event::Rule => {
                self.flush();
                self.blocks.push(Block { kind: Kind::Rule('─'), ..Block::blank("") });
                self.gap();
            }
            Event::TaskListMarker(done) => {
                self.marker = Some(if done { "☑ " } else { "☐ " }.into());
            }
            _ => {}
        }
    }

    fn start(&mut self, t: Tag) {
        match t {
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(level);
                self.styles.push(heading_style(level));
            }
            Tag::Emphasis => self.styles.push(Style::default().add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.styles.push(Style::default().add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self.styles.push(Style::default().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.to_string()),
            Tag::Image { dest_url, .. } => {
                self.link = Some(dest_url.to_string());
                self.push("▣ ", None);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let m = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let s = format!("{n}. ");
                        *n += 1;
                        s
                    }
                    _ => "• ".to_string(),
                };
                self.marker = Some(m);
            }
            Tag::Table(_) => {
                self.flush();
                self.rows.clear();
            }
            Tag::TableHead | Tag::TableRow => self.row.clear(),
            Tag::TableCell => self.segs.clear(),
            _ => {}
        }
    }

    fn end(&mut self, t: TagEnd) {
        match t {
            TagEnd::Paragraph => {
                self.flush();
                self.gap();
            }
            TagEnd::Heading(level) => {
                self.styles.pop();
                let anchor = normalize_anchor(&self.segs.iter().map(|s| s.text.as_str()).collect::<String>());
                self.flush();
                if let Some(b) = self.blocks.last_mut() {
                    b.anchor = Some(anchor);
                }
                match level {
                    HeadingLevel::H1 => self.blocks.push(Block { kind: Kind::Rule('═'), ..Block::blank("") }),
                    HeadingLevel::H2 => self.blocks.push(Block { kind: Kind::Rule('─'), ..Block::blank("") }),
                    _ => {}
                }
                self.heading = None;
                self.gap();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link => self.link = None,
            TagEnd::Image => self.link = None,
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote -= 1;
                self.gap();
            }
            TagEnd::CodeBlock => {
                if let Some((lang, code)) = self.code.take() {
                    let ind = self.base_prefix();
                    self.blocks.extend(code_blocks(&lang, &code, &ind));
                    self.gap();
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                self.gap();
            }
            TagEnd::Item => self.flush(),
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.segs);
                self.row.push(cell);
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                let r = std::mem::take(&mut self.row);
                self.rows.push(r);
            }
            TagEnd::Table => {
                let ind = self.base_prefix();
                let rows = std::mem::take(&mut self.rows);
                self.blocks.extend(render_table(rows, true, &ind));
                self.gap();
            }
            _ => {}
        }
    }
}

pub(crate) fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

pub fn parse(src: &str) -> Doc {
    let mut b = B::default();
    for ev in Parser::new_ext(src, options()) {
        b.event(ev);
    }
    b.flush();
    Doc { blocks: b.blocks }
}
