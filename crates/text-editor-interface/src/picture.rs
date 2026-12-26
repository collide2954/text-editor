//! The pictures of a plugin, and their size in the cells of a view.

#[cfg(any(feature = "jpeg", feature = "png"))]
mod decode;

#[cfg(feature = "jpeg")]
pub use decode::jpeg;
#[cfg(feature = "png")]
pub use decode::png;
#[cfg(any(feature = "jpeg", feature = "png"))]
pub use decode::{Decoded, fitted};

/// The width and the height of a cell in pixels. A window has almost the same cells, unless a
/// theme sets another height of the lines.
const CELL: [f64; 2] = [8.4, 20.0];

/// The number of pixels for each pixel of a screen without scaling, so that a picture is also sharp
/// on a finer screen.
pub const SHARPNESS: f32 = 2.0;

/// Returns the cells and the rows that a picture with this size in pixels covers. The area is at
/// most as large as `most`, and the picture is not enlarged.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "the area is not larger than the window"
)]
pub fn area(size: [u32; 2], most: [usize; 2]) -> [usize; 2] {
    let size = size.map(|pixels| f64::from(pixels.max(1)));
    let scale = |index: usize| most[index].max(1) as f64 * CELL[index] / size[index];
    let scale = scale(0).min(scale(1)).min(1.0);
    // A size that fits exactly can come out a little too large.
    let count = |index: usize| (size[index] * scale / CELL[index] - 1e-6).ceil() as usize;
    [count(0).max(1), count(1).max(1)]
}

/// Returns the size in pixels of an area on a screen with this scale factor.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "an area is small")]
pub fn pixels(area: [u16; 2], scale: f32) -> [u32; 2] {
    let count = |index: usize| (f64::from(area[index]) * CELL[index] * f64::from(scale)) as u32;
    [count(0).max(1), count(1).max(1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_into_its_area() {
        let most = [40, 12];
        for (size, wanted) in [
            // A small picture keeps its size.
            ([84, 40], [10, 2]),
            ([85, 41], [11, 3]),
            ([1, 1], [1, 1]),
            // The width and the height limit a large one.
            ([3360, 200], [40, 1]),
            ([336, 240], [40, 12]),
            ([1000, 2000], [15, 12]),
            ([2000, 1000], [40, 9]),
            ([0, 0], [1, 1]),
        ] {
            assert_eq!(area(size, most), wanted, "{size:?}");
        }
    }

    #[test]
    fn an_area_has_more_pixels_on_a_finer_screen() {
        assert_eq!(pixels([10, 4], 1.0), [84, 80]);
        assert_eq!(pixels([10, 4], 2.0), [168, 160]);
    }
}
