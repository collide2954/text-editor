use text_editor_interface::picture::fitted;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
