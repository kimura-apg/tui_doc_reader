//! Large headings as images, placed with kitty's Unicode placeholders so they scroll like text.

use std::collections::HashMap;
use std::io::Write;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontVec, Glyph, PxScale, ScaleFont, point};

const FIRST_ID: u32 = 0x7D_0000;
// the heading being typed reuses one id, so each keystroke replaces the previous bitmap
const EDIT_ID: u32 = FIRST_ID - 1;
const PLACEHOLDER: char = '\u{10EEEE}';
// kitty's row/column diacritics for 0, 1 and 2
const ROWS: u8 = 2;
const DIACRITICS: [char; 3] = ['\u{0305}', '\u{030D}', '\u{030E}'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Image {
    pub id: u32,
    pub cols: u16,
    pub rows: u8,
}

struct Renderer {
    font: FontVec,
    cell: (u32, u32),
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    cache: HashMap<(String, u8, usize), Option<Image>>,
    pending: Vec<String>,
    count: u32,
    editing: Option<((String, u8, usize), Option<Image>)>,
    edit_pending: Option<String>,
}

static RENDERER: OnceLock<Renderer> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

fn renderer() -> Option<&'static Renderer> {
    RENDERER.get().filter(|_| ENABLED.load(Ordering::Relaxed))
}

fn supported() -> bool {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    // tmux needs passthrough wrapping, which is not done here
    std::env::var_os("TMUX").is_none()
        && (std::env::var_os("KITTY_WINDOW_ID").is_some()
            || var("TERM").contains("kitty")
            || var("TERM").contains("ghostty")
            || var("TERM_PROGRAM") == "ghostty")
}

fn load_font(path: Option<&str>) -> Option<FontVec> {
    let load = |path: &str, index: u32| FontVec::try_from_vec_and_index(std::fs::read(path).ok()?, index).ok();
    if let Some(path) = path {
        return load(path, 0);
    }
    for path in ["/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc", "/System/Library/Fonts/Hiragino Sans GB.ttc"] {
        if let Some(font) = load(path, 0) {
            return Some(font);
        }
    }
    let found = Command::new("fc-match").args(["-f", "%{file}|%{index}", "sans:bold:lang=ja"]).output().ok()?;
    let found = String::from_utf8(found.stdout).ok()?;
    let (path, index) = found.split_once('|')?;
    load(path, index.trim().parse().unwrap_or(0))
}

/// Returns a message when images were wanted on a capable terminal but cannot be drawn.
pub fn init(font: Option<&str>) -> Option<String> {
    if !supported() {
        return None;
    }
    let size = ratatui::crossterm::terminal::window_size().ok()?;
    if size.width == 0 || size.height == 0 || size.columns == 0 || size.rows == 0 {
        return None;
    }
    let cell = (u32::from(size.width / size.columns), u32::from(size.height / size.rows));
    let Some(font) = load_font(font) else {
        return Some("見出し用のフォントが読めないため通常表示にします (設定 heading_font)".into());
    };
    let _ = RENDERER.set(Renderer { font, cell, state: Mutex::default() });
    None
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { TABLE[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn advance(font: &FontVec, text: &str, size: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size));
    text.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum()
}

/// Shrinks `size` until `text` fits in `max_cols` cells.
fn fitted(font: &FontVec, text: &str, size: f32, cell: (u32, u32), max_cols: usize) -> f32 {
    let max_width = (max_cols as u32 * cell.0) as f32;
    size * (max_width / advance(font, text, size)).min(1.0)
}

fn glyph_size(font: &FontVec, level: u8, cell: (u32, u32)) -> f32 {
    // Notion draws h1, h2 and h3 at 30, 24 and 20px over a 16px body
    let ratio = match level {
        1 => 30.0 / 16.0,
        2 => 24.0 / 16.0,
        _ => 20.0 / 16.0,
    };
    // monospace cells are about 0.6em wide; ab_glyph sizes by ascent + descent rather than em
    let em = cell.0 as f32 / 0.6 * ratio;
    (em * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0)).min((ROWS as u32 * cell.1) as f32)
}

fn column(font: &FontVec, text: &str, before: &str, level: u8, cell: (u32, u32), max_cols: usize) -> u16 {
    let size = fitted(font, text, glyph_size(font, level, cell), cell, max_cols);
    (advance(font, before, size) / cell.0 as f32).round() as u16
}

/// RGBA bitmap `cols` x `rows` cells with `text` drawn in it, or `None` if a glyph is missing.
fn rasterize(font: &FontVec, text: &str, level: u8, cell: (u32, u32), max_cols: usize) -> Option<(Vec<u8>, u16, u8)> {
    let color = match level {
        1 => [197, 134, 192],
        2 => [86, 182, 194],
        _ => [152, 195, 121],
    };
    let rows = ROWS;
    let height = u32::from(rows) * cell.1;
    if text.chars().any(|c| !c.is_whitespace() && font.glyph_id(c).0 == 0) {
        return None;
    }
    let size = fitted(font, text, glyph_size(font, level, cell), cell, max_cols);
    let cols = (advance(font, text, size) / cell.0 as f32).ceil().clamp(1.0, max_cols as f32) as u16;
    let width = u32::from(cols) * cell.0;
    let scaled = font.as_scaled(PxScale::from(size));
    // bottom aligned, so the spare space sits above the heading
    let baseline = height as f32 - scaled.height() + scaled.ascent();
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut x = 0.0;
    for c in text.chars() {
        let id = font.glyph_id(c);
        let glyph: Glyph = id.with_scale_and_position(PxScale::from(size), point(x, baseline));
        x += scaled.h_advance(id);
        let Some(outline) = font.outline_glyph(glyph) else { continue };
        let bounds = outline.px_bounds();
        outline.draw(|dx, dy, coverage| {
            let px = bounds.min.x as i32 + dx as i32;
            let py = bounds.min.y as i32 + dy as i32;
            if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                let at = ((py as u32 * width + px as u32) * 4) as usize;
                let alpha = (coverage.clamp(0.0, 1.0) * 255.0) as u8;
                pixels[at..at + 3].copy_from_slice(&color);
                pixels[at + 3] = pixels[at + 3].max(alpha);
            }
        });
    }
    Some((pixels, cols, rows))
}

fn transmit(id: u32, pixels: &[u8], size: (u32, u32), cols: u16, rows: u8) -> String {
    let data = base64(pixels);
    let mut out = String::new();
    let chunks = data.len().div_ceil(4096);
    for (i, chunk) in data.as_bytes().chunks(4096).enumerate() {
        out.push_str("\x1b_G");
        if i == 0 {
            out.push_str(&format!("a=T,U=1,q=2,f=32,i={id},s={},v={},c={cols},r={rows},", size.0, size.1));
        }
        out.push_str(&format!("m={};", u8::from(i + 1 < chunks)));
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push_str("\x1b\\");
    }
    out
}

pub fn image(text: &str, level: u8, max_cols: usize) -> Option<Image> {
    let r = renderer()?;
    if !(1..=3).contains(&level) || text.trim().is_empty() || max_cols == 0 {
        return None;
    }
    let mut state = r.state.lock().ok()?;
    let key = (text.to_string(), level, max_cols);
    if let Some(&found) = state.cache.get(&key) {
        return found;
    }
    let image = rasterize(&r.font, text, level, r.cell, max_cols).map(|(pixels, cols, rows)| {
        let id = FIRST_ID + state.count;
        state.count += 1;
        let size = (u32::from(cols) * r.cell.0, u32::from(rows) * r.cell.1);
        state.pending.push(transmit(id, &pixels, size, cols, rows));
        Image { id, cols, rows }
    });
    state.cache.insert(key, image);
    image
}

/// Image of the heading being typed, and the cell column of the cursor after `before`.
pub fn editing(text: &str, before: &str, level: u8, max_cols: usize) -> Option<(Image, u16)> {
    let r = renderer()?;
    if !(1..=3).contains(&level) || max_cols == 0 {
        return None;
    }
    // an empty heading shows its level in grey, so typing the marker visibly changes the line
    let (shown, faint) = match text {
        "" => (format!("見出し {level}"), true),
        _ => (text.to_string(), false),
    };
    let mut state = r.state.lock().ok()?;
    let key = (text.to_string(), level, max_cols);
    if state.editing.as_ref().is_none_or(|(k, _)| *k != key) {
        let image = rasterize(&r.font, &shown, level, r.cell, max_cols).map(|(mut pixels, cols, rows)| {
            if faint {
                pixels.chunks_mut(4).for_each(|p| p[3] /= 3);
            }
            let size = (u32::from(cols) * r.cell.0, u32::from(rows) * r.cell.1);
            state.edit_pending = Some(transmit(EDIT_ID, &pixels, size, cols, rows));
            Image { id: EDIT_ID, cols, rows }
        });
        state.editing = Some((key, image));
    }
    let image = state.editing.as_ref()?.1?;
    Some((image, column(&r.font, text, before, level, r.cell, max_cols)))
}

/// The text of one row of an image; its foreground colour must be `Rgb` of the id's bytes.
pub fn placeholder(row: u8, cols: u16) -> String {
    let mut out = String::from(PLACEHOLDER);
    out.push(DIACRITICS[usize::from(row).min(2)]);
    out.push(DIACRITICS[0]);
    out.extend(std::iter::repeat_n(PLACEHOLDER, usize::from(cols.saturating_sub(1))));
    out
}

/// Sends new images; true if the frame that refers to them has to be drawn again.
pub fn flush(out: &mut impl Write) -> std::io::Result<bool> {
    let Some(mut state) = RENDERER.get().and_then(|r| r.state.lock().ok()) else { return Ok(false) };
    // the heading being typed keeps its cells, so replacing its bitmap needs no redraw
    if let Some(escape) = state.edit_pending.take() {
        out.write_all(escape.as_bytes())?;
        out.flush()?;
    }
    if state.pending.is_empty() {
        return Ok(false);
    }
    for escape in state.pending.drain(..) {
        out.write_all(escape.as_bytes())?;
    }
    out.flush()?;
    Ok(true)
}

pub fn cleanup(out: &mut impl Write) -> std::io::Result<()> {
    let Some(state) = RENDERER.get().and_then(|r| r.state.lock().ok()) else { return Ok(()) };
    let edited = state.editing.as_ref().map(|_| EDIT_ID);
    for id in (FIRST_ID..FIRST_ID + state.count).chain(edited) {
        write!(out, "\x1b_Ga=d,d=I,q=2,i={id}\x1b\\")?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_draws() {
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man!"), "TWFuIQ==");
        // skipped on machines without a usable font
        let Some(font) = load_font(None) else { return };
        let (pixels, cols, rows) = rasterize(&font, "見出し A", 1, (10, 20), 80).unwrap();
        assert_eq!(pixels.len(), usize::from(cols) * 10 * usize::from(rows) * 20 * 4);
        assert!(pixels.chunks(4).any(|p| p[3] > 200));
        let wide = |level| rasterize(&font, "見出し見出し", level, (10, 20), 80).unwrap().1;
        assert!(wide(1) > wide(2) && wide(2) > wide(3));
        let size = (10, 20);
        assert_eq!(column(&font, "見出し", "", 2, size, 80), 0);
        assert_eq!(column(&font, "見出し", "見出し", 2, size, 80), rasterize(&font, "見出し", 2, size, 80).unwrap().1);
        // six full-width glyphs at 30px on a 10px cell: about 30em-px, 18 cells
        assert!((17..=20).contains(&wide(1)), "{}", wide(1));
        assert!(rasterize(&font, "長い見出し".repeat(20).as_str(), 2, (10, 20), 30).unwrap().1 <= 30);
    }
}
