use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn render(src: &str) -> Option<Vec<String>> {
    let first = src.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("%%"))?;
    if first.starts_with("graph") || first.starts_with("flowchart") {
        flow(src)
    } else if first.starts_with("sequenceDiagram") {
        seq(src)
    } else {
        None
    }
}

struct Grid {
    cells: Vec<Vec<char>>,
}

impl Grid {
    fn new(w: usize, h: usize) -> Self {
        Grid { cells: vec![vec![' '; w]; h] }
    }
    fn put(&mut self, x: usize, y: usize, text: &str) -> usize {
        let mut cx = x;
        for c in text.chars() {
            let w = c.width().unwrap_or(0);
            if w == 0 || y >= self.cells.len() || cx + w > self.cells[y].len() {
                continue;
            }
            self.cells[y][cx] = c;
            if w == 2 {
                self.cells[y][cx + 1] = '\0';
            }
            cx += w;
        }
        cx - x
    }
    fn lines(self) -> Vec<String> {
        let mut v: Vec<String> =
            self.cells.into_iter().map(|r| r.into_iter().filter(|c| *c != '\0').collect::<String>().trim_end().to_string()).collect();
        while v.last().is_some_and(|l| l.is_empty()) {
            v.pop();
        }
        v
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Rect,
    Round,
    Decision,
}

struct Node {
    id: String,
    label: Vec<String>,
    shape: Shape,
}

#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    edges: Vec<(usize, usize, Option<String>)>,
}

impl Graph {
    fn node(&mut self, id: &str, label: Option<(String, Shape)>) -> usize {
        let idx = match self.nodes.iter().position(|n| n.id == id) {
            Some(i) => i,
            None => {
                self.nodes.push(Node { id: id.into(), label: vec![id.into()], shape: Shape::Rect });
                self.nodes.len() - 1
            }
        };
        if let Some((l, s)) = label {
            self.nodes[idx].label = l.replace("<br/>", "\n").replace("<br>", "\n").split('\n').map(|x| x.trim().to_string()).collect();
            self.nodes[idx].shape = s;
        }
        idx
    }
}

fn parse_node<'a>(s: &'a str, g: &mut Graph) -> Option<(usize, &'a str)> {
    let id_end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    if id_end == 0 {
        return None;
    }
    let id = &s[..id_end];
    let rest = &s[id_end..];
    let opens = rest.chars().take_while(|c| matches!(c, '[' | '(' | '{' | '>')).count();
    if opens == 0 {
        return Some((g.node(id, None), rest));
    }
    let first = rest.chars().next().unwrap();
    let shape = match first {
        '(' => Shape::Round,
        '{' => Shape::Decision,
        _ => Shape::Rect,
    };
    let body = &rest[opens..];
    let (label, after) = if let Some(q) = body.strip_prefix('"') {
        let end = q.find('"')?;
        (q[..end].to_string(), &q[end + 1..])
    } else {
        let end = body.find([']', ')', '}'])?;
        (body[..end].to_string(), &body[end..])
    };
    let closes = after.chars().take_while(|c| matches!(c, ']' | ')' | '}')).count();
    let label = label.trim().trim_matches(['/', '\\']).to_string();
    Some((g.node(id, Some((label, shape))), &after[closes..]))
}

fn parse_edge(s: &str) -> Option<(Option<String>, &str)> {
    let op_end = s.find(|c: char| !matches!(c, '-' | '=' | '.' | '<' | '>')).unwrap_or(s.len());
    if op_end < 2 {
        return None;
    }
    let op = &s[..op_end];
    let mut rest = s[op_end..].trim_start();
    let mut label = None;
    if let Some(r) = rest.strip_prefix('|') {
        let end = r.find('|')?;
        label = Some(r[..end].trim().trim_matches('"').to_string());
        rest = &r[end + 1..];
    } else if !op.contains('>') && op.len() == 2 {
        let end = ["-->", "---", "==>", "-.->"].iter().filter_map(|m| rest.find(m)).min()?;
        label = Some(rest[..end].trim().trim_matches('"').to_string());
        let after = &rest[end..];
        let skip = after.find(|c: char| !matches!(c, '-' | '=' | '.' | '>')).unwrap_or(after.len());
        rest = &after[skip..];
    }
    Some((label, rest))
}

fn flow(src: &str) -> Option<Vec<String>> {
    let mut g = Graph::default();
    for raw in src.lines().skip_while(|l| l.trim().is_empty()).skip(1) {
        for stmt in raw.split(';') {
            let t = stmt.trim();
            let kw = t.split_whitespace().next().unwrap_or("");
            if t.is_empty() || t.starts_with("%%") || ["subgraph", "end", "style", "classDef", "class", "linkStyle", "click", "direction"].contains(&kw) {
                continue;
            }
            let mut rest = t;
            let mut prev: Option<usize> = None;
            let mut label = None;
            while let Some((id, tail)) = parse_node(rest, &mut g) {
                if let Some(p) = prev {
                    g.edges.push((p, id, label.take()));
                }
                prev = Some(id);
                rest = tail.trim_start();
                match parse_edge(rest) {
                    Some((l, r)) => {
                        label = l;
                        rest = r.trim_start();
                    }
                    None => break,
                }
            }
        }
    }
    if g.nodes.is_empty() {
        return None;
    }
    Some(draw_flow(&g))
}

fn draw_flow(g: &Graph) -> Vec<String> {
    let n = g.nodes.len();
    let mut state = vec![0u8; n];
    let mut back = vec![false; g.edges.len()];
    fn dfs(u: usize, g: &Graph, state: &mut [u8], back: &mut [bool]) {
        state[u] = 1;
        for (ei, (s, t, _)) in g.edges.iter().enumerate() {
            if *s != u {
                continue;
            }
            match state[*t] {
                0 => dfs(*t, g, state, back),
                1 => back[ei] = true,
                _ => {}
            }
        }
        state[u] = 2;
    }
    for u in 0..n {
        if state[u] == 0 {
            dfs(u, g, &mut state, &mut back);
        }
    }
    let mut layer = vec![0usize; n];
    for _ in 0..n {
        for (ei, (s, t, _)) in g.edges.iter().enumerate() {
            if !back[ei] && s != t && layer[*t] < layer[*s] + 1 {
                layer[*t] = layer[*s] + 1;
            }
        }
    }
    let depth = layer.iter().max().copied().unwrap_or(0) + 1;
    let mut layers: Vec<Vec<usize>> = vec![vec![]; depth];
    for u in 0..n {
        layers[layer[u]].push(u);
    }
    let mut order = vec![0f32; n];
    for (i, l) in layers.iter_mut().enumerate() {
        if i > 0 {
            let key = |u: usize, order: &[f32]| {
                let ps: Vec<f32> = g.edges.iter().enumerate().filter(|(ei, (s, t, _))| !back[*ei] && *t == u && layer[*s] + 1 == i).map(|(_, (s, _, _))| order[*s]).collect();
                if ps.is_empty() { f32::MAX } else { ps.iter().sum::<f32>() / ps.len() as f32 }
            };
            l.sort_by(|a, b| key(*a, &order).total_cmp(&key(*b, &order)));
        }
        for (pos, u) in l.iter().enumerate() {
            order[*u] = pos as f32;
        }
    }

    let bw = |u: usize| g.nodes[u].label.iter().map(|l| l.width()).max().unwrap_or(0) + 4;
    let bh = |u: usize| g.nodes[u].label.len() + 2;
    let layer_w: Vec<usize> = layers.iter().map(|l| l.iter().map(|u| bw(*u)).sum::<usize>() + 4 * l.len().saturating_sub(1)).collect();
    let total_w = layer_w.iter().max().copied().unwrap_or(0) + 2;
    let layer_h: Vec<usize> = layers.iter().map(|l| l.iter().map(|u| bh(*u)).max().unwrap_or(0)).collect();
    const GAP: usize = 4;
    let mut y_of = vec![0usize; depth];
    let mut y = 0;
    for i in 0..depth {
        y_of[i] = y;
        y += layer_h[i] + GAP;
    }
    let mut x_of = vec![0usize; n];
    for (i, l) in layers.iter().enumerate() {
        let mut x = (total_w - layer_w[i]) / 2;
        for u in l {
            x_of[*u] = x;
            x += bw(*u) + 4;
        }
    }

    let mut grid = Grid::new(total_w, y);
    for u in 0..n {
        let (x, y0, w, h) = (x_of[u], y_of[layer[u]], bw(u), bh(u));
        let (tl, tr, bl, br) = if g.nodes[u].shape == Shape::Round { ('╭', '╮', '╰', '╯') } else { ('┌', '┐', '└', '┘') };
        let side = if g.nodes[u].shape == Shape::Decision { ('<', '>') } else { ('│', '│') };
        grid.put(x, y0, &format!("{tl}{}{tr}", "─".repeat(w - 2)));
        grid.put(x, y0 + h - 1, &format!("{bl}{}{br}", "─".repeat(w - 2)));
        for (k, line) in g.nodes[u].label.iter().enumerate() {
            let lw = line.width();
            let left = (w - 2 - lw) / 2;
            let mid = if g.nodes[u].label.len() == 1 || k == g.nodes[u].label.len() / 2 { side } else { ('│', '│') };
            grid.put(x, y0 + 1 + k, &format!("{}{}{}{}{}", mid.0, " ".repeat(left), line, " ".repeat(w - 2 - lw - left), mid.1));
        }
    }

    // mask bits: 1=up 2=down 4=left 8=right
    let mut mask = vec![vec![0u8; total_w]; y];
    let mut arrows: Vec<(usize, usize)> = vec![];
    let mut labels: Vec<(usize, usize, String)> = vec![];
    let mut extra: Vec<String> = vec![];
    let adjacent: Vec<usize> = (0..g.edges.len()).filter(|ei| {
        let (s, t, _) = g.edges[*ei];
        !back[*ei] && s != t && layer[t] == layer[s] + 1
    }).collect();
    let spread = |u: usize, out: bool, ei: usize| {
        let list: Vec<usize> = adjacent.iter().copied().filter(|e| if out { g.edges[*e].0 == u } else { g.edges[*e].1 == u }).collect();
        let k = list.len();
        let i = list.iter().position(|e| *e == ei).unwrap_or(0);
        x_of[u] + 1 + ((bw(u) - 2) * (2 * i + 1)) / (2 * k)
    };
    for ei in &adjacent {
        let (s, t, lab) = &g.edges[*ei];
        let (xs, xt) = (spread(*s, true, *ei), spread(*t, false, *ei));
        let yb = y_of[layer[*s]] + layer_h[layer[*s]] - 1;
        let ymid = yb + 2;
        let yt = y_of[layer[*t]];
        for yy in yb + 1..=ymid {
            mask[yy][xs] |= 1 | if yy < ymid { 2 } else { 0 };
        }
        for xx in xs.min(xt)..=xs.max(xt) {
            mask[ymid][xx] |= (if xx > xs.min(xt) { 4 } else { 0 }) | (if xx < xs.max(xt) { 8 } else { 0 });
        }
        for yy in ymid..yt {
            mask[yy][xt] |= (if yy > ymid { 1 } else { 0 }) | (if yy < yt - 1 { 2 } else { 0 });
        }
        arrows.push((xt, yt - 1));
        if let Some(l) = lab {
            if !l.is_empty() {
                labels.push((xt + 2, ymid + 1, l.clone()));
            }
        }
    }
    for (ei, (s, t, lab)) in g.edges.iter().enumerate() {
        if adjacent.contains(&ei) {
            continue;
        }
        let a = if back[ei] || layer[*t] <= layer[*s] { "↩" } else { "─▶" };
        let l = lab.as_deref().filter(|l| !l.is_empty()).map(|l| format!("  ({l})")).unwrap_or_default();
        extra.push(format!("{} {a} {}{l}", g.nodes[*s].label.join(" "), g.nodes[*t].label.join(" ")));
    }
    const CH: [char; 16] = [' ', '│', '│', '│', '─', '┘', '┐', '┤', '─', '└', '┌', '├', '─', '┴', '┬', '┼'];
    for (yy, row) in mask.iter().enumerate() {
        for (xx, m) in row.iter().enumerate() {
            if *m != 0 && grid.cells[yy][xx] == ' ' {
                grid.cells[yy][xx] = CH[*m as usize];
            }
        }
    }
    for (x, y) in &arrows {
        grid.cells[*y][*x] = '▼';
    }
    for (x, y, l) in &labels {
        let free = (0..l.width()).all(|k| grid.cells.get(*y).and_then(|r| r.get(x + k)).is_some_and(|c| *c == ' '));
        if free {
            grid.put(*x, *y, l);
        }
    }
    let mut lines = grid.lines();
    if !extra.is_empty() {
        lines.push(String::new());
        lines.extend(extra);
    }
    lines
}

fn seq(src: &str) -> Option<Vec<String>> {
    let mut names: Vec<(String, String)> = vec![];
    let mut msgs: Vec<(usize, usize, String, bool)> = vec![];
    let idx = |id: &str, names: &mut Vec<(String, String)>| match names.iter().position(|n| n.0 == id) {
        Some(i) => i,
        None => {
            names.push((id.into(), id.into()));
            names.len() - 1
        }
    };
    let arrows = ["-->>", "->>", "--)", "-)", "--x", "-x", "-->", "->"];
    for raw in src.lines().skip_while(|l| l.trim().is_empty()).skip(1) {
        let t = raw.trim();
        let (kw, rest) = t.split_once(' ').unwrap_or((t, ""));
        if kw == "participant" || kw == "actor" {
            let (id, alias) = rest.split_once(" as ").map_or((rest.trim(), rest.trim()), |(a, b)| (a.trim(), b.trim()));
            let i = idx(id, &mut names);
            names[i].1 = alias.to_string();
            continue;
        }
        let Some((left, text)) = t.split_once(':') else { continue };
        let Some((pos, arrow)) = arrows.iter().filter_map(|a| left.find(a).map(|p| (p, *a))).min_by_key(|(p, _)| *p) else { continue };
        let from = left[..pos].trim().trim_end_matches(['+', '-']);
        let to = left[pos + arrow.len()..].trim().trim_start_matches(['+', '-']);
        if from.is_empty() || to.is_empty() {
            continue;
        }
        let (a, b) = (idx(from, &mut names), idx(to, &mut names));
        msgs.push((a, b, text.trim().to_string(), arrow.starts_with("--")));
    }
    if names.is_empty() {
        return None;
    }
    let k = names.len();
    let bw: Vec<usize> = names.iter().map(|n| n.1.width() + 4).collect();
    let mut dist: Vec<usize> = (0..k.saturating_sub(1)).map(|i| bw[i] / 2 + bw[i + 1].div_ceil(2) + 2).collect();
    for (a, b, text, _) in &msgs {
        let (lo, hi) = (*a.min(b), *a.max(b));
        let need = text.width() + 6;
        if lo == hi {
            continue;
        }
        let have: usize = dist[lo..hi].iter().sum();
        if have < need {
            dist[hi - 1] += need - have;
        }
    }
    let mut cx = vec![bw[0] / 2];
    for i in 1..k {
        cx.push(cx[i - 1] + dist[i - 1]);
    }
    let self_w = msgs.iter().filter(|m| m.0 == m.1).map(|m| m.2.width() + 6).max().unwrap_or(0);
    let width = (cx[k - 1] + bw[k - 1].div_ceil(2) + 1).max(cx[k - 1] + self_w + 1);
    let height = 3 + msgs.iter().map(|m| if m.0 == m.1 { 4 } else { 3 }).sum::<usize>();
    let mut g = Grid::new(width, height);
    for (i, (_, name)) in names.iter().enumerate() {
        let x = cx[i] - bw[i] / 2;
        g.put(x, 0, &format!("┌{}┐", "─".repeat(bw[i] - 2)));
        g.put(x, 1, &format!("│ {name} │"));
        g.put(x, 2, &format!("└{}┘", "─".repeat(bw[i] - 2)));
    }
    for y in 3..height {
        for x in &cx {
            g.put(*x, y, "│");
        }
    }
    let mut y = 3;
    for (a, b, text, dashed) in &msgs {
        let line = if *dashed { "╌" } else { "─" };
        if a == b {
            g.put(cx[*a] + 2, y, text);
            g.put(cx[*a], y + 1, &format!("├{}┐", line.repeat(2)));
            g.put(cx[*a], y + 2, &format!("│◀{}┘", line));
            y += 4;
            continue;
        }
        let (lo, hi) = (cx[*a].min(cx[*b]), cx[*a].max(cx[*b]));
        let tx = lo + (hi - lo).saturating_sub(text.width()) / 2;
        g.put(tx, y, text);
        g.put(lo, y + 1, &line.repeat(hi - lo + 1));
        if cx[*a] < cx[*b] {
            g.put(lo, y + 1, "├");
            g.put(hi - 1, y + 1, "▶");
            g.put(hi, y + 1, "│");
        } else {
            g.put(hi, y + 1, "┤");
            g.put(lo + 1, y + 1, "◀");
            g.put(lo, y + 1, "│");
        }
        y += 3;
    }
    Some(g.lines())
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn flow_and_sequence_render() {
        let f = render("graph TD\n A[Start] --> B{Ok?}\n B -->|yes| C(Go)\n B -->|no| D[日本語]\n C --> E\n D --> E\n A --> E\n E --> A").unwrap();
        println!("{}", f.join("\n"));
        assert!(f.iter().any(|l| l.contains('▼')) && f.iter().any(|l| l.contains("yes")));
        let s = render("sequenceDiagram\n participant A as Alice\n A->>B: hello there\n B-->>A: hi\n A->>A: self").unwrap();
        println!("{}", s.join("\n"));
        assert!(s.iter().any(|l| l.contains('▶')) && s.iter().any(|l| l.contains('◀')));
    }
}
