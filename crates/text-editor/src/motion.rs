use std::mem;
use std::time::{Duration, Instant};

use text_editor_window::{Screen, rest};

use crate::page::float;

pub const GLIDE: Duration = Duration::from_millis(120);
const FADE: Duration = Duration::from_millis(80);
/// The time between two frames while something moves. Most of it is free for the keys.
///
/// The first frame is already this far on the way, so that a scroll shows at once.
pub const FRAME: Duration = Duration::from_millis(8);

/// The part of the way after a part of the time. It slows down at the end.
fn ease(part: f32) -> f32 {
    1.0 - (1.0 - part).powi(3)
}

/// The way of a value from one place to another.
#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f32,
    to: f32,
    start: Instant,
    time: Duration,
}

impl Glide {
    /// The value at a time, or nothing when it has arrived.
    fn at(&self, now: Instant) -> Option<f32> {
        let passed = now.saturating_duration_since(self.start);
        let is_there = passed >= self.time || self.from.total_cmp(&self.to).is_eq();
        let part = ease(passed.div_duration_f32(self.time));
        let (low, high) = (self.from.min(self.to), self.from.max(self.to));
        (!is_there).then(|| (self.from + (self.to - self.from) * part).clamp(low, high))
    }
}

/// A value that glides when it gets a new number, and else is where it should be.
#[derive(Clone, Copy, Debug, Default)]
struct Moving {
    number: Option<u64>,
    glide: Option<Glide>,
    shown: f32,
}

impl Moving {
    /// Says whether the value still moves.
    fn follow(&mut self, number: Option<u64>, glide: Glide, now: Instant) -> bool {
        if number != self.number {
            self.number = number;
            self.glide = number.map(|_| glide);
        }
        let place = self.glide.and_then(|glide| glide.at(now));
        self.glide = self.glide.filter(|_| place.is_some());
        self.shown = place.unwrap_or(glide.to);
        place.is_some()
    }
}

/// How far the movements of the window are.
#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    top: usize,
    last: Option<Instant>,
    text: Moving,
    pane: Moving,
    list: Moving,
}

impl Motion {
    /// Goes on to the time of a frame in a window with some rows, and says whether another one has
    /// to follow.
    pub fn follow(&mut self, screen: &Screen, rows: usize, now: Instant) -> bool {
        let early = now.checked_sub(FRAME).unwrap_or(now);
        let start = self.last.replace(now).map_or(early, |last| last.max(early));
        let glide = |from, to, time| Glide { from, to, start, time };
        let moves = screen.moves;

        let has_pane = screen.terminal.is_some() || screen.documentation.is_some();
        let pane = glide(self.pane.shown, if has_pane { 1.0 } else { 0.0 }, GLIDE);
        let pane = self.pane.follow(moves.pane, pane, now);

        // A glide is never longer than the rows of the file, but a pane can push the text further.
        let longest = float(if has_pane && !pane { rest(rows) } else { rows });
        let top = screen.rows.first().map_or(0, |row| row.line);
        let old = mem::replace(&mut self.top, top);
        let distance = float(old.abs_diff(top).min(2 * rows));
        let from = self.text.shown + if old < top { -distance } else { distance };
        let text = glide(from.clamp(-longest, longest), 0.0, GLIDE);
        let text = self.text.follow(moves.text, text, now);

        let list = self.list.follow(moves.list, glide(0.0, 1.0, FADE), now);
        text || pane || list
    }

    /// The rows from the place of the text to where it is now, below zero on the way down.
    pub const fn text(&self) -> f32 {
        self.text.shown
    }

    /// The part of the pane that is open.
    pub const fn pane(&self) -> f32 {
        self.pane.shown
    }

    /// How much of the list is there, between nothing and one.
    pub const fn list(&self) -> f32 {
        self.list.shown
    }

    /// Whether the text or its lower end is on the way.
    pub const fn moves_text(&self) -> bool {
        self.text.glide.is_some() || self.pane.glide.is_some()
    }
}

#[cfg(test)]
pub mod tests {
    use proptest::prelude::*;
    use text_editor_window::{Grid, Moves, Row, TerminalPane};

    use super::*;

    const ROWS: usize = 40;

    const fn ms(time: u64) -> Duration {
        Duration::from_millis(time)
    }

    /// A screen that starts at a line, after a scroll with a number.
    fn at(line: usize, text: Option<u64>) -> Screen {
        let row = Row {
            line,
            parts: Vec::new(),
            cursors: Vec::new(),
            selected: Vec::new(),
            faults: Vec::new(),
            is_current: false,
        };
        let moves = Moves { text, ..Moves::default() };
        Screen { rows: vec![row], moves, ..Screen::default() }
    }

    fn pane() -> TerminalPane {
        TerminalPane { grid: Grid::default(), height: 3, is_active: true }
    }

    /// The motion between two screens after some milliseconds.
    pub fn between(old: &Screen, new: &Screen, time: u64) -> Motion {
        let start = Instant::now();
        let mut motion = Motion::default();
        motion.follow(old, ROWS, start);
        motion.follow(new, ROWS, start);
        motion.follow(new, ROWS, start + ms(time));
        motion
    }

    fn assert_near(value: f32, wanted: f32) {
        assert!((value - wanted).abs() < 0.001, "{value} is not {wanted}");
    }

    #[test]
    fn a_scroll_glides_and_slows_down() {
        let (old, new) = (at(1, None), at(21, Some(1)));
        assert_near(between(&old, &new, 0).text(), -20.0);
        assert_near(between(&old, &new, 60).text(), -2.5);
        let end = between(&old, &new, 120);
        assert_near(end.text(), 0.0);
        assert!(!end.moves_text());
    }

    #[test]
    fn a_scroll_after_a_rest_shows_in_its_first_frame() {
        let start = Instant::now() + ms(1000);
        let mut motion = Motion::default();
        assert!(!motion.follow(&at(1, None), ROWS, start));
        assert!(motion.follow(&at(21, Some(1)), ROWS, start + ms(500)));
        assert!(motion.text() > -17.0 && motion.text() < -15.0);
    }

    #[test]
    fn a_long_jump_glides_over_one_screen() {
        assert_near(between(&at(1, None), &at(90_000, Some(1)), 0).text(), -40.0);
        assert_near(between(&at(90_000, None), &at(70_000, Some(1)), 0).text(), 40.0);
    }

    #[test]
    fn a_long_jump_above_a_pane_glides_over_the_rows_of_the_file() {
        let with_pane = |screen| Screen { terminal: Some(pane()), ..screen };
        let (old, new) = (with_pane(at(1, None)), with_pane(at(90_000, Some(1))));
        assert_near(between(&old, &new, 0).text(), -float(rest(ROWS)));
        assert_near(between(&new, &with_pane(at(1, Some(2))), 0).text(), float(rest(ROWS)));
    }

    #[test]
    fn a_pane_that_opens_pushes_the_text_from_its_place() {
        let mut open = Screen { terminal: Some(pane()), ..at(31, Some(1)) };
        open.moves.pane = Some(1);
        assert!(rest(ROWS) < 30);
        assert_near(between(&at(1, None), &open, 0).text(), -30.0);
    }

    #[test]
    fn a_key_ends_a_glide_at_once() {
        let start = Instant::now();
        let mut motion = between(&at(1, None), &at(21, Some(1)), 0);
        assert!(!motion.follow(&at(21, None), ROWS, start + ms(9)));
        assert_near(motion.text(), 0.0);
        assert!(!motion.moves_text());
    }

    #[test]
    fn lines_from_the_host_do_not_disturb_a_glide() {
        let (old, new) = (at(1, None), at(21, Some(1)));
        let mut motion = between(&old, &new, 0);
        let there = motion.text();
        motion.follow(&at(26, Some(1)), ROWS, motion.last.unwrap());
        assert_near(motion.text(), there);
    }

    #[test]
    fn a_pane_slides_open_and_back_from_where_it_is() {
        let with = |terminal: Option<TerminalPane>, pane| {
            let moves = Moves { pane, ..Moves::default() };
            Screen { terminal, moves, ..at(1, None) }
        };
        let open = with(Some(pane()), Some(1));
        let mut motion = between(&at(1, None), &open, 60);
        assert_near(motion.pane(), 0.875);
        let now = motion.last.unwrap();
        motion.follow(&with(None, Some(2)), ROWS, now);
        assert_near(motion.pane(), 0.875);
        assert!(!motion.follow(&with(None, Some(2)), ROWS, now + ms(120)));
        assert_near(motion.pane(), 0.0);
        assert_near(between(&at(1, None), &with(Some(pane()), None), 0).pane(), 1.0);
    }

    #[test]
    fn a_list_fades_in_faster() {
        let mut new = at(1, None);
        new.moves.list = Some(1);
        assert_near(between(&at(1, None), &new, 0).list(), 0.0);
        assert_near(between(&at(1, None), &new, 40).list(), 0.875);
        assert_near(between(&at(1, None), &new, 80).list(), 1.0);
        assert_near(between(&at(1, None), &at(1, None), 0).list(), 1.0);
    }

    proptest! {
        #[test]
        fn a_glide_stays_on_its_way_and_ends_at_the_goal(
            steps in prop::collection::vec((0..200_usize, 0..200_u64), 1..20),
        ) {
            let mut now = Instant::now();
            let mut motion = Motion::default();
            motion.follow(&at(100, None), ROWS, now);
            let mut top = 100;
            for (number, (line, wait)) in (1..).zip(steps) {
                let screen = at(line + 1, Some(number));
                // The first frame at the time of the last one shows the same place.
                let old = float(top) + motion.text();
                motion.follow(&screen, ROWS, now);
                top = line + 1;
                let goal = float(top);
                let near = old.clamp(goal - float(ROWS), goal + float(ROWS));
                prop_assert!((goal + motion.text() - near).abs() < 0.001);

                let mut left = motion.text();
                for time in 1..=wait {
                    let moves = motion.follow(&screen, ROWS, now + ms(time));
                    let new = motion.text();
                    prop_assert!(new.abs() <= left.abs() && new * left >= 0.0);
                    prop_assert!(time < 120 || (!moves && new.total_cmp(&0.0).is_eq()));
                    left = new;
                }
                now += ms(wait);
            }
        }
    }
}
