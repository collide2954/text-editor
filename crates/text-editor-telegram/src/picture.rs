use std::io::Cursor;
use std::ops::Range;

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// The maximum width and height of a decoded picture. Telegram stores smaller ones.
const LARGEST: usize = 10_000;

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

/// Returns the position of the smallest version that needs no enlargement in a space of at most
/// `most`, or else that of the largest one.
pub fn choose(sizes: &[[u32; 2]], most: [u32; 2]) -> Option<usize> {
    let pixels = |size: [u32; 2]| u64::from(size[0]) * u64::from(size[1]);
    let versions = || sizes.iter().copied().enumerate();
    let (largest, size) = versions().max_by_key(|(_, size)| pixels(*size))?;
    let [width, height] = fitted(size, most);
    let large = versions().filter(|(_, size)| size[0] >= width && size[1] >= height);
    Some(large.min_by_key(|(_, size)| pixels(*size)).map_or(largest, |(index, _)| index))
}

/// Decodes a JPEG picture and scales it down to a size. The result has four bytes for each pixel.
pub fn decode(bytes: &[u8], most: [u32; 2]) -> Result<([u32; 2], Vec<u8>), String> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(LARGEST)
        .set_max_height(LARGEST);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(bytes), options);
    let pixels = decoder.decode().map_err(|error| format!("The picture is damaged: {error}"))?;
    let size = decoder.dimensions().ok_or("The picture is damaged")?;
    let size = <[usize; 2]>::from(size).map(|pixels| u32::try_from(pixels).unwrap_or(u32::MAX));
    let new = fitted(size, most);
    Ok((new, scaled(&pixels, size, new)))
}

/// Scales a picture with three bytes for each pixel down. Each new pixel is the mean of the old
/// ones that it covers.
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
            let mut sums = [0_u32; 3];
            let mut count = 0;
            for row in rows.clone() {
                let start = row * width;
                let line = pixels.get((start + columns.start) * 3..(start + columns.end) * 3);
                for pixel in line.unwrap_or_default().as_chunks::<3>().0 {
                    for (sum, value) in sums.iter_mut().zip(pixel) {
                        *sum += u32::from(*value);
                    }
                    count += 1;
                }
            }
            let mean = |sum| u8::try_from((sum + count / 2) / count.max(1)).unwrap_or(u8::MAX);
            result.extend(sums.map(mean));
            result.push(u8::MAX);
        }
    }
    result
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
    fn the_smallest_version_without_an_enlargement_is_chosen() {
        let sizes = [[90, 67], [320, 240], [1280, 960], [800, 600]];
        for (most, wanted) in
            [([806, 640], 2), ([800, 640], 3), ([400, 100], 1), ([90, 90], 0), ([5000, 5000], 2)]
        {
            assert_eq!(choose(&sizes, most), Some(wanted), "{most:?}");
        }
        assert_eq!(choose(&[], [1, 1]), None);
    }

    #[test]
    fn a_new_pixel_is_the_mean_of_the_old_ones() {
        let gray = |values: &[u8]| values.iter().flat_map(|value| [*value; 3]).collect::<Vec<_>>();
        let old = gray(&[0, 10, 100, 120, 20, 30, 140, 160]);
        let new = scaled(&old, [4, 2], [2, 1]);
        assert_eq!(new, [15, 15, 15, 255, 130, 130, 130, 255]);
        assert_eq!(scaled(&old, [4, 2], [4, 2]).len(), 4 * 2 * 4);
    }

    #[test]
    fn a_damaged_picture_is_an_error() {
        assert!(decode(b"no picture", [10, 10]).unwrap_err().starts_with("The picture is damaged"));
    }
}
