use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub wrap: bool,
    pub tree: bool,
    pub images: bool,
    /// `mermaid = "image"`, as opposed to `"ascii"`
    pub mermaid_image: bool,
    pub insert_numbers: bool,
    /// experimental: images from inside nvim's `:terminal`
    pub nvim_images: bool,
    pub mermaid_theme: String,
    /// `themeVariables` overrides from `[mermaid_colors]`
    pub mermaid_colors: Vec<(String, String)>,
    pub heading_font: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { wrap: true, tree: false, images: true, mermaid_image: true, insert_numbers: true, nvim_images: false, mermaid_theme: "dark".into(), mermaid_colors: vec![], heading_font: None }
    }
}

fn parse(src: &str) -> (Config, Vec<usize>) {
    let mut config = Config::default();
    let mut invalid = vec![];
    let mut colors = false;
    for (i, line) in src.lines().enumerate() {
        let line = line[..comment_at(line)].trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            colors = line == "[mermaid_colors]";
            if !colors {
                invalid.push(i + 1);
            }
            continue;
        }
        let (key, value) = line.split_once('=').map_or((line, ""), |(k, v)| (k.trim(), v.trim()));
        if colors {
            match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
                // both end up inside a Mermaid directive
                Some(color) if is_name(key) && color.chars().all(|c| c.is_ascii_alphanumeric() || "#(),.% -".contains(c)) => {
                    config.mermaid_colors.push((key.to_string(), color.to_string()));
                }
                _ => invalid.push(i + 1),
            }
            continue;
        }
        match (key, value.parse::<bool>()) {
            ("wrap", Ok(v)) => config.wrap = v,
            ("tree", Ok(v)) => config.tree = v,
            ("images", Ok(v)) => config.images = v,
            ("mermaid", _) if matches!(value, "\"ascii\"" | "\"image\"") => config.mermaid_image = value == "\"image\"",
            ("insert_numbers", Ok(v)) => config.insert_numbers = v,
            ("nvim_images", Ok(v)) => config.nvim_images = v,
            ("mermaid_theme", _) if crate::mermaid::THEMES.iter().any(|t| value == format!("\"{t}\"")) => {
                config.mermaid_theme = value.trim_matches('"').to_string();
            }
            ("heading_font", _) if value.len() > 2 && value.starts_with('"') && value.ends_with('"') => {
                config.heading_font = Some(value[1..value.len() - 1].to_string());
            }
            _ => invalid.push(i + 1),
        }
    }
    (config, invalid)
}

fn is_name(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Start of the comment; a `#` inside a quoted colour is not one.
fn comment_at(line: &str) -> usize {
    let mut quoted = false;
    line.char_indices()
        .find(|&(_, c)| {
            quoted ^= c == '"';
            c == '#' && !quoted
        })
        .map_or(line.len(), |(i, _)| i)
}

pub fn path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    dir.map(|d| d.join("tdr/config.toml"))
}

/// Sets or removes one key, leaving comments and other lines as they were.
fn update(src: &str, key: &str, value: Option<&str>) -> String {
    let mut out = String::new();
    let mut found = false;
    // keys of ours belong above the first section
    let top = src.lines().position(|l| l.trim_start().starts_with('['));
    for (i, line) in src.lines().enumerate() {
        if Some(i) == top {
            if let Some(value) = value.filter(|_| !found) {
                out.push_str(&format!("{key} = {value}\n"));
                found = true;
            }
        }
        let (body, comment) = line.split_at(comment_at(line));
        if top.is_some_and(|t| i >= t) || body.split_once('=').map_or(body, |p| p.0).trim() != key {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        found = true;
        if let Some(value) = value {
            let gap = if comment.is_empty() { "" } else { " " };
            out.push_str(&format!("{key} = {value}{gap}{comment}\n"));
        }
    }
    if let Some(value) = value.filter(|_| !found) {
        out.push_str(&format!("{key} = {value}\n"));
    }
    out
}

pub fn save(path: &Path, key: &str, value: Option<&str>) -> std::io::Result<()> {
    // writing through a symlink keeps a config linked from dotfiles linked
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let src = match std::fs::read_to_string(&path) {
        Ok(src) => src,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let result = std::fs::write(&temp, update(&src, key, value)).and_then(|_| std::fs::rename(&temp, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Returns the config and a message describing anything that was ignored.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = path() else { return Default::default() };
    match std::fs::read_to_string(&path) {
        Ok(src) => {
            let (config, invalid) = parse(&src);
            let warning = (!invalid.is_empty()).then(|| format!("設定の無効な行 {invalid:?} を無視: {}", path.display()));
            (config, warning)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_known_keys_and_reports_the_rest() {
        let (config, invalid) = parse("# c\nwrap = false # off\ntree=true\nfoo = 1\nwrap = yes\n");
        assert_eq!(config, Config { wrap: false, tree: true, ..Config::default() });
        assert_eq!(invalid, [4, 5]);
        assert_eq!(parse("").0, Config::default());
    }

    #[test]
    fn saving_keeps_comments_and_other_keys() {
        let src = "# mine\nwrap = true # keep\nfoo = 1\nheading_font = \"/a.ttf\"\n";
        let out = update(&update(src, "wrap", Some("false")), "heading_font", None);
        assert_eq!(out, "# mine\nwrap = false # keep\nfoo = 1\n");
        assert_eq!(update(&out, "tree", Some("true")), format!("{out}tree = true\n"));
    }

    #[test]
    fn colour_section_keeps_hashes_and_stays_last() {
        let src = "wrap = true\n[mermaid_colors] # mine\nbackground = \"#1e1e2e\" # base\nbad = \"'}\"\n";
        let (config, invalid) = parse(src);
        assert_eq!(config.mermaid_colors, [("background".to_string(), "#1e1e2e".to_string())]);
        assert_eq!(invalid, [4]);
        let saved = update(src, "mermaid_theme", Some("\"forest\""));
        assert!(saved.starts_with("wrap = true\nmermaid_theme = \"forest\"\n[mermaid_colors]"), "{saved}");
        assert_eq!(parse(&saved).0.mermaid_theme, "forest");
    }
}
