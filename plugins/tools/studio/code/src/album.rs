//! The pictures that the editor has.

use std::collections::{BTreeMap, BTreeSet};

use text_editor_interface::picture::{Decoded, SHARPNESS, area, jpeg, pixels, png};
use text_editor_interface::{FromPlugin, PictureId, cell};
use tokio::sync::mpsc::UnboundedSender;

use crate::kernel::Picture;

/// The number of pixels in one meter of a screen with a scale factor of 1, which has 96 pixels in one
/// inch.
const SCREEN: f64 = 96.0 / 0.0254;

/// Sends each picture once, in the size that the results need.
pub struct Album {
    /// The pictures that the editor has, or `None` for one that cannot be shown.
    known: BTreeMap<PictureId, Option<Known>>,
    editor: UnboundedSender<FromPlugin>,
}

struct Known {
    /// The size on a screen with a scale factor of 1.
    size: [u32; 2],
    /// The largest area for which the editor has enough pixels, in cells.
    area: [usize; 2],
}

impl Album {
    pub const fn new(editor: UnboundedSender<FromPlugin>) -> Self {
        Self { known: BTreeMap::new(), editor }
    }

    /// Returns the ID of a picture in the editor and its area in cells, or `None` if it cannot be
    /// shown. The editor has the picture then. The area is at most as large as `most`. A pale picture
    /// is another one for the editor.
    pub fn place(
        &mut self,
        Picture { id, bytes }: &Picture,
        most: [usize; 2],
        is_pale: bool,
    ) -> Option<(PictureId, [usize; 2])> {
        let id = if is_pale { pale(*id) } else { *id };
        if let Some(known) = self.known.get(&id) {
            let known = known.as_ref()?;
            let wanted = area(known.size, most);
            if known.area[0] >= wanted[0] && known.area[1] >= wanted[1] {
                return Some((id, wanted));
            }
        }
        let decoded = decode(bytes);
        let known =
            decoded.as_ref().map(|(_, size)| Known { size: *size, area: area(*size, most) });
        self.known.insert(id, known);
        let (picture, size) = decoded?;
        let wanted = area(size, most);
        let Decoded { size: [width, height], mut pixels } =
            picture.fitted(pixels(wanted.map(cell), SHARPNESS));
        if is_pale {
            // The editor draws an outdated block in the same way.
            pixels.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha /= 3);
        }
        let _ = self.editor.send(FromPlugin::Picture { picture: id, width, height, pixels });
        Some((id, wanted))
    }

    /// Removes all pictures except these from the editor.
    pub fn keep(&mut self, used: &BTreeSet<PictureId>) {
        for (picture, known) in
            self.known.extract_if(.., |id, _| !used.contains(id) && !used.contains(&pale(*id)))
        {
            if known.is_some() {
                let _ = self.editor.send(FromPlugin::Forget { picture });
            }
        }
    }
}

/// Returns the ID of the pale copy of a picture, or the one of the picture for its copy.
const fn pale(PictureId(id): PictureId) -> PictureId {
    PictureId(!id)
}

/// Decodes a picture in the format PNG or JPEG, and returns it with its size on the screen.
fn decode(bytes: &[u8]) -> Option<(Decoded, [u32; 2])> {
    let (picture, density) =
        if bytes.starts_with(b"\x89PNG") { png(bytes).ok()? } else { (jpeg(bytes).ok()?, None) };
    // Matplotlib stores the number of pixels in one meter, and uses more of them for a sharp plot.
    let scale = density.map_or(1.0, |density| SCREEN / f64::from(density.max(1))).min(1.0);
    let size = picture.size.map(|count| scaled(count, scale));
    Some((picture, size))
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "it is not enlarged")]
fn scaled(count: u32, scale: f64) -> u32 {
    (f64::from(count) * scale).round().max(1.0) as u32
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use png::{ColorType, Encoder, PixelDimensions, Unit};
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    const MOST: [usize; 2] = [40, 20];
    const ID: PictureId = PictureId(1);

    fn encoded(size: [u32; 2], density: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = Encoder::new(&mut bytes, size[0], size[1]);
        encoder.set_color(ColorType::Grayscale);
        let density = PixelDimensions { xppu: density, yppu: density, unit: Unit::Meter };
        encoder.set_pixel_dims(Some(density));
        let pixels = vec![7; (size[0] * size[1]) as usize];
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        bytes
    }

    #[test]
    fn a_picture_with_more_pixels_in_one_meter_is_smaller() {
        for (density, wanted) in [(7559, [10, 2]), (3780, [20, 4]), (100, [20, 4])] {
            let mut album = Album::new(unbounded_channel().0);
            let picture = Picture { id: ID, bytes: encoded([168, 80], density).into() };
            assert_eq!(album.place(&picture, MOST, false), Some((ID, wanted)), "{density}");
        }
    }

    #[test]
    fn a_picture_is_sent_again_only_for_a_larger_area() {
        let (editor, mut messages) = unbounded_channel();
        let mut album = Album::new(editor);
        let picture = Picture { id: ID, bytes: encoded([3360, 800], 3780).into() };
        let mut sent = |album: &mut Album, most: [usize; 2]| {
            let (_, area) = album.place(&picture, most, false).unwrap();
            let message = messages.try_recv().ok();
            (
                area,
                message.map(|message| match message {
                    FromPlugin::Picture { picture: ID, width, height, pixels } => {
                        assert_eq!(pixels.len(), (width * height * 4) as usize);
                        [width, height]
                    }
                    message => panic!("{message:?}"),
                }),
            )
        };
        // Each pixel of a screen without scaling gets two pixels.
        assert_eq!(sent(&mut album, MOST), ([40, 4], Some([672, 160])));
        assert_eq!(sent(&mut album, MOST), ([40, 4], None));
        assert_eq!(sent(&mut album, [20, 20]), ([20, 2], None));
        assert_eq!(sent(&mut album, [80, 20]), ([80, 8], Some([1344, 320])));
    }

    #[test]
    fn only_the_pictures_of_the_results_stay() {
        let (editor, mut messages) = unbounded_channel();
        let mut album = Album::new(editor);
        let bytes: Arc<[u8]> = encoded([1, 1], 3780).into();
        let [picture, other] =
            [1, 2].map(|id| Picture { id: PictureId(id), bytes: Arc::clone(&bytes) });
        for picture in [&picture, &other] {
            album.place(picture, MOST, false);
            messages.try_recv().unwrap();
        }
        assert_eq!(album.place(&Picture::new(b"damaged".into()), MOST, false), None);
        album.keep(&BTreeSet::from([PictureId(2)]));
        assert_eq!(messages.try_recv(), Ok(FromPlugin::Forget { picture: ID }));
        assert!(messages.try_recv().is_err());
        assert_eq!(album.place(&picture, MOST, false), Some((ID, [1, 1])));
        assert!(messages.try_recv().is_ok());
    }

    #[test]
    fn a_pale_picture_is_a_copy_with_less_color() {
        let (editor, mut messages) = unbounded_channel();
        let mut album = Album::new(editor);
        let picture = Picture { id: ID, bytes: encoded([1, 1], 3780).into() };
        let pixels = [255, 85].map(|alpha| vec![7, 7, 7, alpha]);
        for (is_pale, pixels) in [false, true].into_iter().zip(pixels) {
            let (picture, _) = album.place(&picture, MOST, is_pale).unwrap();
            let sent = FromPlugin::Picture { picture, width: 1, height: 1, pixels };
            assert_eq!(messages.try_recv(), Ok(sent));
        }
        album.keep(&BTreeSet::from([ID]));
        assert!(messages.try_recv().is_err());
        album.keep(&BTreeSet::new());
        let gone = [(); 2].map(|()| messages.try_recv().unwrap());
        assert_eq!(gone, [ID, pale(ID)].map(|picture| FromPlugin::Forget { picture }));
    }
}
