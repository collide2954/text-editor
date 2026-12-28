//! The pictures between the lines of a buffer.

use std::cell::OnceCell;
use std::fmt;

pub use bytes::Bytes;

/// A decoded picture. Each pixel has four bytes, which are red, green, blue and alpha. A clone
/// shares the pixels.
#[derive(Clone)]
pub struct Picture {
    size: [u32; 2],
    pixels: Bytes,
}

impl Picture {
    /// Returns `None` if the picture is empty, or if the number of bytes does not match its size.
    pub fn new(width: u32, height: u32, pixels: impl Into<Bytes>) -> Option<Self> {
        let pixels = pixels.into();
        let bytes = u128::from(width) * u128::from(height) * 4;
        let is_whole = bytes > 0 && pixels.len() as u128 == bytes;
        is_whole.then_some(Self { size: [width, height], pixels })
    }

    /// Returns the width and the height in pixels.
    pub const fn size(&self) -> [u32; 2] {
        self.size
    }

    pub const fn pixels(&self) -> &Bytes {
        &self.pixels
    }
}

/// Two pictures are equal if they share their pixels. A comparison of all pixels would take too
/// long for each frame.
impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size && self.pixels.as_ptr() == other.pixels.as_ptr()
    }
}

impl Eq for Picture {}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [width, height] = self.size;
        write!(f, "Picture({width}x{height})")
    }
}

/// A picture, and the same one in pale colors for a block that is out of date.
#[derive(Clone, Debug)]
pub struct Shades {
    own: Picture,
    pale: OnceCell<Picture>,
}

impl Shades {
    pub const fn new(own: Picture) -> Self {
        Self { own, pale: OnceCell::new() }
    }

    pub fn get(&self, is_pale: bool) -> &Picture {
        if is_pale { self.pale.get_or_init(|| pale(&self.own)) } else { &self.own }
    }
}

/// Returns a picture that is mostly transparent.
fn pale(picture: &Picture) -> Picture {
    let [width, height] = picture.size;
    let (pixels, _) = picture.pixels.as_chunks::<4>();
    let pale = pixels.iter().flat_map(|&[red, green, blue, alpha]| [red, green, blue, alpha / 3]);
    let pale: Vec<_> = pale.collect();
    Picture::new(width, height, pale).unwrap_or_else(|| picture.clone())
}

/// The part of a picture in one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureRow {
    pub picture: Picture,
    /// The first cell of the area.
    pub cell: usize,
    /// The width of the area in cells, and its height in rows. The picture is drawn as large as
    /// possible in the area, from its upper left corner.
    pub area: [usize; 2],
    /// The number of this row in the area, counted from 0.
    pub row: usize,
}

/// The part in one row of the area for a picture that is still loading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    /// The first cell of the area.
    pub cell: usize,
    /// The width of the area in cells.
    pub width: usize,
    /// Whether this is the first row of the area, and whether it is the last one.
    pub ends: [bool; 2],
}

impl PictureRow {
    /// Returns all rows of a picture.
    pub fn all(picture: &Picture, cell: usize, area: [usize; 2]) -> impl Iterator<Item = Self> {
        (0..area[1]).map(move |row| Self { picture: picture.clone(), cell, area, row })
    }

    /// Whether the other row is the next one of the same picture.
    pub fn is_before(&self, other: &Self) -> bool {
        let next = Self { row: self.row + 1, ..self.clone() };
        next == *other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_has_four_bytes_for_each_pixel() {
        let picture = Picture::new(3, 2, vec![0; 24]).unwrap();
        assert_eq!(picture, picture.clone());
        assert_ne!(picture, Picture::new(3, 2, vec![0; 24]).unwrap(), "it has other pixels");
        for (width, height, bytes) in [(3, 2, 23), (3, 2, 25), (0, 2, 0), (u32::MAX, u32::MAX, 4)] {
            assert_eq!(Picture::new(width, height, vec![0; bytes]), None, "{width}x{height}");
        }
    }

    #[test]
    fn a_pale_picture_is_mostly_transparent() {
        let shades = Shades::new(Picture::new(2, 1, vec![9, 8, 7, 255, 6, 5, 4, 30]).unwrap());
        assert_eq!(shades.get(true).pixels()[..], [9, 8, 7, 85, 6, 5, 4, 10]);
        assert_eq!(shades.get(true), shades.get(true), "it is made once");
        assert_eq!(shades.get(false).pixels()[..4], [9, 8, 7, 255]);
    }

    #[test]
    fn the_rows_of_a_picture_follow_each_other() {
        let picture = Picture::new(1, 1, vec![0; 4]).unwrap();
        let rows: Vec<_> = PictureRow::all(&picture, 3, [2, 3]).collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_before(&rows[1]) && !rows[0].is_before(&rows[2]));
        let other = Picture::new(1, 1, vec![0; 4]).unwrap();
        assert!(!rows[0].is_before(&PictureRow { picture: other, ..rows[1].clone() }));
    }
}
