//! Large headings and diagrams as images, placed with kitty's Unicode placeholders so they scroll like text.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontVec, Glyph, PxScale, ScaleFont, point};

const FIRST_ID: u32 = 0x7D_0000;
// the heading being typed reuses one id, so each keystroke replaces the previous bitmap
const EDIT_ID: u32 = FIRST_ID - 1;
const PLACEHOLDER: char = '\u{10EEEE}';
// kitty's row/column diacritics for 0, 1 and 2
const ROWS: u8 = 2;
const DIACRITICS: [char; 64] = {
    let codes: [u32; 64] = [
        0x305, 0x30D, 0x30E, 0x310, 0x312, 0x33D, 0x33E, 0x33F, 0x346, 0x34A, 0x34B, 0x34C, 0x350, 0x351, 0x352, 0x357,
        0x35B, 0x363, 0x364, 0x365, 0x366, 0x367, 0x368, 0x369, 0x36A, 0x36B, 0x36C, 0x36D, 0x36E, 0x36F, 0x483, 0x484,
        0x485, 0x486, 0x487, 0x592, 0x593, 0x594, 0x595, 0x597, 0x598, 0x599, 0x59C, 0x59D, 0x59E, 0x59F, 0x5A0, 0x5A1,
        0x5A8, 0x5A9, 0x5AB, 0x5AC, 0x5AF, 0x5C4, 0x610, 0x611, 0x612, 0x613, 0x614, 0x615, 0x616, 0x617, 0x657, 0x658,
    ];
    let mut marks = [' '; 64];
    let mut i = 0;
    while i < 64 {
        marks[i] = match char::from_u32(codes[i]) {
            Some(c) => c,
            None => ' ',
        };
        i += 1;
    }
    marks
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Image {
    pub id: u32,
    pub cols: u16,
    pub rows: u8,
}

struct Renderer {
    /// headings need it; diagrams bring their own
    font: Option<FontVec>,
    cell: (u32, u32),
    /// the terminal outside nvim, which image data goes to while nvim draws the cells
    outer: Option<Mutex<std::fs::File>>,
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
/// how many of the numbered images the terminal has received
static SENT: AtomicU32 = AtomicU32::new(0);
static DIAGRAMS: AtomicBool = AtomicBool::new(true);
/// why this terminal gets no images
static UNSUPPORTED: OnceLock<&str> = OnceLock::new();

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn set_diagrams(on: bool) {
    DIAGRAMS.store(on, Ordering::Relaxed);
}

fn renderer() -> Option<&'static Renderer> {
    RENDERER.get().filter(|_| ENABLED.load(Ordering::Relaxed))
}

fn unsupported() -> Option<&'static str> {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    // tmux needs passthrough wrapping, which is not done here
    if std::env::var_os("TMUX").is_some() {
        return Some("tmux の中では表示できません");
    }
    let kitty = std::env::var_os("KITTY_WINDOW_ID").is_some()
        || var("TERM").contains("kitty")
        || var("TERM").contains("ghostty")
        || var("TERM_PROGRAM") == "ghostty";
    (!kitty).then_some("Ghostty / kitty 以外の端末です")
}

/// Asks the terminal itself: multiplexers may leave the window's pixel size at zero. Needs raw mode.
fn query_cell() -> Option<(u32, u32)> {
    let mut tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
    // every terminal answers the device attributes request, so the read ends without a timeout
    tty.write_all(b"\x1b[16t\x1b[c").ok()?;
    let mut reply = vec![];
    let mut byte = [0];
    while reply.len() < 256 && tty.read(&mut byte).ok()? == 1 {
        reply.push(byte[0]);
        if byte[0] == b'c' && reply.windows(3).any(|w| w == b"\x1b[?") {
            break;
        }
    }
    parse_cell(&String::from_utf8_lossy(&reply))
}

/// `(width, height)` from the `CSI 6 ; height ; width t` report.
fn parse_cell(reply: &str) -> Option<(u32, u32)> {
    let (height, width) = reply.split_once("\x1b[6;")?.1.split_once('t')?.0.split_once(';')?;
    let cell: (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
    (cell.0 > 0 && cell.1 > 0).then_some(cell)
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

/// Device of the closest ancestor on another terminal: from inside `:terminal`, the one nvim runs on.
fn outer_tty() -> Option<String> {
    let ps = |pid: u32| {
        let out = Command::new("ps").args(["-o", "ppid=,tty=", "-p", &pid.to_string()]).output().ok()?;
        let out = String::from_utf8(out.stdout).ok()?;
        let mut fields = out.split_whitespace();
        Some((fields.next()?.parse::<u32>().ok()?, fields.next()?.to_string()))
    };
    let (mut pid, own) = ps(std::process::id())?;
    while pid > 1 {
        let (parent, tty) = ps(pid)?;
        if tty != own && !tty.starts_with('?') {
            return Some(format!("/dev/{tty}"));
        }
        pid = parent;
    }
    None
}

/// The outer terminal opened for writing, and its cell size.
fn open_outer() -> Option<(std::fs::File, (u32, u32))> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let tty = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NOCTTY).open(outer_tty()?).ok()?;
    let mut size = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: TIOCGWINSZ only fills the winsize it is given, for a descriptor that stays open
    if unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCGWINSZ, &mut size) } != 0 || size.ws_col == 0 || size.ws_row == 0 {
        return None;
    }
    let cell = (u32::from(size.ws_xpixel / size.ws_col), u32::from(size.ws_ypixel / size.ws_row));
    (cell.0 > 0 && cell.1 > 0).then_some((tty, cell))
}

/// Returns a message when images were wanted on a capable terminal but cannot be drawn.
pub fn init(font: Option<&str>, through_nvim: bool) -> Option<String> {
    if let Some(reason) = unsupported() {
        let _ = UNSUPPORTED.set(reason);
        return None;
    }
    let (outer, cell) = if std::env::var_os("NVIM").is_some() {
        if !through_nvim {
            let _ = UNSUPPORTED.set("nvim のターミナル内です (設定の nvim_images で試せます)");
            return None;
        }
        let Some((tty, cell)) = open_outer() else {
            let _ = UNSUPPORTED.set("nvim の外側の端末を使えません");
            return None;
        };
        (Some(Mutex::new(tty)), cell)
    } else {
        let size = ratatui::crossterm::terminal::window_size().ok();
        let from_size = size
            .filter(|s| s.width != 0 && s.height != 0 && s.columns != 0 && s.rows != 0)
            .map(|s| (u32::from(s.width / s.columns), u32::from(s.height / s.rows)));
        let Some(cell) = from_size.or_else(query_cell) else {
            let _ = UNSUPPORTED.set("端末がセルの大きさを返しません");
            return None;
        };
        (None, cell)
    };
    let font = load_font(font);
    let problem = font.is_none().then(|| "見出し用のフォントが読めないため通常表示にします (設定 heading_font)".into());
    let _ = RENDERER.set(Renderer { font, cell, outer, state: Mutex::default() });
    problem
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

/// `format` is kitty's `f=` key with the pixel size raw data needs.
fn transmit(id: u32, bytes: &[u8], format: &str, cols: u16, rows: u8) -> String {
    let data = base64(bytes);
    let mut out = String::new();
    let chunks = data.len().div_ceil(4096);
    for (i, chunk) in data.as_bytes().chunks(4096).enumerate() {
        out.push_str("\x1b_G");
        if i == 0 {
            out.push_str(&format!("a=T,U=1,q=2,{format},i={id},c={cols},r={rows},"));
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
    let image = rasterize(r.font.as_ref()?, text, level, r.cell, max_cols).map(|(pixels, cols, rows)| {
        let id = FIRST_ID + state.count;
        state.count += 1;
        let size = (u32::from(cols) * r.cell.0, u32::from(rows) * r.cell.1);
        state.pending.push(transmit(id, &pixels, &format!("f=32,s={},v={}", size.0, size.1), cols, rows));
        Image { id, cols, rows }
    });
    state.cache.insert(key, image);
    image
}

/// Cells for a `width` x `height` pixel picture, shrunk to fit the screen and the row marks.
fn fit((width, height): (u32, u32), cell: (u32, u32), max_cols: usize) -> (u16, u8) {
    let limit = DIACRITICS.len() as u32;
    let mut cols = width.div_ceil(cell.0).clamp(1, max_cols as u32);
    let mut rows = (cols * cell.0 * height).div_ceil(width.max(1) * cell.1).max(1);
    if rows > limit {
        cols = (limit * cell.1 * width / (height * cell.0)).clamp(1, cols);
        rows = limit;
    }
    (cols as u16, rows as u8)
}

/// Drops drawn diagrams so that they are drawn again, as after a colour change.
pub fn forget_diagrams() {
    if let Some(mut state) = RENDERER.get().and_then(|r| r.state.lock().ok()) {
        state.cache.retain(|key, _| key.1 != 0);
    }
}

/// Why a diagram is text although pictures were asked for.
pub fn diagram_problem() -> Option<&'static str> {
    if !DIAGRAMS.load(Ordering::Relaxed) {
        return None;
    }
    // neither is set before `init`, as in tests
    UNSUPPORTED.get().copied().or_else(|| RENDERER.get().map(|_| "図の描画に失敗しました"))
}

/// Picture of a Mermaid diagram, or `None` to show it as text.
/// `place` keeps two copies of one diagram apart: an image id must not move to another spot.
pub fn diagram(source: &str, max_cols: usize, place: usize) -> Option<Image> {
    let r = RENDERER.get().filter(|_| DIAGRAMS.load(Ordering::Relaxed))?;
    if max_cols == 0 {
        return None;
    }
    let mut state = r.state.lock().ok()?;
    let key = (format!("{place}\0{source}"), 0, max_cols);
    if let Some(&found) = state.cache.get(&key) {
        return found;
    }
    // diagram text comes out about as large as terminal text: 16px on a 0.6em cell
    let image = crate::mermaid::png(source, r.cell.0 as f32 / 9.6).and_then(|png| {
        let side = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
        let (cols, rows) = fit((side(16)?, side(20)?), r.cell, max_cols);
        let id = FIRST_ID + state.count;
        state.count += 1;
        state.pending.push(transmit(id, &png, "f=100", cols, rows));
        Some(Image { id, cols, rows })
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
    let font = r.font.as_ref()?;
    let mut state = r.state.lock().ok()?;
    let key = (text.to_string(), level, max_cols);
    if state.editing.as_ref().is_none_or(|(k, _)| *k != key) {
        let image = rasterize(font, &shown, level, r.cell, max_cols).map(|(mut pixels, cols, rows)| {
            if faint {
                pixels.chunks_mut(4).for_each(|p| p[3] /= 3);
            }
            let size = (u32::from(cols) * r.cell.0, u32::from(rows) * r.cell.1);
            state.edit_pending = Some(transmit(EDIT_ID, &pixels, &format!("f=32,s={},v={}", size.0, size.1), cols, rows));
            Image { id: EDIT_ID, cols, rows }
        });
        state.editing = Some((key, image));
    }
    let image = state.editing.as_ref()?.1?;
    Some((image, column(font, text, before, level, r.cell, max_cols)))
}

/// Cells must not name an image before its data arrived: data and cells may take separate routes.
pub fn ready(id: u32) -> bool {
    id == EDIT_ID || id < FIRST_ID + SENT.load(Ordering::Relaxed)
}

/// The text of one row of an image; its foreground colour must be `Rgb` of the id's bytes.
pub fn placeholder(row: u8, cols: u16) -> String {
    let mut out = String::from(PLACEHOLDER);
    out.push(DIACRITICS[usize::from(row).min(DIACRITICS.len() - 1)]);
    out.push(DIACRITICS[0]);
    out.extend(std::iter::repeat_n(PLACEHOLDER, usize::from(cols.saturating_sub(1))));
    out
}

/// Writes one image command to the terminal that shows the images.
fn send(out: &mut impl Write, escape: &str) -> std::io::Result<()> {
    let Some(outer) = RENDERER.get().and_then(|r| r.outer.as_ref()) else { return out.write_all(escape.as_bytes()) };
    let Ok(mut tty) = outer.lock() else { return Ok(()) };
    // one write per chunk, so that nvim's own output cannot land inside a sequence
    for chunk in escape.split_inclusive("\x1b\\") {
        tty.write_all(chunk.as_bytes())?;
    }
    Ok(())
}

/// Sends new images; true if the frame that refers to them has to be drawn again.
pub fn flush(out: &mut impl Write) -> std::io::Result<bool> {
    let Some(mut state) = RENDERER.get().and_then(|r| r.state.lock().ok()) else { return Ok(false) };
    // the heading being typed keeps its cells, so replacing its bitmap needs no redraw
    if let Some(escape) = state.edit_pending.take() {
        send(out, &escape)?;
        out.flush()?;
    }
    if state.pending.is_empty() {
        return Ok(false);
    }
    for escape in state.pending.drain(..) {
        send(out, &escape)?;
    }
    out.flush()?;
    SENT.store(state.count, Ordering::Relaxed);
    Ok(true)
}

pub fn cleanup(out: &mut impl Write) -> std::io::Result<()> {
    let Some(state) = RENDERER.get().and_then(|r| r.state.lock().ok()) else { return Ok(()) };
    let edited = state.editing.as_ref().map(|_| EDIT_ID);
    for id in (FIRST_ID..FIRST_ID + state.count).chain(edited) {
        send(out, &format!("\x1b_Ga=d,d=I,q=2,i={id}\x1b\\"))?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_the_screen_and_the_row_marks() {
        assert_eq!(fit((200, 100), (10, 20), 80), (20, 5));
        assert_eq!(fit((2000, 1000), (10, 20), 80), (80, 20));
        assert_eq!(fit((1000, 4000), (10, 20), 100), (32, 64));
    }

    #[test]
    fn reads_the_cell_size_report() {
        assert_eq!(parse_cell("\x1b[6;31;16t\x1b[?62;22c"), Some((16, 31)));
        assert_eq!(parse_cell("\x1b[?62;22c"), None);
        assert_eq!(parse_cell("\x1b[6;0;0t"), None);
    }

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
