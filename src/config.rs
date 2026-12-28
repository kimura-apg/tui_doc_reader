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
    pub heading_font: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { wrap: true, tree: false, images: true, mermaid_image: true, insert_numbers: true, nvim_images: false, heading_font: None }
    }
}

fn parse(src: &str) -> (Config, Vec<usize>) {
    let mut config = Config::default();
    let mut invalid = vec![];
    for (i, line) in src.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line.split_once('=').map_or((line, ""), |(k, v)| (k.trim(), v.trim()));
        match (key, value.parse::<bool>()) {
            ("wrap", Ok(v)) => config.wrap = v,
            ("tree", Ok(v)) => config.tree = v,
            ("images", Ok(v)) => config.images = v,
            ("mermaid", _) if matches!(value, "\"ascii\"" | "\"image\"") => config.mermaid_image = value == "\"image\"",
            ("insert_numbers", Ok(v)) => config.insert_numbers = v,
            ("nvim_images", Ok(v)) => config.nvim_images = v,
            ("heading_font", _) if value.len() > 2 && value.starts_with('"') && value.ends_with('"') => {
                config.heading_font = Some(value[1..value.len() - 1].to_string());
            }
            _ => invalid.push(i + 1),
        }
    }
    (config, invalid)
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
    for line in src.lines() {
        let (body, comment) = line.find('#').map_or((line, ""), |i| line.split_at(i));
        if body.split_once('=').map_or(body, |p| p.0).trim() != key {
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
}
