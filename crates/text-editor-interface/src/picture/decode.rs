use std::io::Cursor;
use std::ops::Range;

/// The maximum width and height of a picture in pixels.
const LARGEST: usize = 10_000;
/// The maximum number of bytes that the pixels can use.
const MOST_BYTES: usize = 256 * 1024 * 1024;

/// A picture for [`FromPlugin::Picture`](crate::FromPlugin::Picture).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub size: [u32; 2],
    /// Four bytes for each pixel, in the order red, green, blue, alpha.
    pub pixels: Vec<u8>,
}

impl Decoded {
    /// Returns the picture in a size that fits into `most`.
    #[must_use]
    pub fn fitted(self, most: [u32; 2]) -> Self {
        let size = fitted(self.size, most);
        if size == self.size {
            return self;
        }
        Self { size, pixels: scaled(&self.pixels, self.size, size) }
    }
}

/// Returns the largest size with the proportions of `size` that fits into `most`. A picture is not
/// enlarged.
pub fn fitted(size: [u32; 2], most: [u32; 2]) -> [u32; 2] {
    let [width, height] = size.map(|pixels| u64::from(pixels.max(1)));
    let [most_width, most_height] = most.map(|pixels| u64::from(pixels.max(1)));
    // The numerator and the denominator of the smaller scale.
    let (part, all) = if most_width * height <= most_height * width {
        (most_width, width)
    } else {
        (most_height, height)
    };
    if part >= all {
        return size;
    }
    [width, height].map(|pixels| u32::try_from(pixels * part / all).unwrap_or(u32::MAX).max(1))
}

/// Scales a picture down. Each new pixel is the mean of the old ones that it covers. The color of a
/// pixel counts as much as the pixel is visible.
fn scaled(pixels: &[u8], old: [u32; 2], new: [u32; 2]) -> Vec<u8> {
    let [width, height] = old.map(|count| count as usize);
    let [new_width, new_height] = new.map(|count| count as usize);
    let covered = |index: usize, new: usize, old: usize| -> Range<usize> {
        let start = index * old / new;
        start..((index + 1) * old / new).max(start + 1)
    };
    let columns: Vec<_> = (0..new_width).map(|x| covered(x, new_width, width)).collect();
    let mut result = Vec::with_capacity(new_width * new_height * 4);
    for y in 0..new_height {
        let rows = covered(y, new_height, height);
        for columns in &columns {
            let mut colors = [0_u64; 3];
            let (mut visible, mut count) = (0, 0);
            for row in rows.clone() {
                let start = row * width;
                let line = pixels.get((start + columns.start) * 4..(start + columns.end) * 4);
                for &[red, green, blue, alpha] in line.unwrap_or_default().as_chunks::<4>().0 {
                    let alpha = u64::from(alpha);
                    for (sum, value) in colors.iter_mut().zip([red, green, blue]) {
                        *sum += u64::from(value) * alpha;
                    }
                    visible += alpha;
                    count += 1;
                }
            }
            let mean = |sum: u64, count: u64| {
                u8::try_from((sum + count / 2) / count.max(1)).unwrap_or(u8::MAX)
            };
            result.extend(colors.map(|sum| mean(sum, visible)));
            result.push(mean(visible, count));
        }
    }
    result
}

fn damaged(error: impl std::fmt::Display) -> String {
    format!("The picture is damaged: {error}")
}

/// Returns the size of a picture that is small enough.
fn checked([width, height]: [usize; 2]) -> Result<[u32; 2], String> {
    let is_large = width > LARGEST || height > LARGEST || width * height * 4 > MOST_BYTES;
    let size = [width, height].map(|count| u32::try_from(count).ok());
    match size {
        [Some(width), Some(height)] if !is_large => Ok([width, height]),
        _ => Err("The picture is too large".into()),
    }
}

/// Decodes a picture in the format JPEG.
#[cfg(feature = "jpeg")]
pub fn jpeg(bytes: &[u8]) -> Result<Decoded, String> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;

    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(LARGEST)
        .set_max_height(LARGEST);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes), options);
    decoder.decode_headers().map_err(damaged)?;
    let size = checked(decoder.dimensions().ok_or("The picture is damaged")?.into())?;
    Ok(Decoded { size, pixels: decoder.decode().map_err(damaged)? })
}

/// Decodes a picture in the format PNG. The second value is the number of pixels in one meter, if the
/// picture contains it.
#[cfg(feature = "png")]
pub fn png(bytes: &[u8]) -> Result<(Decoded, Option<u32>), String> {
    use png::{ColorType, Decoder, Limits, Transformations, Unit};

    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), Limits { bytes: MOST_BYTES });
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(damaged)?;
    let (width, height) = reader.info().size();
    let size = checked([width as usize, height as usize])?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("The picture is too large")?];
    let info = reader.next_frame(&mut pixels).map_err(damaged)?;
    pixels.truncate(info.buffer_size());
    if info.color_type == ColorType::GrayscaleAlpha {
        let (all, _) = pixels.as_chunks::<2>();
        pixels = all.iter().flat_map(|&[gray, alpha]| [gray, gray, gray, alpha]).collect();
    }
    let density = reader.info().pixel_dims.filter(|density| density.unit == Unit::Meter);
    Ok((Decoded { size, pixels }, density.map(|density| density.xppu)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_into_the_largest_size() {
        for (size, most, wanted) in [
            ([800, 600], [400, 400], [400, 300]),
            ([600, 800], [400, 400], [300, 400]),
            ([300, 200], [400, 400], [300, 200]),
            ([400, 400], [400, 400], [400, 400]),
            ([10_000, 1], [100, 100], [100, 1]),
            ([5, 5], [0, 0], [1, 1]),
        ] {
            assert_eq!(fitted(size, most), wanted, "{size:?} in {most:?}");
        }
    }

    #[test]
    fn a_new_pixel_is_the_mean_of_the_old_ones() {
        let gray = |values: &[u8]| {
            let pixels = values.iter().flat_map(|value| [*value, *value, *value, u8::MAX]);
            pixels.collect::<Vec<_>>()
        };
        let old = Decoded { size: [4, 2], pixels: gray(&[0, 10, 100, 120, 20, 30, 140, 160]) };
        let new = old.clone().fitted([2, 2]);
        assert_eq!(new, Decoded { size: [2, 1], pixels: gray(&[15, 130]) });
        assert_eq!(old.clone().fitted([9, 9]), old);
    }

    #[test]
    fn an_invisible_pixel_does_not_color_the_others() {
        let half = |pixels: [u8; 8]| {
            Decoded { size: [2, 1], pixels: pixels.to_vec() }.fitted([1, 1]).pixels
        };
        assert_eq!(half([200, 100, 50, 255, 0, 0, 0, 0]), [200, 100, 50, 128]);
        assert_eq!(half([200, 0, 0, 100, 0, 200, 0, 50]), [133, 67, 0, 75]);
        assert_eq!(half([9, 9, 9, 0, 9, 9, 9, 0]), [0, 0, 0, 0]);
    }

    #[cfg(feature = "jpeg")]
    #[test]
    fn a_damaged_photo_is_an_error() {
        for bytes in [&b"no picture"[..], b"\xff\xd8\xff", b""] {
            assert!(jpeg(bytes).unwrap_err().starts_with("The picture is damaged"));
        }
    }

    #[cfg(feature = "png")]
    mod png {
        use png::{ColorType, Encoder, PixelDimensions, Unit};

        use super::super::png;

        fn encoded(
            color: ColorType,
            size: [u32; 2],
            density: Option<u32>,
            pixels: &[u8],
        ) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut encoder = Encoder::new(&mut bytes, size[0], size[1]);
            encoder.set_color(color);
            let density = density.map(|count| (count, Unit::Meter));
            encoder.set_pixel_dims(density.map(|(count, unit)| PixelDimensions {
                xppu: count,
                yppu: count,
                unit,
            }));
            encoder.write_header().unwrap().write_image_data(pixels).unwrap();
            bytes
        }

        #[test]
        fn every_color_type_becomes_four_bytes() {
            for (color, pixels, wanted) in [
                (ColorType::Rgb, &[1, 2, 3][..], [1, 2, 3, 255]),
                (ColorType::Rgba, &[1, 2, 3, 4], [1, 2, 3, 4]),
                (ColorType::Grayscale, &[7], [7, 7, 7, 255]),
                (ColorType::GrayscaleAlpha, &[7, 8], [7, 7, 7, 8]),
            ] {
                let (picture, density) = png(&encoded(color, [1, 1], None, pixels)).unwrap();
                assert_eq!((picture.size, &picture.pixels[..]), ([1, 1], &wanted[..]), "{color:?}");
                assert_eq!(density, None);
            }
            let dense = encoded(ColorType::Grayscale, [1, 1], Some(7559), &[7]);
            assert_eq!(png(&dense).unwrap().1, Some(7559));
        }

        #[test]
        fn a_damaged_or_large_drawing_is_an_error() {
            let good = encoded(ColorType::Rgb, [20, 20], None, &[9; 1200]);
            assert!(png(&good).is_ok());
            for bytes in [&good[..good.len() / 2], b"\x89PNG", b""] {
                assert!(png(bytes).unwrap_err().starts_with("The picture is damaged"));
            }
            let large = encoded(ColorType::Grayscale, [10_001, 1], None, &[0; 10_001]);
            assert_eq!(png(&large).unwrap_err(), "The picture is too large");
            // The size in the header needs more memory than the limit.
            let mut huge = good;
            huge[16..24].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0, 0xff, 0xff, 0xff]);
            assert!(png(&huge).is_err());
        }
    }
}
