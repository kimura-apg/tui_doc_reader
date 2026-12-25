use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub struct Config {
    pub wrap: bool,
    pub tree: bool,
    pub images: bool,
    pub insert_numbers: bool,
    pub heading_font: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { wrap: true, tree: false, images: true, insert_numbers: true, heading_font: None }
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
            ("insert_numbers", Ok(v)) => config.insert_numbers = v,
            ("heading_font", _) if value.len() > 2 && value.starts_with('"') && value.ends_with('"') => {
                config.heading_font = Some(value[1..value.len() - 1].to_string());
            }
            _ => invalid.push(i + 1),
        }
    }
    (config, invalid)
}

/// Returns the config and a message describing anything that was ignored.
pub fn load() -> (Config, Option<String>) {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let Some(path) = dir.map(|d| d.join("tdr/config.toml")) else { return Default::default() };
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
}
