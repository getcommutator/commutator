//! The desktop's sprite glyphs (`commutator_term::sprite`, Ghostty's) for the
//! phones: box drawing, blocks, Powerline, Braille and legacy computing are
//! rasterized here at the cell's device-pixel size, so a phone's terminal
//! paints them exactly as the desktop does instead of taking the font's.

use commutator_term::sprite;

/// A glyph's coverage, one byte per pixel (0 clear … 255 solid), row-major
/// from the top. The surface overhangs the cell by `padding_x`/`padding_y`
/// on every side: its top-left sits that far up and left of the cell's.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerminalSprite {
    pub width: u32,
    pub height: u32,
    pub padding_x: u32,
    pub padding_y: u32,
    pub alpha: Vec<u8>,
}

/// Whether `scalar` is drawn as a sprite rather than by the font.
#[uniffi::export]
pub fn terminal_sprite_covers(scalar: u32) -> bool {
    char::from_u32(scalar).is_some_and(sprite::has_char)
}

/// `scalar` drawn for `cells` cells spanning `width`×`height` device pixels,
/// lines `thickness` pixels wide (the desktop: 5% of the font size). Nil
/// when it isn't a sprite.
#[uniffi::export]
pub fn terminal_sprite(scalar: u32, cells: u32, width: u32, height: u32, thickness: u32) -> Option<TerminalSprite> {
    let ch = char::from_u32(scalar)?;
    let metrics = sprite::Metrics {
        cell_width: width / cells.max(1),
        cell_height: height,
        box_thickness: thickness.max(1),
    };
    let drawn = sprite::render(ch, width.max(1), height.max(1), &metrics)?;
    Some(TerminalSprite {
        width: drawn.width,
        height: drawn.height,
        padding_x: drawn.padding_x,
        padding_y: drawn.padding_y,
        alpha: drawn.alpha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_corner_is_a_sprite_and_a_letter_is_not() {
        assert!(terminal_sprite_covers('┌' as u32));
        assert!(terminal_sprite_covers(0xE0B0));
        assert!(!terminal_sprite_covers('a' as u32));
        let s = terminal_sprite('█' as u32, 1, 10, 20, 1).unwrap();
        assert_eq!(s.alpha.len(), (s.width * s.height) as usize);
        // The full block covers the cell's middle pixel.
        let mid = (s.padding_y + 10) * s.width + s.padding_x + 5;
        assert_eq!(s.alpha[mid as usize], 255);
        assert!(terminal_sprite('a' as u32, 1, 10, 20, 1).is_none());
    }
}
