//! Mermaid through `merman`: text art for every terminal, PNG for those that show images.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use merman::ascii::AsciiRenderOptions;
use merman::svg::export::RasterOptions;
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

/// PNG on a dark background, `scale` times Mermaid's own pixel size.
pub fn png(src: &str, scale: f32) -> Option<Vec<u8>> {
    // a source with its own front matter or directive keeps its theme
    let themed = if src.trim_start().starts_with("---") || src.contains("%%{") {
        src.to_string()
    } else {
        format!("%%{{init: {{'theme':'dark'}}}}%%\n{src}")
    };
    let request = PngRequest { svg: SvgRequest::default(), options: RasterOptions::default().with_scale(scale) };
    match Renderer::new().render(RenderRequest::png(&themed, OperationControl::new(), request)) {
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
