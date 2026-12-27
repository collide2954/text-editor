//! The logo above everything that comes from Spotify. The
//! [rules](https://developer.spotify.com/documentation/design) of Spotify require it.

use text_editor_interface::picture::png;
use text_editor_interface::{FromPlugin, Line, PictureId, Piece, Strip, Tone, cell};

use crate::corners;

/// The picture with the logo. The pictures of the albums have higher numbers.
pub const LOGO: PictureId = PictureId(0);
/// The official green logo on black at double scale. The green one is only allowed on black or white, so it
/// has its own background in every theme. Half of its height is free on each side.
const PICTURE: &[u8] = include_bytes!("logo.png");
/// The area in cells. The width limits the picture, so the logo has the same size in lines of each height.
/// The rest of the last line is empty.
const AREA: [usize; 2] = [12, 3];

/// Returns the message with the picture.
pub fn picture() -> Option<FromPlugin> {
    let decoded = corners::rounded(png(PICTURE).ok()?.0, AREA);
    let [width, height] = decoded.size;
    Some(FromPlugin::Picture { picture: LOGO, width, height, pixels: decoded.pixels })
}

/// Returns the lines with the logo and the space below it. Without the picture, they contain the name.
pub fn lines(start: usize) -> impl Iterator<Item = Line> {
    let [width, height] = AREA.map(cell);
    (0..height).map(move |row| {
        let name = (row == 0).then(|| Piece::new(start, "Spotify", Tone::Head));
        let strip = Strip { picture: LOGO, cell: cell(start), width, height, row };
        Line { pieces: name.into_iter().collect(), item: None, strip: Some(strip) }
    })
}

#[cfg(test)]
mod tests {
    use text_editor_interface::picture::pixels;

    use super::*;

    #[test]
    fn the_logo_has_the_size_and_the_free_space_of_the_rules() {
        let decoded = png(PICTURE).unwrap().0;
        let [width, height] = decoded.size.map(|size| size as usize);
        let is_logo =
            |index: &usize| decoded.pixels[index * 4..][..3].iter().any(|part| *part > 40);
        let places: Vec<_> = (0..width * height).filter(is_logo).collect();
        let range = |place: fn(usize, usize) -> usize| {
            let all = places.iter().map(|index| place(*index, width));
            all.clone().min().unwrap()..all.max().unwrap() + 1
        };
        let (columns, rows) =
            (range(|index, width| index % width), range(|index, width| index / width));
        let free = rows.len() / 2;
        assert!(columns.start >= free && columns.end + free <= width, "{columns:?}");
        assert!(rows.start >= free && rows.end + free <= height, "{rows:?}");
        // The rules allow no logo with less than 70 pixels.
        let shown = pixels(AREA.map(cell), 1.0)[0] as usize;
        assert!(columns.len() * shown / width >= 70);
        // The lines of a theme are at least 16 pixels high.
        assert!(height * shown / width <= AREA[1] * 16);
    }
}
