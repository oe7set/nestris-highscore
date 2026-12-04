//! NES playfield and NEXT-piece rendering into small RGBA images.
//!
//! One NES block is 8×8 pixels (7×7 plus a 1-pixel gap), exactly like the
//! console. The playfield is 80×160 px; the UI scales it up with
//! `image-rendering: pixelated`, which keeps it sharp and costs one small
//! texture upload per change. Port of `drawBlock` / `LEVEL_COLORS` from
//! `nestris-ltm/frontend/packages/nes/src/nes.ts`.
//!
//! Pure functions (no Slint types), so they run on the core thread.

/// NES level colours [A, B] per `level % 10` (NTSC), as RGB.
pub const LEVEL_COLORS: [[[u8; 3]; 2]; 10] = [
    [[0x4a, 0x32, 0xff], [0x4a, 0xaf, 0xfe]],
    [[0x00, 0x96, 0x00], [0x6a, 0xdc, 0x00]],
    [[0xb0, 0x00, 0xd4], [0xff, 0x56, 0xff]],
    [[0x4a, 0x32, 0xff], [0x00, 0xe9, 0x00]],
    [[0xc8, 0x00, 0x7f], [0x00, 0xe6, 0x78]],
    [[0x00, 0xe6, 0x78], [0x96, 0x8d, 0xff]],
    [[0xc4, 0x1e, 0x0e], [0x66, 0x66, 0x66]],
    [[0x82, 0x00, 0xff], [0x78, 0x00, 0x41]],
    [[0x4a, 0x32, 0xff], [0xfb, 0x1c, 0x0d]],
    [[0xc4, 0x1e, 0x0e], [0xf6, 0x9b, 0x00]],
];

const WHITE: [u8; 3] = [0xff, 0xff, 0xff];
pub const BLOCK: u32 = 8;

/// An RGBA image (row-major, 4 bytes per pixel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    fn new(width: u32, height: u32) -> Self {
        // Opaque black background.
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        pixels.chunks_exact_mut(4).for_each(|p| p[3] = 0xff);
        Self { width, height, pixels }
    }

    fn put(&mut self, x: u32, y: u32, c: [u8; 3]) {
        if x < self.width && y < self.height {
            let i = ((y * self.width + x) * 4) as usize;
            self.pixels[i..i + 3].copy_from_slice(&c);
        }
    }

    fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, c);
            }
        }
    }

    #[cfg(test)]
    /// Colour at (x, y), for tests.
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

pub fn level_colors(level: i64) -> [[u8; 3]; 2] {
    LEVEL_COLORS[level.rem_euclid(10) as usize]
}

/// Draw one block. Cell ids: 1 = white block with colour-A frame (I, O, T),
/// 2 = colour A (J, S), 3 = colour B (L, Z); both solid kinds carry the
/// white shine pixels.
fn draw_block(img: &mut Rgba, cell: u8, x: u32, y: u32, colors: [[u8; 3]; 2]) {
    let inner = BLOCK - 1;
    match cell {
        1 => {
            img.rect(x, y, inner, inner, colors[0]);
            img.rect(x + 1, y + 1, inner - 2, inner - 2, WHITE);
            img.put(x, y, WHITE);
        }
        2 | 3 => {
            img.rect(x, y, inner, inner, if cell == 2 { colors[0] } else { colors[1] });
            img.put(x, y, WHITE);
            img.rect(x + 1, y + 1, 2, 1, WHITE);
            img.put(x + 1, y + 2, WHITE);
        }
        _ => {}
    }
}

/// The 10×20 playfield from the station's `live.playfield` (20 strings of
/// 10 digits, top row first). Missing or malformed rows render empty.
pub fn playfield(rows: Option<&[String]>, level: i64) -> Rgba {
    let mut img = Rgba::new(10 * BLOCK, 20 * BLOCK);
    let colors = level_colors(level);
    if let Some(rows) = rows.filter(|r| r.len() == 20) {
        for (r, row) in rows.iter().enumerate() {
            for (c, ch) in row.bytes().take(10).enumerate() {
                draw_block(&mut img, ch.wrapping_sub(b'0'), c as u32 * BLOCK, r as u32 * BLOCK, colors);
            }
        }
    }
    img
}

#[allow(dead_code)] // used by the NGF replay (phase 5)
/// Same from 200 cells (row-major from the top-left), as in NGF frames.
pub fn playfield_cells(cells: &[u8; 200], level: i64) -> Rgba {
    let mut img = Rgba::new(10 * BLOCK, 20 * BLOCK);
    let colors = level_colors(level);
    for (i, &cell) in cells.iter().enumerate() {
        draw_block(&mut img, cell, (i % 10) as u32 * BLOCK, (i / 10) as u32 * BLOCK, colors);
    }
    img
}

/// Piece shapes in a 4×2 box and their cell kind, as in the NEXT box.
fn piece(name: &str) -> Option<(&'static [(u32, u32)], u8)> {
    Some(match name {
        "T" => (&[(0, 0), (1, 0), (2, 0), (1, 1)], 1),
        "J" => (&[(0, 0), (1, 0), (2, 0), (2, 1)], 2),
        "Z" => (&[(0, 0), (1, 0), (1, 1), (2, 1)], 3),
        "O" => (&[(0, 0), (1, 0), (0, 1), (1, 1)], 1),
        "S" => (&[(1, 0), (2, 0), (0, 1), (1, 1)], 2),
        "L" => (&[(0, 0), (1, 0), (2, 0), (0, 1)], 3),
        "I" => (&[(0, 0), (1, 0), (2, 0), (3, 0)], 1),
        _ => return None,
    })
}

/// The NEXT piece in a 4×2-block image (32×16 px), centred like the console.
pub fn next_piece(name: Option<&str>, level: i64) -> Rgba {
    let mut img = Rgba::new(4 * BLOCK, 2 * BLOCK);
    if let Some((cells, kind)) = name.and_then(piece) {
        let width = cells.iter().map(|c| c.0).max().unwrap_or(0) + 1;
        let height = cells.iter().map(|c| c.1).max().unwrap_or(0) + 1;
        // Centre in half-block steps.
        let ox = (4 - width) * BLOCK / 2;
        let oy = (2 - height) * BLOCK / 2;
        for &(x, y) in cells {
            draw_block(&mut img, kind, ox + x * BLOCK, oy + y * BLOCK, level_colors(level));
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_malformed_fields_are_black() {
        let img = playfield(None, 0);
        assert_eq!((img.width, img.height), (80, 160));
        assert!(img.pixels.chunks(4).all(|p| p == [0, 0, 0, 255]));
        let short = vec!["1111111111".to_string(); 3];
        assert_eq!(playfield(Some(&short), 0), img);
    }

    #[test]
    fn blocks_have_nes_pixels() {
        let mut rows = vec!["0000000000".to_string(); 20];
        rows[19] = "1230000000".into();
        let img = playfield(Some(&rows), 0);
        let y = 19 * 8;
        let [a, b] = level_colors(0);
        // Block 1: colour-A frame, white centre, white corner pixel.
        assert_eq!(img.at(0, y), WHITE);
        assert_eq!(img.at(1, y), a);
        assert_eq!(img.at(3, y + 3), WHITE);
        // Block 2: solid A with shine; block 3: solid B.
        assert_eq!(img.at(8 + 5, y + 5), a);
        assert_eq!(img.at(8 + 1, y + 1), WHITE);
        assert_eq!(img.at(16 + 5, y + 5), b);
        // 1-pixel gap after each block.
        assert_eq!(img.at(7, y + 3), [0, 0, 0]);
    }

    #[test]
    fn level_palette_wraps() {
        assert_eq!(level_colors(19), LEVEL_COLORS[9]);
        assert_eq!(level_colors(29), LEVEL_COLORS[9]);
        assert_eq!(level_colors(18), LEVEL_COLORS[8]);
    }

    #[test]
    fn next_piece_is_centred() {
        let i = next_piece(Some("I"), 0);
        assert_eq!((i.width, i.height), (32, 16));
        assert_eq!(i.at(0, 4), WHITE, "I fills the width, half a block down");
        let o = next_piece(Some("O"), 0);
        assert_eq!(o.at(8, 0), WHITE, "O starts one block in");
        assert_eq!(next_piece(Some("?"), 0), next_piece(None, 0));
    }
}
