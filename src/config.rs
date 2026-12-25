use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub struct Config {
    pub wrap: bool,
    pub tree: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { wrap: true, tree: false }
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
        let entry = line.split_once('=').and_then(|(k, v)| Some((k.trim(), v.trim().parse::<bool>().ok()?)));
        match entry {
            Some(("wrap", v)) => config.wrap = v,
            Some(("tree", v)) => config.tree = v,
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
        assert_eq!(config, Config { wrap: false, tree: true });
        assert_eq!(invalid, [4, 5]);
        assert_eq!(parse("").0, Config::default());
    }
}
