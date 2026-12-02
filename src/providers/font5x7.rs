//! Tiny 5×7 bitmap font for on-screen text (`banner`).
//!
//! Pure, dependency-free, in-process: glyphs are defined as ASCII art
//! (7 rows × 5 cells per glyph) in [`GLYPHS`] and parsed once into a
//! lookup on first use. Lowercase letters render as their uppercase
//! form; any unknown character renders as a hollow box, so a banner
//! never silently drops text. The painter ([`paint_text`]) is the only
//! consumer, so the banner needs no compositor text protocol and no
//! external font library.
//!
//! Cell size is 5×7 logical pixels at scale 1; the banner tool may
//! scale the whole bitmap by an integer factor.

use std::collections::HashMap;
use std::sync::LazyLock;

/// `(char, [7 rows of 5 cells])` pairs as ASCII art (`#` = on, `.` = off).
/// Lowercase renders as uppercase; unknown characters render as a hollow
/// box, so a banner never silently drops text.
pub const GLYPHS: &[(char, [&str; 7])] = &[
    (' ', [".....", ".....", ".....", ".....", ".....", ".....", "....."]),
    ('!', ["..#..", "..#..", "..#..", "..#..", "..#..", ".....", "..#.."]),
    ('"', ["..#..", "..#..", "..#..", ".....", ".....", ".....", "....."]),
    ('#', [".#.#.", ".#.#.", "#####", ".#.#.", "#####", ".#.#.", ".#.#."]),
    ('$', ["..#..", ".####", "#.#..", ".###.", "..#.#", "####.", "..#.."]),
    ('%', ["##...", "##..#", "...#.", "..#..", ".#...", "#..##", "...##"]),
    ('&', [".###.", "#...#", "#..#.", ".##..", "#..#.", "#...#", ".##.#"]),
    ('\'', ["..#..", "..#..", "..#..", ".....", ".....", ".....", "....."]),
    ('(', ["...#.", "..#..", "..#..", "..#..", "..#..", "..#..", "...#."]),
    (')', [".#...", "..#..", "..#..", "..#..", "..#..", "..#..", ".#..."]),
    ('*', [".....", "..#..", "#.#.#", ".###.", "#.#.#", "..#..", "....."]),
    ('+', [".....", "..#..", "..#..", "#####", "..#..", "..#..", "....."]),
    (',', [".....", ".....", ".....", ".....", ".....", "..#..", ".#..." ]),
    ('-', [".....", ".....", ".....", "#####", ".....", ".....", "....."]),
    ('.', [".....", ".....", ".....", ".....", ".....", "..#..", "..#.."]),
    ('/', ["....#", "...#.", "...#.", "..#..", ".#...", ".#...", "#...."]),
    ('0', [".###.", "#...#", "#..#.", "#.#.#", ".#..#", "#...#", ".###."]),
    ('1', ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    ('2', [".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####"]),
    ('3', ["#####", "...#.", "..#..", "...#.", "....#", "#...#", ".###."]),
    ('4', ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#."]),
    ('5', ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."]),
    ('6', ["..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###."]),
    ('7', ["#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#..." ]),
    ('8', [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."]),
    ('9', [".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##.."]),
    (':', [".....", "..#..", "..#..", ".....", "..#..", "..#..", "....."]),
    (';', [".....", "..#..", "..#..", ".....", "..#..", ".#...", "....."]),
    ('<', ["...#.", "..#..", ".#...", "#....", ".#...", "..#..", "...#."]),
    ('=', [".....", ".....", "#####", ".....", "#####", ".....", "....."]),
    ('>', [".#...", "..#..", "...#.", "....#", "...#.", "..#..", ".#..." ]),
    ('?', [".###.", "#...#", "....#", "...#.", "..#..", ".....", "..#.."]),
    ('@', [".###.", "#...#", "#.###", "#.###", "#.###", "#....", ".###."]),
    ('A', [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    ('B', ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."]),
    ('C', [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###."]),
    ('D', ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."]),
    ('E', ["#####", "#....", "#....", "####.", "#....", "#....", "#####"]),
    ('F', ["#####", "#....", "#....", "####.", "#....", "#....", "#...."]),
    ('G', [".###.", "#...#", "#....", "#.###", "#...#", "#...#", ".####"]),
    ('H', ["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"]),
    ('I', [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    ('J', ["..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##.."]),
    ('K', ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"]),
    ('L', ["#....", "#....", "#....", "#....", "#....", "#....", "#####"]),
    ('M', ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"]),
    ('N', ["#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#", "#...#"]),
    ('O', [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."]),
    ('P', ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."]),
    ('Q', [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"]),
    ('R', ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"]),
    ('S', [".####", "#....", "#....", ".###.", "....#", "....#", "####."]),
    ('T', ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."]),
    ('U', ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."]),
    ('V', ["#...#", "#...#", "#...#", "#...#", "#...#", ".#.#.", "..#.."]),
    ('W', ["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "##.##", "#...#"]),
    ('X', ["#...#", "#...#", ".#.#.", "..#..", ".#.#.", "#...#", "#...#"]),
    ('Y', ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#.."]),
    ('Z', ["#####", "....#", "...#.", "..#..", ".#...", "#....", "#####"]),
    ('[', [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    ('\\', ["#....", ".#...", ".#...", "..#..", "...#.", "...#.", "....#"]),
    (']', [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."]),
    ('^', ["..#..", ".#.#.", "#...#", ".....", ".....", ".....", "....."]),
    ('_', [".....", ".....", ".....", ".....", ".....", ".....", "#####"]),
    ('`', ["..#..", ".#...", ".....", ".....", ".....", ".....", "....."]),
    ('{', ["...#.", "..#..", "..#..", ".#...", "..#..", "..#..", "...#."]),
    ('|', ["..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."]),
    ('}', [".#...", "..#..", "..#..", "...#.", "..#..", "..#..", ".#..." ]),
    ('~', [".....", ".....", ".##.#", "#.##.", ".....", ".....", "....."]),
];

/// Character advance: 5 pixels of glyph plus 1 pixel of inter-glyph
/// spacing.
pub const ADVANCE: i32 = 6;

/// Glyph cell size at scale 1.
pub const CELL_W: i32 = 5;
pub const CELL_H: i32 = 7;

/// Lookup built once from [`GLYPHS`]: char -> 7 rows of 5 bits.
static LOOKUP: LazyLock<HashMap<char, [u8; 7]>> = LazyLock::new(|| {
    GLYPHS
        .iter()
        .map(|(c, rows)| (*c, rows.map(row_bits)))
        .collect()
});

fn row_bits(row: &str) -> u8 {
    row.bytes().enumerate().fold(0, |acc, (x, b)| {
        if b == b'#' {
            acc | (1 << (4 - x))
        } else {
            acc
        }
    })
}

/// The bitmap for `c`, or the hollow-box fallback for characters with
/// no glyph. Lowercase maps to uppercase.
fn glyph(c: char) -> [u8; 7] {
    let c = c.to_ascii_uppercase();
    LOOKUP.get(&c).copied().unwrap_or(BOX)
}

const BOX: [u8; 7] = [
    0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111,
];

/// Width in pixels of `text` at scale 1 (advance per char minus the
/// trailing spacing).
pub fn text_width(text: &str) -> i32 {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        0
    } else {
        chars.len() as i32 * ADVANCE - 1
    }
}

/// Paint `text` into `buf` (w*h*4 ARGB8888 premultiplied) at scale
/// `scale` (>= 1) with top-left at `(ox, oy)` and `fg` colour. Only the
/// foreground glyph pixels are written - the caller paints the banner
/// background box first (this function is transparent elsewhere).
#[allow(clippy::too_many_arguments)]
pub fn paint_text(
    buf: &mut [u8],
    w: u32,
    h: u32,
    text: &str,
    ox: i32,
    oy: i32,
    scale: i32,
    fg: u32,
) {
    let scale = scale.max(1);
    let mut cx = ox;
    for c in text.chars() {
        let g = glyph(c);
        for (ry, row) in g.iter().enumerate() {
            for rx in 0..5 {
                if row & (1 << (4 - rx)) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let px = cx + rx * scale + sx;
                        let py = oy + ry as i32 * scale + sy;
                        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                            continue;
                        }
                        let i = ((py as u32 * w + px as u32) * 4) as usize;
                        buf[i..i + 4].copy_from_slice(&fg.to_le_bytes());
                    }
                }
            }
        }
        cx += ADVANCE * scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_is_seven_rows_of_five_bits() {
        for (c, rows) in GLYPHS {
            assert!(c.is_ascii() || *c == ' ', "glyph {c:?}");
            assert_eq!(rows.len(), 7, "glyph {c:?} row count");
            for row in rows {
                assert_eq!(row.len(), 5, "glyph {c:?} row width");
                assert!(
                    row.bytes().all(|b| b == b'#' || b == b'.'),
                    "glyph {c:?} has an invalid cell"
                );
            }
        }
    }

    #[test]
    fn space_is_blank_and_box_is_filled() {
        assert_eq!(glyph(' '), [0u8; 7]);
        assert_eq!(glyph('\u{1F600}'), BOX); // emoji -> hollow box
        assert_eq!(glyph('a'), glyph('A')); // lowercase folds up
    }

    #[test]
    fn text_width_advances_per_char() {
        assert_eq!(text_width(""), 0);
        assert_eq!(text_width("A"), 5);
        assert_eq!(text_width("AB"), 11); // 5 + 1 + 5
        assert_eq!(text_width("abc"), 17); // 3*6 - 1
    }

    #[test]
    fn paint_text_puts_pixels() {
        let (w, h) = (40u32, 20u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let fg = 0xFFFF_FFFFu32; // opaque white
        paint_text(&mut buf, w, h, "A", 2, 2, 1, fg);
        // Glyph 'A' top row is .###. -> pixels at x=3..5 (cx=2 -> rx 1..3).
        let px = |x: u32, y: u32| -> u32 {
            let i = ((y * w + x) * 4) as usize;
            u32::from_le_bytes(buf[i..i + 4].try_into().unwrap())
        };
        // Foreground pixel present in row 0.
        assert_eq!(px(3, 2), fg);
        // 'A' row 3 is ##### - all filled.
        assert_eq!(px(3, 5), fg);
        // Left of the glyph (spacing/background) is untouched (0).
        assert_eq!(px(2, 2), 0);
    }
}
