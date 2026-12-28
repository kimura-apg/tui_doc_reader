use std::io::Write;
use std::path::{Path, PathBuf};

pub const ZSH: &str = r#"_tdr() {
  if (( CURRENT == 2 )); then
    local -a commands=('update:update tdr to the latest version' 'config:view and edit settings' 'icons:add an icon set for diagrams' 'completions:print a shell completion script' '--version:show the version')
    _describe -t commands command commands
    _files -g '*.(md|markdown|adoc|asciidoc)(-.)'
  elif [[ $words[2] == icons ]]; then
    (( CURRENT == 3 )) && compadd add
  elif [[ $words[2] == completions ]]; then
    compadd zsh
  fi
}
(( $+functions[compdef] )) && compdef _tdr tdr
"#;

/// Adds completion to zsh on the first run, since `cargo install` cannot run a hook.
/// Returns a notice only when `.zshrc` was changed.
pub fn auto_setup() -> Option<String> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let zdotdir = std::env::var_os("ZDOTDIR").map_or_else(|| home.clone(), PathBuf::from);
    install(&crate::config::path()?.with_file_name("completion.zsh"), &zdotdir.join(".zshrc"), &home)
        .unwrap_or_else(|e| Some(format!("zsh の補完を設定できません: {e}")))
}

/// The script file marks that setup ran, so a line the user removes from `.zshrc` stays removed.
fn install(script: &Path, rc: &Path, home: &Path) -> std::io::Result<Option<String>> {
    if let Ok(old) = std::fs::read_to_string(script) {
        if old != ZSH {
            std::fs::write(script, ZSH)?;
        }
        return Ok(None);
    }
    // without a .zshrc the user does not run zsh
    let Ok(current) = std::fs::read_to_string(rc) else { return Ok(None) };
    let shown = script.strip_prefix(home).map_or_else(|_| script.display().to_string(), |p| format!("$HOME/{}", p.display()));
    let line = format!("[[ -f \"{shown}\" ]] && source \"{shown}\"");
    if let Some(dir) = script.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if !current.contains(&line) {
        let gap = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
        write!(std::fs::OpenOptions::new().append(true).open(rc)?, "{gap}\n# tdr completion\n{line}\n")?;
    }
    std::fs::write(script, ZSH)?;
    Ok(Some(format!("zsh の補完を追加しました。exec zsh で有効になります ({})", rc.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_adds_one_line_and_respects_its_removal() {
        let home = std::env::temp_dir().join(format!("tdr-completion-{}", std::process::id()));
        let (script, rc) = (home.join(".config/tdr/completion.zsh"), home.join(".zshrc"));
        std::fs::create_dir_all(&home).unwrap();
        assert!(install(&script, &rc, &home).unwrap().is_none() && !rc.exists());
        std::fs::write(&rc, "alias a=b").unwrap();
        assert!(install(&script, &rc, &home).unwrap().is_some());
        assert_eq!(
            std::fs::read_to_string(&rc).unwrap(),
            "alias a=b\n\n# tdr completion\n[[ -f \"$HOME/.config/tdr/completion.zsh\" ]] && source \"$HOME/.config/tdr/completion.zsh\"\n"
        );
        std::fs::write(&rc, "alias a=b\n").unwrap();
        assert!(install(&script, &rc, &home).unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), "alias a=b\n");
        std::fs::remove_dir_all(home).unwrap();
    }
}
