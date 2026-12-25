//! Finds which source line each rendered line shows, so NORMAL commands edit the right one.

/// Letters and digits only, so markup and table borders do not matter.
fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn source_key(line: &str) -> String {
    let mut shown = String::new();
    let mut rest = line;
    // link targets are not displayed
    while let Some((head, tail)) = rest.split_once("](") {
        shown.push_str(head);
        rest = tail.split_once(')').map_or("", |t| t.1);
    }
    shown.push_str(rest);
    key(&shown)
}

/// For each of `rows`, the index into `source` it was rendered from, if that is certain enough.
/// Rows keep their order in the source, and the assignment matching the most text wins.
pub fn source_lines(rows: &[String], source: &[&str]) -> Vec<Option<usize>> {
    let lines: Vec<String> = source.iter().map(|l| source_key(l)).collect();
    // best[j]: highest score of an assignment whose latest row sits on line j
    let mut best = vec![0usize; lines.len()];
    let mut from: Vec<Vec<(usize, usize)>> = vec![];
    let mut matched = vec![];
    for (i, row) in rows.iter().enumerate() {
        let k = key(row);
        if k.is_empty() {
            continue;
        }
        let mut next = best.clone();
        let mut back: Vec<(usize, usize)> = (0..lines.len()).map(|j| (j, usize::MAX)).collect();
        let mut earlier = (0, usize::MAX);
        for j in 0..lines.len() {
            if lines[j].contains(&k) {
                let weight = k.len();
                // moving to a new line beats repeating one, so equal lines are told apart
                let advance = earlier.0 + weight + 1;
                let stay = if best[j] > 0 { best[j] + weight } else { 0 };
                if advance >= stay && advance > next[j] {
                    (next[j], back[j]) = (advance, (earlier.1, i));
                } else if stay > next[j] {
                    (next[j], back[j]) = (stay, (j, i));
                }
            }
            if best[j] > earlier.0 {
                earlier = (best[j], j);
            }
        }
        best = next;
        from.push(back);
        matched.push(i);
    }
    let mut out = vec![None; rows.len()];
    let Some((mut at, _)) = best.iter().enumerate().filter(|b| *b.1 > 0).max_by_key(|b| (*b.1, std::cmp::Reverse(b.0))) else {
        return out;
    };
    for step in (0..from.len()).rev() {
        let (previous, row) = from[step][at];
        if row == matched[step] {
            out[row] = Some(at);
            if previous == usize::MAX {
                break;
            }
            at = previous;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_map_to_their_own_source_lines() {
        let source = ["# Title", "", "- a", "- a", "- see [docs](http://x.io/a)", "", "| h1 | h2 |", "|----|----|", "| 1 | 2 |", "", "```sh", "ls -l", "```"];
        let rows = ["Title", "═════", "", "• a", "• a", "• see docs", "", "┌────┐", "│ h1 │ h2 │", "├──┤", "│ 1 │ 2 │", "", "  ls -l", "not in the file"].map(String::from);
        let found = source_lines(&rows, &source);
        let want = [Some(0), None, None, Some(2), Some(3), Some(4), None, None, Some(6), None, Some(8), None, Some(11), None];
        assert_eq!(found, want);
    }

    #[test]
    fn a_table_of_contents_does_not_swallow_the_body() {
        let source = ["= T", "", "== one", "text one", "== two", "text two"];
        let rows = ["T", "one", "two", "one", "text one", "two", "text two"].map(String::from);
        assert_eq!(source_lines(&rows, &source)[3..], [Some(2), Some(3), Some(4), Some(5)]);
    }
}
