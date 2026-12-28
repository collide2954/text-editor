// text-editor changed this file. See third-party/iced/README.md.
//! Compute the damage between frames.
use crate::core::{Point, Rectangle};

/// Diffs the damage regions given some previous and current primitives.
pub fn diff<T>(
    previous: &[T],
    current: &[T],
    bounds: impl Fn(&T) -> Vec<Rectangle>,
    diff: impl Fn(&T, &T) -> Vec<Rectangle>,
) -> Vec<Rectangle> {
    let damage = previous.iter().zip(current).flat_map(|(a, b)| diff(a, b));

    if previous.len() == current.len() {
        damage.collect()
    } else {
        let (smaller, bigger) = if previous.len() < current.len() {
            (previous, current)
        } else {
            (current, previous)
        };

        // Extend damage by the added/removed primitives
        damage
            .chain(bigger[smaller.len()..].iter().flat_map(bounds))
            .collect()
    }
}

/// Computes the damage regions given some previous and current primitives.
pub fn list<T>(
    previous: &[T],
    current: &[T],
    bounds: impl Fn(&T) -> Vec<Rectangle>,
    are_equal: impl Fn(&T, &T) -> bool,
) -> Vec<Rectangle> {
    diff(previous, current, &bounds, |a, b| {
        if are_equal(a, b) {
            vec![]
        } else {
            bounds(a).into_iter().chain(bounds(b)).collect()
        }
    })
}

/// Groups the given damage regions that overlap or are close together inside
/// the given bounds.
///
/// A renderer draws each of the returned regions separately. Two of them only
/// overlap if a single region around both would be much larger.
pub fn group(mut damage: Vec<Rectangle>, bounds: Rectangle) -> Vec<Rectangle> {
    const AREA_THRESHOLD: f32 = 20_000.0;

    damage.sort_by(|a, b| {
        a.center()
            .distance(Point::ORIGIN)
            .total_cmp(&b.center().distance(Point::ORIGIN))
    });

    let regions = damage
        .into_iter()
        .filter_map(|region| region.intersection(&bounds))
        .filter(|region| region.width >= 1.0 && region.height >= 1.0);

    let mut groups: Vec<Rectangle> = Vec::new();

    for mut region in regions {
        // A larger region can be close to a group that was too far away before,
        // so every join searches all of the groups again.
        while let Some(index) = groups.iter().position(|group| {
            let union = group.union(&region);

            union.area() - group.area() - region.area() <= AREA_THRESHOLD
        }) {
            region = groups.remove(index).union(&region);
        }

        groups.push(region);
    }

    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 1000.0,
        height: 800.0,
    };

    fn region(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn changes_in_two_columns_are_drawn_once() {
        // Sorted by their distance from the origin, the changes alternate
        // between the columns.
        let left = [0.0, 200.0, 400.0, 600.0]
            .map(|y| region(0.0, y, 490.0, 800.0 - y));
        let right = [0.0, 200.0, 320.0].map(|y| region(600.0, y, 4.0, 40.0));

        let groups = group([&left[..], &right].concat(), WINDOW);

        assert_eq!(
            groups,
            [
                region(600.0, 0.0, 4.0, 360.0),
                region(0.0, 0.0, 490.0, 800.0)
            ]
        );
    }

    #[test]
    fn a_region_can_join_two_groups() {
        let above = region(0.0, 0.0, 850.0, 100.0);
        let below = region(0.0, 300.0, 830.0, 100.0);
        let between = region(30.0, 100.0, 950.0, 200.0);

        assert_eq!(group(vec![above, below], WINDOW), [above, below]);
        assert_eq!(
            group(vec![above, below, between], WINDOW),
            [region(0.0, 0.0, 980.0, 400.0)]
        );
    }

    #[test]
    fn regions_far_from_each_other_stay_separate() {
        let corners = [
            region(0.0, 0.0, 10.0, 10.0),
            region(990.0, 790.0, 10.0, 10.0),
        ];

        assert_eq!(group(corners.to_vec(), WINDOW), corners);
    }

    #[test]
    fn regions_outside_of_the_bounds_are_left_out() {
        let groups = group(
            vec![
                region(1200.0, 0.0, 50.0, 50.0),
                region(900.0, 700.0, 300.0, 300.0),
            ],
            WINDOW,
        );

        assert_eq!(groups, [region(900.0, 700.0, 100.0, 100.0)]);
    }
}
