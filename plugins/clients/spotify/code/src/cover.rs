//! The picture of the album beside the track.

use text_editor_interface::picture::{Decoded, SHARPNESS, area, jpeg, pixels};
use text_editor_interface::{FromPlugin, PictureId, cell};

use crate::corners::rounded;
use crate::model::{Cover, Track};

/// The maximum area in cells.
pub const MOST: [usize; 2] = [15, 6];
/// The number of a picture that never arrives. Its area is gray, as for each one that is loading.
pub const UNKNOWN: PictureId = PictureId(u64::MAX);
/// The size that Spotify has for almost every picture, for one without a size in the answer.
const USUAL: [u32; 2] = [300, 300];

/// The picture of the present album. It is scaled as a whole with round corners, and nothing covers it.
#[derive(Debug, Default)]
pub struct Shown {
    /// The address of the picture that is shown or that loads.
    address: Option<String>,
    area: [usize; 2],
    /// The picture in the editor.
    picture: Option<PictureId>,
    /// The address of a picture that cannot be shown.
    wrong: Option<String>,
    last: u64,
}

impl Shown {
    /// Returns the area for the picture, and the picture as soon as the editor has it.
    pub fn place(&self) -> Option<([usize; 2], Option<PictureId>)> {
        self.address.as_ref().map(|_| (self.area, self.picture))
    }

    /// Changes to the picture of a track. Returns the message that removes the old one.
    pub fn select(&mut self, track: Option<&Track>) -> Option<FromPlugin> {
        let cover = track.and_then(|track| choose(&track.covers));
        let cover = cover.filter(|cover| self.wrong.as_ref() != Some(&cover.address));
        let address = cover.map(|cover| cover.address.clone());
        if address == self.address {
            return None;
        }
        self.address = address;
        self.area = cover.map_or([0, 0], |cover| area(known(cover.size), MOST));
        self.forget()
    }

    /// Removes the picture, so that it loads again.
    pub fn forget(&mut self) -> Option<FromPlugin> {
        self.picture.take().map(|picture| FromPlugin::Forget { picture })
    }

    /// Returns the address of a picture that has to load.
    pub fn missing(&self) -> Option<String> {
        self.address.clone().filter(|_| self.picture.is_none())
    }

    /// Adds the bytes from an address. Returns the message with the picture, or `None` if they cannot be
    /// shown or if the track has changed.
    pub fn receive(&mut self, address: &str, bytes: Option<&[u8]>) -> Option<FromPlugin> {
        if self.address.as_deref() != Some(address) {
            return None;
        }
        let Some(decoded) = bytes.and_then(|bytes| jpeg(bytes).ok()) else {
            self.wrong = self.address.take();
            return None;
        };
        self.area = area(decoded.size, MOST);
        let fitted = decoded.fitted(pixels(self.area.map(cell), SHARPNESS));
        let Decoded { size: [width, height], pixels } = rounded(fitted, self.area);
        self.last += 1;
        let picture = PictureId(self.last);
        self.picture = Some(picture);
        Some(FromPlugin::Picture { picture, width, height, pixels })
    }
}

const fn known(size: [u32; 2]) -> [u32; 2] {
    if size[0] == 0 || size[1] == 0 { USUAL } else { size }
}

/// Returns the smallest picture with enough pixels for the area, or else the largest one.
fn choose(covers: &[Cover]) -> Option<&Cover> {
    let is_enough = |cover: &&Cover| {
        let size = known(cover.size);
        let wanted = pixels(area(size, MOST).map(cell), SHARPNESS);
        // The proportions decide which side is shorter than the area.
        size[0] >= wanted[0] || size[1] >= wanted[1]
    };
    let width = |cover: &&Cover| known(cover.size)[0];
    covers.iter().filter(is_enough).min_by_key(width).or_else(|| covers.iter().max_by_key(width))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(sizes: &[[u32; 2]]) -> Track {
        let cover =
            |size: &[u32; 2]| Cover { address: format!("https://a/{}", size[0]), size: *size };
        Track { covers: sizes.iter().map(cover).collect(), ..Track::default() }
    }

    #[test]
    fn the_smallest_picture_with_enough_pixels_loads() {
        for (sizes, wanted) in [
            (&[[640, 640], [300, 300], [64, 64]][..], "https://a/300"),
            (&[[640, 640], [64, 64]], "https://a/640"),
            (&[[64, 64], [32, 32]], "https://a/64"),
            (&[[0, 0]], "https://a/0"),
        ] {
            let mut shown = Shown::default();
            shown.select(Some(&track(sizes)));
            assert_eq!(shown.missing().as_deref(), Some(wanted), "{sizes:?}");
        }
    }

    #[test]
    fn a_damaged_picture_leaves_no_space() {
        let mut shown = Shown::default();
        assert_eq!(shown.place(), None);
        shown.select(Some(&track(&[[300, 300]])));
        assert_eq!(shown.place(), Some(([15, 6], None)));
        assert_eq!(shown.receive("https://a/other", None), None);
        assert!(shown.place().is_some());
        assert_eq!(shown.receive("https://a/300", Some(b"damaged")), None);
        assert_eq!(shown.place(), None);
        // It does not load again with each answer.
        shown.select(Some(&track(&[[300, 300]])));
        assert_eq!(shown.missing(), None);
    }
}
