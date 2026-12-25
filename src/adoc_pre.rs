use std::collections::HashMap;
use std::path::Path;

const MAX_DEPTH: usize = 8;

#[derive(Default)]
pub struct Preprocessor {
    pub attrs: HashMap<String, String>,
    pub footnotes: Vec<String>,
    pub out: Vec<String>,
}

fn is_verbatim_delim(t: &str) -> bool {
    t.len() >= 4 && ["-", ".", "+", "/"].iter().any(|c| t.bytes().all(|b| b == c.as_bytes()[0])) || t.starts_with("```")
}

impl Preprocessor {
    fn substitute(&self, line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = rest.find('{') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let value = rest.find('}').and_then(|end| {
                let name = rest[1..end].to_ascii_lowercase();
                let builtin = match name.as_str() {
                    "empty" => "",
                    "sp" | "nbsp" => " ",
                    "plus" => "+",
                    "vbar" => "\\|",
                    "asterisk" => "*",
                    "startsb" => "[",
                    "endsb" => "]",
                    _ => return self.attrs.get(&name).map(|v| (v.as_str(), end)),
                };
                Some((builtin, end))
            });
            match value {
                Some((v, end)) if !out.ends_with('\\') => {
                    out.push_str(v);
                    rest = &rest[end + 1..];
                }
                _ => {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn footnotes(&mut self, mut line: String) -> String {
        while let Some(at) = line.find("footnote:") {
            let after = &line[at + "footnote:".len()..];
            let Some(open) = after.find('[').filter(|&o| !after[..o].contains(char::is_whitespace)) else { break };
            let mut depth = 0usize;
            let Some(close) = after[open..].char_indices().find_map(|(i, c)| {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(open + i)
            }) else {
                break;
            };
            let id = after[..open].to_string();
            let text = after[open + 1..close].to_string();
            let key = format!("footnote-{id}");
            let number = match self.attrs.get(&key).filter(|_| !id.is_empty()) {
                Some(n) => n.clone(),
                None => {
                    self.footnotes.push(text);
                    let n = self.footnotes.len().to_string();
                    if !id.is_empty() {
                        self.attrs.insert(key, n.clone());
                    }
                    n
                }
            };
            line.replace_range(at..at + "footnote:".len() + close + 1, &format!("[{number}]"));
        }
        line
    }

    fn condition(&self, names: &str) -> bool {
        let has = |n: &str| self.attrs.contains_key(&n.trim().to_ascii_lowercase());
        if names.contains('+') { names.split('+').all(has) } else { names.split(',').any(has) }
    }

    pub fn run(&mut self, src: &str, base: &Path, depth: usize, level_offset: usize) {
        let mut conditions: Vec<bool> = vec![];
        let mut verbatim: Option<String> = None;
        for line in src.lines() {
            let t = line.trim_end();
            let active = conditions.iter().all(|&c| c);
            if let Some((directive, rest)) = ["ifdef::", "ifndef::", "ifeval::", "endif::"]
                .iter()
                .find_map(|d| t.strip_prefix(d).map(|r| (*d, r)))
                && let Some((names, body)) = rest.strip_suffix(']').and_then(|r| r.split_once('['))
            {
                let wanted = self.condition(names) == (directive == "ifdef::");
                match directive {
                    "endif::" => {
                        conditions.pop();
                    }
                    "ifeval::" => conditions.push(true),
                    _ if body.is_empty() => conditions.push(wanted),
                    _ if active && wanted => self.out.push(body.to_string()),
                    _ => {}
                }
                continue;
            }
            if !active {
                continue;
            }
            if let Some(rest) = t.strip_prefix("include::")
                && let Some((target, options)) = rest.strip_suffix(']').and_then(|r| r.split_once('['))
            {
                self.include(&self.substitute(target), options, base, depth, level_offset);
                continue;
            }
            if let Some(open) = &verbatim {
                if t == open || open.starts_with("```") && t == "```" {
                    verbatim = None;
                }
                self.out.push(line.to_string());
                continue;
            }
            if is_verbatim_delim(t) {
                verbatim = Some(t.to_string());
                self.out.push(line.to_string());
                continue;
            }
            if let Some(diagram) = self.diagram_for_image(t, base) {
                self.out.extend(diagram);
                continue;
            }
            if let Some((name, value)) = t.strip_prefix(':').and_then(|r| r.split_once(':'))
                && !name.is_empty()
                && !name.contains(char::is_whitespace)
                && (value.is_empty() || value.starts_with(' '))
            {
                let name = name.to_ascii_lowercase();
                match name.strip_prefix('!').or_else(|| name.strip_suffix('!')) {
                    Some(unset) => {
                        self.attrs.remove(unset);
                    }
                    None => {
                        let value = self.substitute(value.trim());
                        self.attrs.insert(name, value);
                    }
                }
                continue;
            }
            // a line holding only a space would vanish, so a blank block keeps a zero-width one
            let mut text = if line == "{nbsp}" { "\u{200b}".to_string() } else { self.substitute(line) };
            if level_offset > 0 {
                let level = text.chars().take_while(|&c| c == '=').count();
                if level > 0 && text[level..].starts_with(' ') {
                    text.insert_str(0, &"=".repeat(level_offset));
                }
            }
            let text = self.footnotes(text);
            self.out.push(text);
        }
    }

    /// A terminal cannot show the picture, so draw the Mermaid source kept beside it.
    fn diagram_for_image(&self, line: &str, base: &Path) -> Option<Vec<String>> {
        let (target, attrs) = line.strip_prefix("image::")?.strip_suffix(']')?.split_once('[')?;
        let dir = self.attrs.get("imagesdir").map_or("", String::as_str);
        let path = base.join(dir).join(self.substitute(target)).with_extension("mmd");
        let src = std::fs::read_to_string(path).ok()?;
        crate::mermaid::render(&src)?;
        let alt = attrs.split(',').next().unwrap_or("").trim_matches('"');
        let title = (!alt.is_empty()).then(|| format!(".{alt}"));
        let block = ["[mermaid]", "----"].into_iter().map(String::from);
        Some(title.into_iter().chain(block).chain(src.lines().map(String::from)).chain(["----".into()]).collect())
    }

    fn include(&mut self, target: &str, options: &str, base: &Path, depth: usize, level_offset: usize) {
        let path = base.join(target);
        let readable = depth < MAX_DEPTH && !target.contains("://") && Path::new(target).is_relative() && path.is_file();
        let Some(src) = readable.then(|| std::fs::read_to_string(&path).ok()).flatten() else {
            self.out.push(format!("link:{}[include: {target}]", target.replace(' ', "%20")));
            return;
        };
        let offset = options
            .split(',')
            .find_map(|o| o.trim().strip_prefix("leveloffset="))
            .and_then(|v| v.trim_matches('"').trim_start_matches('+').parse::<usize>().ok())
            .unwrap_or(0);
        self.run(&src, path.parent().unwrap_or(base), depth + 1, level_offset + offset.min(5));
    }
}
