//! The corners of the pictures.

use text_editor_interface::cell;
use text_editor_interface::picture::{Decoded, pixels};

/// The radius of a corner in pixels of a screen without scaling. The rules of Spotify set it for the
/// pictures of the albums.
const RADIUS: u32 = 8;
/// The number of points on each side of a pixel that decide how much of it is visible.
const POINTS: u32 = 4;

/// Removes the corners of a picture for an area in cells.
pub fn rounded(mut picture: Decoded, area: [usize; 2]) -> Decoded {
    let [width, height] = picture.size;
    let shown = pixels(area.map(cell), 1.0);
    let radius = (RADIUS * width / shown[0]).max(RADIUS * height / shown[1]);
    let radius = radius.min(width / 2).min(height / 2);
    for (x, y) in (0..radius).flat_map(|y| (0..radius).map(move |x| (x, y))) {
        let part = visible(radius, x, y);
        let (right, bottom) = (width - 1 - x, height - 1 - y);
        for (x, y) in [(x, y), (right, y), (x, bottom), (right, bottom)] {
            let index = (y as usize * width as usize + x as usize) * 4 + 3;
            if let Some(alpha) = picture.pixels.get_mut(index) {
                let value = u32::from(*alpha) * part / (POINTS * POINTS);
                *alpha = u8::try_from(value).unwrap_or(u8::MAX);
            }
        }
    }
    picture
}

/// Returns the number of points of a pixel that are inside the circle of the top left corner.
fn visible(radius: u32, x: u32, y: u32) -> u32 {
    // The unit is half the distance of two points, so that each point has a whole number.
    let far = |pixel: u32, point: u32| {
        (2 * POINTS * radius).abs_diff(2 * POINTS * pixel + 2 * point + 1).pow(2)
    };
    let is_inside = |x_point: u32, y_point: u32| {
        far(x, x_point) + far(y, y_point) <= (2 * POINTS * radius).pow(2)
    };
    let points = (0..POINTS).flat_map(|y| (0..POINTS).map(move |x| (x, y)));
    points.filter(|(x, y)| is_inside(*x, *y)).map(|_| 1).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the visible part of each pixel of a white picture with round corners.
    fn alphas(size: [u32; 2], area: [usize; 2]) -> Vec<u8> {
        let pixels = vec![255; (size[0] * size[1] * 4) as usize];
        let picture = rounded(Decoded { size, pixels }, area);
        assert_eq!(picture.size, size);
        assert!(picture.pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[..3] == [255; 3]));
        picture.pixels.into_iter().skip(3).step_by(4).collect()
    }

    #[test]
    fn only_the_corners_change() {
        let alphas = alphas([240, 240], [15, 6]);
        let at = |x: usize, y: usize| alphas[y * 240 + x];
        for (x, y) in [(0, 0), (239, 0), (0, 239), (239, 239)] {
            assert_eq!(at(x, y), 0);
        }
        // The radius is 16 pixels of the picture, which are 8 pixels of the screen.
        assert_eq!(
            (at(16, 0), at(0, 16), at(120, 0), at(5, 5), at(8, 8)),
            (255, 255, 255, 255, 255)
        );
        assert!((1..255).contains(&at(4, 5)) || (1..255).contains(&at(4, 4)));
        let changed = alphas.iter().filter(|alpha| **alpha < 255).count();
        assert!((200..320).contains(&changed), "{changed}");
        let mirrored: Vec<_> = alphas.iter().rev().copied().collect();
        assert_eq!(alphas, mirrored);
    }

    #[test]
    fn a_small_picture_keeps_its_middle() {
        for size in [[1, 1], [2, 9], [64, 64], [300, 20]] {
            let alphas = alphas(size, [15, 6]);
            let middle = size[1] / 2 * size[0] + size[0] / 2;
            assert_eq!(alphas[middle as usize], 255, "{size:?}");
        }
    }
}
