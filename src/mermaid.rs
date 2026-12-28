//! Mermaid through `merman`: text art for every terminal, PNG for those that show images.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, RwLock};

use merman::ascii::AsciiRenderOptions;
use merman::svg::export::RasterOptions;
use merman::svg::{IconPack, IconRegistry};
use merman::{AsciiRequest, OperationControl, PngRequest, RenderOutput, RenderRequest, Renderer, SvgRequest};

static ART: LazyLock<Mutex<HashMap<String, Option<Vec<String>>>>> = LazyLock::new(Mutex::default);

pub fn ascii(src: &str) -> Option<Vec<String>> {
    // the editor lays out on every keystroke
    if let Some(found) = ART.lock().ok()?.get(src) {
        return found.clone();
    }
    let request = AsciiRequest { options: AsciiRenderOptions::unicode(), ..Default::default() };
    let art = match Renderer::new().render(RenderRequest::ascii(&without_icon_packs(src), OperationControl::new(), request)) {
        // the thin pointers stop short of the box they aim at
        Ok(RenderOutput::Ascii(Some(out))) => Some(out.text.trim_end().lines().map(|l| l.trim_end().replace('►', "▶").replace('◄', "◀")).collect()),
        _ => None,
    };
    ART.lock().ok()?.insert(src.to_string(), art.clone());
    art
}

/// A terminal has no icon packs, and `[logos:aws-ec2]` under every box is noise.
fn without_icon_packs(src: &str) -> String {
    if !src.lines().any(|l| l.trim_start().starts_with("architecture")) {
        return src.to_string();
    }
    let strip = |line: &str| {
        let declares = ["group ", "service "].iter().any(|k| line.trim_start().starts_with(k));
        match (declares, line.find('('), line.find(')')) {
            (true, Some(a), Some(b)) if a < b && line[a..b].contains(':') => format!("{}{}", &line[..a], &line[b + 1..]),
            _ => line.to_string(),
        }
    };
    src.lines().map(strip).collect::<Vec<_>>().join("\n")
}

pub const THEMES: [&str; 5] = ["dark", "default", "forest", "neutral", "base"];
const PACK_URL: &str = "https://raw.githubusercontent.com/iconify/icon-sets/master/json";

/// theme name and `themeVariables` overrides for pictures
static STYLE: RwLock<Option<(String, Vec<(String, String)>)>> = RwLock::new(None);

pub fn set_style(theme: &str, colors: &[(String, String)]) {
    if let Ok(mut style) = STYLE.write() {
        *style = Some((theme.to_string(), colors.to_vec()));
    }
}

/// The directive that applies the style; the config reader keeps quotes out of both parts.
fn directive() -> String {
    let style = STYLE.read().ok().and_then(|s| s.clone());
    let (theme, colors) = style.unwrap_or_else(|| (THEMES[0].to_string(), vec![]));
    let variables: Vec<String> = colors.iter().map(|(k, v)| format!("'{k}':'{v}'")).collect();
    format!("%%{{init: {{'theme':'{theme}','themeVariables':{{{}}}}}}}%%", variables.join(","))
}

fn icon_dir() -> Option<PathBuf> {
    Some(crate::config::path()?.with_file_name("icons"))
}

static ICONS: LazyLock<Option<IconRegistry>> = LazyLock::new(|| {
    let packs: Vec<Vec<u8>> = std::fs::read_dir(icon_dir()?)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| Some(within_limits(std::fs::read(p).ok()?)))
        // one broken file must not take the other packs with it
        .filter(|bytes| registry(&[bytes]).is_some())
        .collect();
    registry(&packs.iter().collect::<Vec<_>>())
});

/// merman refuses a whole pack over one huge icon (`logos` has some), so those are left out.
fn within_limits(pack: Vec<u8>) -> Vec<u8> {
    const MAX_BODY: usize = 262_144;
    let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&pack) else { return pack };
    let Some(icons) = json.get_mut("icons").and_then(|i| i.as_object_mut()) else { return pack };
    icons.retain(|_, icon| icon["body"].as_str().is_none_or(|b| b.len() <= MAX_BODY));
    let kept: std::collections::HashSet<String> = icons.keys().cloned().collect();
    if let Some(aliases) = json.get_mut("aliases").and_then(|a| a.as_object_mut()) {
        aliases.retain(|_, alias| alias["parent"].as_str().is_some_and(|p| kept.contains(p)));
    }
    serde_json::to_vec(&json).unwrap_or(pack)
}

fn registry(packs: &[&Vec<u8>]) -> Option<IconRegistry> {
    IconRegistry::from_packs(packs.iter().map(|bytes| IconPack::new(bytes.as_slice()))).ok()
}

/// `tdr icons add <name>`: fetches an Iconify icon set such as `logos`.
pub fn add_icons(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err(format!("アイコンセット名が正しくありません: {name}"));
    }
    let dir = icon_dir().ok_or("HOME がないため保存できません")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (path, part) = (dir.join(format!("{name}.json")), dir.join(format!("{name}.part")));
    let fetched = fetch(&format!("{PACK_URL}/{name}.json"), &part);
    let checked = fetched.and_then(|()| {
        let bytes = within_limits(std::fs::read(&part).map_err(|e| e.to_string())?);
        registry(&[&bytes]).ok_or_else(|| "アイコンセットとして読めません".to_string())?;
        std::fs::rename(&part, &path).map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(&part);
    checked.map(|()| path)
}

fn fetch(url: &str, to: &Path) -> Result<(), String> {
    let status = Command::new("curl").args(["-fsSL", "--max-time", "120", "-o"]).arg(to).arg(url).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err(format!("取得できません: {url}")),
        Err(e) => Err(format!("curl を実行できません: {e}")),
    }
}

/// PNG in the configured colours, `scale` times Mermaid's own pixel size.
pub fn png(src: &str, scale: f32) -> Option<Vec<u8>> {
    // a source with its own front matter or directive keeps its theme
    let themed = if src.trim_start().starts_with("---") || src.contains("%%{") {
        src.to_string()
    } else {
        format!("{}\n{src}", directive())
    };
    let mut svg = SvgRequest::default();
    if let Some(icons) = ICONS.as_ref() {
        svg.environment = svg.environment.with_icon_registry(icons.clone());
    }
    let mut options = RasterOptions::default().with_scale(scale);
    let background = STYLE.read().ok().and_then(|s| s.as_ref()?.1.iter().find(|c| c.0 == "background").map(|c| c.1.clone()));
    if let Some(color) = background {
        options = options.with_matte(color);
    }
    match Renderer::new().render(RenderRequest::png(&themed, OperationControl::new(), PngRequest { svg, options })) {
        Ok(RenderOutput::Png(Some(out))) => Some(out.bytes().to_vec()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_diagram_draws() {
        let samples = [
            "%% note\nflowchart LR\n a[利用者] --> b\n subgraph v[VPC]\n b\n end",
            "sequenceDiagram\n A->>B: hello",
            "classDiagram\n A <|-- B",
            "stateDiagram-v2\n [*] --> Idle",
            "erDiagram\n USER ||--o{ ORDER : places",
            "gantt\n dateFormat YYYY-MM-DD\n section 設計\n 要件 :a1, 2026-01-01, 10d",
            "pie\n \"犬\" : 3\n \"猫\" : 1",
            "mindmap\n root((中心))\n  枝",
            "gitGraph\n commit\n branch dev\n commit",
            "journey\n title T\n section S\n  work: 5: Me",
            "timeline\n 2024 : start",
            "architecture-beta\n group v(logos:aws-vpc)[\"VPC\"]\n service a(logos:aws-ec2)[\"web\"] in v",
        ];
        for s in samples {
            let art = ascii(s).unwrap_or_else(|| panic!("no art: {s}")).join("\n");
            assert!(!art.is_empty() && !art.contains(['►', '◄']) && !art.contains("logos:"), "{art}");
            assert!(png(s, 1.0).is_some_and(|p| p.starts_with(b"\x89PNG")), "no picture: {s}");
        }
        assert!(ascii("not a diagram").is_none());
    }
}
