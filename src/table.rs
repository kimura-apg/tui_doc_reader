use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::doc::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

pub struct Cell {
    pub row: usize,
    pub col: usize,
    pub colspan: usize,
    pub rowspan: usize,
    pub halign: HAlign,
    pub valign: VAlign,
    pub blocks: Vec<Block>,
}

pub struct Table {
    pub cols: usize,
    pub rows: usize,
    /// empty means content-sized columns
    pub weights: Vec<u32>,
    pub header: bool,
    pub footer: bool,
    pub cells: Vec<Cell>,
}

/// layout width that disables wrapping and shrinking, for horizontal scrolling
pub const UNBOUNDED: usize = 1 << 20;

type Line = (Vec<Seg>, Option<Color>);

fn clip(segs: Vec<Seg>, width: usize) -> Vec<Seg> {
    if text_width(&segs) <= width {
        return segs;
    }
    let mut used = 0;
    let mut out = vec![];
    for s in segs {
        let text: String = s
            .text
            .chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0);
                used <= width
            })
            .collect();
        out.push(Seg { text, ..s });
    }
    out
}

fn cell_lines(cell: &Cell, width: usize) -> Vec<Line> {
    let mut lines: Vec<Line> = layout_blocks(&cell.blocks, width)
        .into_iter()
        .map(|l| (clip(l.segs, width), l.bg))
        .collect();
    while lines.last().is_some_and(|(s, bg)| bg.is_none() && s.iter().all(|s| s.text.trim().is_empty())) {
        lines.pop();
    }
    lines
}

fn natural_width(cell: &Cell, budget: usize) -> usize {
    // rules stretch to any width, so they must not drive column sizing
    cell.blocks
        .iter()
        .filter(|b| !matches!(b.kind, Kind::Rule(_)))
        .flat_map(|b| layout_blocks(std::slice::from_ref(b), budget))
        .map(|l| text_width(&l.segs))
        .max()
        .unwrap_or(0)
}

fn shrink(widths: &mut [usize], budget: usize) {
    while widths.iter().sum::<usize>() > budget {
        let Some((i, &w)) = widths.iter().enumerate().max_by_key(|(_, w)| **w) else { return };
        // a wide char needs 2 cells
        if w <= 2 {
            return;
        }
        widths[i] -= 1;
    }
}

fn column_widths(t: &Table, budget: usize) -> Vec<usize> {
    let mut widths = vec![1usize; t.cols];
    let natural: Vec<usize> = t.cells.iter().map(|c| natural_width(c, budget.max(1))).collect();
    for (c, &w) in t.cells.iter().zip(&natural).filter(|(c, _)| c.colspan == 1) {
        widths[c.col] = widths[c.col].max(w);
    }
    for (c, &need) in t.cells.iter().zip(&natural).filter(|(c, _)| c.colspan > 1) {
        let span = c.col..c.col + c.colspan;
        let have = widths[span.clone()].iter().sum::<usize>() + 3 * (c.colspan - 1);
        let extra = need.saturating_sub(have);
        for (k, i) in span.enumerate() {
            widths[i] += extra / c.colspan + usize::from(k < extra % c.colspan);
        }
    }
    if t.weights.len() != t.cols || budget >= UNBOUNDED / 2 {
        shrink(&mut widths, budget);
        return widths;
    }
    let sum: usize = t.weights.iter().map(|&w| w as usize).sum::<usize>().max(1);
    let total = widths
        .iter()
        .zip(&t.weights)
        .map(|(&n, &w)| (n * sum).div_ceil((w as usize).max(1)))
        .max()
        .unwrap_or(0)
        .min(budget);
    let mut out: Vec<usize> = t.weights.iter().map(|&w| (total * w as usize / sum).max(2)).collect();
    let mut rest = total.saturating_sub(out.iter().sum());
    for w in &mut out {
        if rest == 0 {
            break;
        }
        *w += 1;
        rest -= 1;
    }
    shrink(&mut out, budget);
    out
}

fn junction(up: bool, down: bool, left: bool, right: bool, double: bool) -> &'static str {
    let (single, heavy) = match (up, down, left, right) {
        (false, true, false, true) => ("┌", "╒"),
        (false, true, true, false) => ("┐", "╕"),
        (true, false, false, true) => ("└", "╘"),
        (true, false, true, false) => ("┘", "╛"),
        (true, true, false, true) => ("├", "╞"),
        (true, true, true, false) => ("┤", "╡"),
        (false, true, true, true) => ("┬", "╤"),
        (true, false, true, true) => ("┴", "╧"),
        (true, true, true, true) => ("┼", "╪"),
        (false, false, _, _) => ("─", "═"),
        _ => ("│", "│"),
    };
    if double { heavy } else { single }
}

pub fn table_lines(t: &Table, prefix: &str, width: usize, bi: usize, out: &mut Vec<DLine>) {
    let (n, rows) = (t.cols, t.rows);
    if n == 0 || rows == 0 {
        return;
    }
    let widths = column_widths(t, width.saturating_sub(prefix.width() + 3 * n + 1));
    let span_width = |col: usize, span: usize| widths[col..col + span].iter().sum::<usize>() + 3 * (span - 1);

    let empty = t.cells.len();
    let mut grid: Vec<usize> = (0..rows * n).map(|p| empty + p).collect();
    for (i, c) in t.cells.iter().enumerate() {
        for r in c.row..c.row + c.rowspan {
            grid[r * n + c.col..r * n + c.col + c.colspan].fill(i);
        }
    }
    let id = |r: usize, c: usize| grid[r * n + c];

    let content: Vec<Vec<Line>> = t.cells.iter().map(|c| cell_lines(c, span_width(c.col, c.colspan))).collect();
    let mut heights = vec![1usize; rows];
    for (c, l) in t.cells.iter().zip(&content).filter(|(c, _)| c.rowspan == 1) {
        heights[c.row] = heights[c.row].max(l.len());
    }
    let separated = t.cells.iter().any(|c| c.rowspan > 1) || heights.iter().any(|&h| h > 1);
    let double = |y: usize| y > 0 && y < rows && (t.header && y == 1 || t.footer && y == rows - 1);
    let ruled = |y: usize| y == 0 || y == rows || separated || double(y);
    for (c, l) in t.cells.iter().zip(&content).filter(|(c, _)| c.rowspan > 1) {
        let end = c.row + c.rowspan;
        let have = heights[c.row..end].iter().sum::<usize>() + (c.row + 1..end).filter(|&y| ruled(y)).count();
        heights[end - 1] += l.len().saturating_sub(have);
    }

    // (row, Some(k)) is the k-th text line of a row, (y, None) the rule above row y
    let mut visual: Vec<(usize, Option<usize>)> = vec![];
    let mut first = vec![0; rows];
    let mut last = vec![0; rows];
    for r in 0..rows {
        if ruled(r) {
            visual.push((r, None));
        }
        first[r] = visual.len();
        visual.extend((0..heights[r]).map(|k| (r, Some(k))));
        last[r] = visual.len() - 1;
    }
    visual.push((rows, None));

    for (v, &(row, text)) in visual.iter().enumerate() {
        let rule = text.is_none();
        let dbl = rule && double(row);
        let horizontal: Vec<bool> =
            (0..n).map(|c| rule && (row == 0 || row == rows || id(row - 1, c) != id(row, c))).collect();
        let head = !rule && t.header && row == 0;
        let fill = |s: Style| if head { s.bg(Color::Indexed(238)) } else { s };
        let mut segs = vec![Seg::new(prefix, dim())];
        let mut j = 0;
        loop {
            let bar = if rule {
                let edge = |y: usize| j == 0 || j == n || id(y, j - 1) != id(y, j);
                junction(
                    row > 0 && edge(row - 1),
                    row < rows && edge(row),
                    j > 0 && horizontal[j - 1],
                    j < n && horizontal[j],
                    dbl,
                )
            } else {
                "│"
            };
            let inner = !rule && j > 0 && j < n;
            segs.push(Seg::new(bar, if inner { fill(dim()) } else { dim() }));
            if j == n {
                break;
            }
            if horizontal[j] {
                segs.push(Seg::new(if dbl { "═" } else { "─" }.repeat(widths[j] + 2), dim()));
                j += 1;
                continue;
            }
            let owner = id(row, j);
            let Some(cell) = t.cells.get(owner) else {
                segs.push(Seg::new(spaces(widths[j] + 2), fill(dim())));
                j += 1;
                continue;
            };
            let w = span_width(cell.col, cell.colspan);
            let lines = &content[owner];
            let top = first[cell.row];
            let free = (last[cell.row + cell.rowspan - 1] + 1 - top).saturating_sub(lines.len());
            let offset = match cell.valign {
                VAlign::Top => 0,
                VAlign::Middle => free / 2,
                VAlign::Bottom => free,
            };
            let (line, bg) = v.checked_sub(top + offset).and_then(|k| lines.get(k)).cloned().unwrap_or_default();
            let pad = w.saturating_sub(text_width(&line));
            let left = match cell.halign {
                HAlign::Left => 0,
                HAlign::Center => pad / 2,
                HAlign::Right => pad,
            };
            let paint = |s: Style| fill(bg.map_or(s, |bg| s.bg(bg)));
            segs.push(Seg::new(spaces(1 + left), paint(dim())));
            segs.extend(line.into_iter().map(|mut s| {
                if t.header && cell.row == 0 {
                    s.style = s.style.add_modifier(Modifier::BOLD).fg(Color::Cyan);
                }
                s.style = paint(s.style);
                s
            }));
            segs.push(Seg::new(spaces(pad - left + 1), paint(dim())));
            j += cell.colspan;
        }
        out.push(DLine { big: None, segs, bg: None, block: bi });
    }
}

pub fn render_table(rows: Vec<Vec<Vec<Seg>>>, header: bool, prefix: &str) -> Vec<Block> {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return vec![];
    }
    let n = rows.len();
    let cells = rows
        .into_iter()
        .enumerate()
        .flat_map(|(row, r)| {
            r.into_iter().enumerate().map(move |(col, segs)| Cell {
                row,
                col,
                colspan: 1,
                rowspan: 1,
                halign: HAlign::Left,
                valign: VAlign::Top,
                blocks: vec![Block { kind: Kind::Wrap, ..Block::nowrap("", segs, None) }],
            })
        })
        .collect();
    let table = Table { cols, rows: n, weights: vec![], header, footer: false, cells };
    vec![Block { kind: Kind::Table(table), ..Block::blank(prefix) }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &DLine) -> String {
        l.segs.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn header_background_stays_inside_table() {
        let cell = |t: &str| vec![Seg::new(t, Style::default())];
        let rows = vec![vec![cell("a"), cell("b")], vec![cell("c"), cell("d")]];
        let lines = layout_blocks(&render_table(rows, true, ""), 80);
        let head = &lines[1];
        assert!(head.bg.is_none());
        let filled: String =
            head.segs.iter().filter(|s| s.style.bg.is_some()).map(|s| s.text.as_str()).collect();
        assert_eq!(filled, " a │ b ");
        assert_eq!(text(head), "│ a │ b │");
    }

    #[test]
    fn spans_draw_joined_cells() {
        let doc = crate::adoc::parse("|===\n.2+^.^|x |a |b\n2+>|cd\n|===\n", std::path::Path::new("."));
        let got: Vec<String> = layout_blocks(&doc.blocks, 80).iter().map(text).filter(|l| !l.is_empty()).collect();
        assert_eq!(
            got,
            [
                "┌───┬───┬───┐",
                "│   │ a │ b │",
                "│ x ├───┴───┤",
                "│   │    cd │",
                "└───┴───────┘",
            ]
        );
    }

    #[test]
    fn scroll_mode_keeps_natural_width_and_fit_wraps() {
        let src = format!("|===\n|{} |b\n|===\n\n----\n{}\n----\n\n{}\n", "x".repeat(60), "y".repeat(60), "z".repeat(60));
        let doc = crate::adoc::parse(&src, std::path::Path::new("."));
        let fit = layout(&doc, 30, true);
        assert!(fit.iter().all(|l| text(l).width() <= 30));
        assert_eq!(fit.iter().map(|l| text(l).matches('y').count()).sum::<usize>(), 60);
        let wide = layout(&doc, 30, false);
        for c in ['x', 'y', 'z'] {
            assert!(wide.iter().any(|l| text(l).matches(c).count() == 60), "{c}");
        }
    }

    #[test]
    fn never_wider_than_the_screen() {
        let src = "[cols=\"2,3,3,1,1,5\"]\n|===\n|工程 |作業の内容を長く書く列 |内容 |人日 |万円 |算出理由を長く書く列です\n2+>|小計 |a |1 |2 |\n|===\n";
        let doc = crate::adoc::parse(src, std::path::Path::new("."));
        for w in [40, 80, 200] {
            for l in layout_blocks(&doc.blocks, w) {
                assert!(text(&l).width() <= w, "{w}: {}", text(&l));
            }
        }
    }
}
