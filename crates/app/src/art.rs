//! Cuts the interface art out of the user's own game textures.

use std::{collections::HashMap, path::Path};

use hub_core::{
    Error, Result,
    xnb::{self, Texture},
};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{Art, Frame};

pub type Buffer = SharedPixelBuffer<Rgba8Pixel>;

/// Pixels per art pixel in the images handed to Slint.
///
/// The software renderer steps through a texture in 1/256ths of a pixel, rounded down, so drawing at
/// 3, 5, 6 or 7 physical pixels per art pixel lands just short of an art pixel's edge and makes the
/// first one too wide and the last one too narrow. With several pixels per art pixel, moving the
/// edges by `BIAS` absorbs that error.
const DENSITY: u32 = 12;
const BIAS: u32 = 1;

/// One image of `global Art`.
pub struct Piece {
    texture: &'static str,
    /// x, y, w, h in the texture; `None` takes all of it.
    rect: Option<[u32; 4]>,
    /// Factor that brings the texture to `DENSITY`.
    scale: u32,
    set: Set,
}

enum Set {
    Image(fn(&Art<'_>, Image)),
    /// Nine-slice borders in art pixels: top, right, bottom, left.
    Frame([i32; 4], fn(&Art<'_>, Frame)),
}

const fn icon(texture: &'static str, rect: [u32; 4], set: fn(&Art<'_>, Image)) -> Piece {
    Piece { texture, rect: Some(rect), scale: DENSITY, set: Set::Image(set) }
}

const fn frame(texture: &'static str, rect: [u32; 4], edges: [i32; 4], set: fn(&Art<'_>, Frame)) -> Piece {
    Piece { texture, rect: Some(rect), scale: DENSITY, set: Set::Frame(edges, set) }
}

const CURSORS: &str = "LooseSprites/Cursors";

static PIECES: &[Piece] = &[
    frame(CURSORS, [384, 373, 18, 18], [6, 6, 6, 6], |a, f| a.set_frame(f)),
    frame(CURSORS, [384, 396, 15, 15], [5, 5, 5, 5], |a, f| a.set_row(f)),
    frame(CURSORS, [432, 439, 9, 9], [3, 3, 3, 3], |a, f| a.set_button(f)),
    frame(CURSORS, [16, 368, 16, 16], [5, 5, 2, 5], |a, f| a.set_tab(f)),
    // These two are stored at 4 pixels per art pixel.
    Piece {
        texture: "Maps/MenuTiles",
        rect: Some([0, 256, 60, 60]),
        scale: DENSITY / 4,
        set: Set::Frame([4, 4, 4, 4], |a, f| a.set_bubble(f)),
    },
    Piece {
        texture: "LooseSprites/textBox",
        rect: None,
        scale: DENSITY / 4,
        set: Set::Frame([4, 4, 4, 4], |a, f| a.set_field(f)),
    },
    icon(CURSORS, [208, 320, 16, 16], |a, i| a.set_search(i)),
    icon(CURSORS, [3, 371, 10, 11], |a, i| a.set_backpack(i)),
    icon(CURSORS, [189, 423, 14, 11], |a, i| a.set_mail(i)),
    icon(CURSORS, [99, 371, 10, 10], |a, i| a.set_gamepad(i)),
    icon(CURSORS, [175, 379, 16, 15], |a, i| a.set_play(i)),
    icon(CURSORS, [337, 494, 12, 12], |a, i| a.set_close(i)),
    icon(CURSORS, [227, 425, 9, 9], |a, i| a.set_check_off(i)),
    icon(CURSORS, [236, 425, 9, 9], |a, i| a.set_check_on(i)),
    icon(CURSORS, [421, 459, 11, 12], |a, i| a.set_arrow_up(i)),
    icon(CURSORS, [421, 472, 11, 12], |a, i| a.set_arrow_down(i)),
    icon(CURSORS, [435, 463, 6, 10], |a, i| a.set_scroll_thumb(i)),
    icon(CURSORS, [403, 496, 5, 14], |a, i| a.set_alert(i)),
    icon(CURSORS, [323, 433, 9, 10], |a, i| a.set_trash(i)),
    icon(CURSORS, [346, 400, 8, 8], |a, i| a.set_star(i)),
    icon("Portraits/Pierre", [0, 0, 64, 64], |a, i| a.set_pierre(i)),
    icon("Portraits/Robin", [0, 0, 64, 64], |a, i| a.set_robin(i)),
    icon("Portraits/Wizard", [0, 0, 64, 64], |a, i| a.set_wizard(i)),
    Piece { texture: "LooseSprites/Cloudy_Ocean_BG", rect: None, scale: 1, set: Set::Image(|a, i| a.set_sky(i)) },
];

/// `None` when the rectangle lies outside the texture.
fn cut(texture: &Texture, rect: Option<[u32; 4]>, scale: u32) -> Option<Buffer> {
    let [x, y, w, h] = rect.unwrap_or([0, 0, texture.w, texture.h]);
    if x + w > texture.w || y + h > texture.h {
        return None;
    }
    let source = |i: usize, len: u32| ((i as u32 + if scale > 1 { BIAS } else { 0 }) / scale).min(len - 1);
    let mut out = Buffer::new(w * scale, h * scale);
    for (row, line) in out.make_mut_bytes().chunks_exact_mut((w * scale * 4) as usize).enumerate() {
        let start = ((y + source(row, h)) * texture.w + x) as usize * 4;
        for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = start + source(column, w) as usize * 4;
            pixel.copy_from_slice(&texture.rgba[at..at + 4]);
        }
    }
    Some(out)
}

/// Decodes every piece; call it off the UI thread and hand the result to [`apply`].
pub fn load(game_dir: &Path) -> Result<Vec<(&'static Piece, Buffer)>> {
    let content = game_dir.join("Content");
    let mut textures = HashMap::new();
    for name in PIECES.iter().map(|p| p.texture) {
        if !textures.contains_key(name) {
            let bytes = std::fs::read(content.join(name).with_extension("xnb"))?;
            textures.insert(name, xnb::decode_texture(&bytes)?);
        }
    }
    PIECES
        .iter()
        .map(|p| {
            cut(&textures[p.texture], p.rect, p.scale)
                .map(|buffer| (p, buffer))
                .ok_or_else(|| Error::new("bad_archive", format!("{}: {:?} is out of range", p.texture, p.rect)))
        })
        .collect()
}

pub fn apply(art: &Art<'_>, pieces: Vec<(&'static Piece, Buffer)>) {
    for (piece, buffer) in pieces {
        let image = Image::from_rgba8_premultiplied(buffer);
        match piece.set {
            Set::Image(set) => set(art, image),
            Set::Frame([top, right, bottom, left], set) => set(art, Frame { image, top, right, bottom, left }),
        }
    }
    art.set_density(DENSITY as i32);
    art.set_loaded(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_upscales_and_checks_bounds() {
        let texture = Texture { w: 2, h: 1, rgba: vec![1, 2, 3, 4, 5, 6, 7, 8] };
        let reds = |out: Buffer| out.as_bytes().iter().step_by(4).copied().collect::<Vec<_>>();
        assert_eq!(reds(cut(&texture, None, 1).unwrap()), [1, 5]);
        assert_eq!(reds(cut(&texture, None, 3).unwrap()), [1, 1, 5, 5, 5, 5].repeat(3));
        assert!(cut(&texture, Some([1, 0, 2, 1]), 1).is_none());
    }
}
