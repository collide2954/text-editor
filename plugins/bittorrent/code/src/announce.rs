//! When each tracker of a torrent gets an announcement.

use std::time::Duration;

use url::Url;

use crate::tracker::{Answer, Moment};

/// The time until the next announcement if the tracker does not say it.
const INTERVAL: Duration = Duration::from_mins(30);
const SHORTEST: Duration = Duration::from_mins(1);
const LONGEST: Duration = Duration::from_hours(24);
/// The pause after the first failure of a group. Each further failure doubles it.
const PAUSE: Duration = Duration::from_secs(30);
const LONGEST_PAUSE: Duration = Duration::from_hours(1);

#[derive(Clone, Debug)]
pub struct Tracker {
    pub url: Url,
    group: usize,
    /// Whether the tracker knows about this client.
    is_told: bool,
    is_busy: bool,
    /// Whether the tracker still has to learn that the download is complete.
    completes: bool,
    failures: u32,
    next: Duration,
    /// The earliest time for an announcement by a command of the user.
    earliest: Duration,
    id: Option<Vec<u8>>,
    /// The last error or warning.
    pub message: Option<String>,
    pub seeds: Option<u32>,
    pub leechers: Option<u32>,
}

impl Tracker {
    pub fn id(&self) -> Option<&[u8]> {
        self.id.as_deref()
    }

    pub const fn is_busy(&self) -> bool {
        self.is_busy
    }

    /// Returns the time of the next announcement, if there was one already.
    pub fn next(&self) -> Option<Duration> {
        (!self.is_busy && (self.is_told || self.failures > 0)).then_some(self.next)
    }
}

/// The trackers of a torrent. The client uses one tracker of each group, and another one of the
/// group after a failure.
#[derive(Clone, Debug, Default)]
pub struct Trackers {
    all: Vec<Tracker>,
    /// The number of the used tracker of each group.
    used: Vec<usize>,
    /// The addresses that are not for this client, such as the ones for browsers.
    unknown: Vec<String>,
}

impl Trackers {
    pub fn new(groups: &[Vec<String>], random: &mut fastrand::Rng) -> Self {
        let mut trackers = Self::default();
        for group in groups {
            let mut urls = Vec::new();
            for text in group {
                let url = Url::parse(text).ok().filter(|url| {
                    let is_known = matches!(url.scheme(), "http" | "https" | "udp");
                    is_known && url.has_host() && (url.scheme() != "udp" || url.port().is_some())
                });
                match url {
                    Some(url) => urls.push(url),
                    None => trackers.unknown.push(text.clone()),
                }
            }
            random.shuffle(&mut urls);
            if !urls.is_empty() {
                let group = trackers.used.len();
                trackers.used.push(trackers.all.len());
                trackers.all.extend(urls.into_iter().map(|url| Tracker {
                    url,
                    group,
                    is_told: false,
                    is_busy: false,
                    completes: false,
                    failures: 0,
                    next: Duration::ZERO,
                    earliest: Duration::ZERO,
                    id: None,
                    message: None,
                    seeds: None,
                    leechers: None,
                }));
            }
        }
        trackers
    }

    pub fn all(&self) -> &[Tracker] {
        &self.all
    }

    pub fn unknown(&self) -> &[String] {
        &self.unknown
    }

    pub fn get(&self, tracker: usize) -> Option<&Tracker> {
        self.all.get(tracker)
    }

    /// Returns the next tracker that gets an announcement now.
    pub fn due(&mut self, now: Duration) -> Option<(usize, Moment)> {
        let mut used = self.used.iter().copied();
        let number = used.find(|number| {
            let tracker = &self.all[*number];
            !tracker.is_busy && tracker.next <= now
        })?;
        let tracker = &mut self.all[number];
        tracker.is_busy = true;
        let moment = match (tracker.is_told, tracker.completes) {
            (false, _) => Moment::Started,
            (true, true) => Moment::Completed,
            (true, false) => Moment::Regular,
        };
        Some((number, moment))
    }

    /// Returns the time of the next announcement.
    pub fn next(&self) -> Option<Duration> {
        let used = self.used.iter().map(|number| &self.all[*number]);
        used.filter(|tracker| !tracker.is_busy).map(|tracker| tracker.next).min()
    }

    /// Notes an answer, and returns whether the tracker was still asked.
    pub fn answer(
        &mut self,
        number: usize,
        answer: Result<&Answer, String>,
        now: Duration,
    ) -> bool {
        let Some(tracker) = self.all.get_mut(number).filter(|tracker| tracker.is_busy) else {
            return false;
        };
        tracker.is_busy = false;
        match answer {
            Ok(answer) => {
                (tracker.is_told, tracker.completes, tracker.failures) = (true, false, 0);
                let interval = answer.interval.unwrap_or(INTERVAL);
                let shortest = answer.shortest.unwrap_or(SHORTEST).clamp(SHORTEST, LONGEST);
                tracker.next = now + interval.clamp(shortest, LONGEST);
                tracker.earliest = now + shortest;
                tracker.message.clone_from(&answer.warning);
                tracker.id = answer.id.clone().or_else(|| tracker.id.take());
                tracker.seeds = answer.seeds;
                tracker.leechers = answer.leechers;
            }
            Err(error) => {
                tracker.failures += 1;
                tracker.message = Some(error);
                let pause = PAUSE * 2_u32.pow(tracker.failures.min(10) - 1);
                tracker.next = now + pause.min(LONGEST_PAUSE);
                tracker.earliest = now + PAUSE;
                let group = tracker.group;
                self.use_next(number, group);
            }
        }
        true
    }

    /// Takes the next tracker of a group. Its own pause holds, so that a group in which all fail is
    /// not asked all the time.
    fn use_next(&mut self, number: usize, group: usize) {
        let is_in_group = |number: &usize| self.all[*number].group == group;
        let start = self.all.iter().position(|tracker| tracker.group == group).unwrap_or(number);
        self.used[group] = Some(number + 1)
            .filter(|next| *next < self.all.len() && is_in_group(next))
            .unwrap_or(start);
    }

    /// Asks each tracker again as soon as it allows that.
    pub fn hurry(&mut self, now: Duration) {
        for tracker in &mut self.all {
            tracker.next = tracker.next.min(tracker.earliest.max(now));
        }
    }

    /// Notes that the download is complete.
    pub fn complete(&mut self, now: Duration) {
        for tracker in self.all.iter_mut().filter(|tracker| tracker.is_told) {
            tracker.completes = true;
            tracker.next = now;
        }
    }

    /// Returns the trackers that have to learn that this client stops, and forgets what they know.
    pub fn stop(&mut self) -> Vec<usize> {
        let mut told = Vec::new();
        for (number, tracker) in self.all.iter_mut().enumerate() {
            if std::mem::take(&mut tracker.is_told) {
                told.push(number);
            }
            tracker.is_busy = false;
            tracker.completes = false;
            tracker.failures = 0;
            tracker.next = Duration::ZERO;
        }
        told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trackers(groups: &[&[&str]]) -> Trackers {
        let groups: Vec<Vec<String>> = groups
            .iter()
            .map(|group| group.iter().map(|url| (*url).to_owned()).collect())
            .collect();
        Trackers::new(&groups, &mut fastrand::Rng::with_seed(3))
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn each_group_uses_the_tracker_that_answers() {
        let groups: [&[&str]; 3] = [
            &["http://a.example/a", "http://b.example/b"],
            &["wss://c.example", "udp://d.example", "file:///etc/passwd"],
            &["udp://e.example:1"],
        ];
        let mut all = trackers(&groups);
        assert_eq!((all.all().len(), all.unknown().len()), (3, 3));
        assert_eq!(all.due(at(0)), Some((0, Moment::Started)));
        assert_eq!(all.due(at(0)), Some((2, Moment::Started)));
        assert_eq!(all.due(at(0)), None);
        assert!(all.answer(0, Err("No".into()), at(1)));
        assert_eq!(all.due(at(1)), Some((1, Moment::Started)));
        let answer = Answer { interval: Some(at(900)), ..Answer::default() };
        assert!(all.answer(1, Ok(&answer), at(2)) && !all.answer(1, Ok(&answer), at(2)));
        assert!(all.answer(2, Ok(&Answer::default()), at(2)));
        assert_eq!((all.next(), all.due(at(901))), (Some(at(902)), None));
        assert_eq!(all.due(at(902)), Some((1, Moment::Regular)));
    }

    #[test]
    fn a_group_without_an_answer_waits_longer_each_time() {
        let mut all = trackers(&[&["http://a.example", "http://b.example"]]);
        let (mut now, mut times) = (at(0), Vec::new());
        for _ in 0..8 {
            let (number, _) = all.due(now).unwrap();
            times.push(now.as_secs());
            all.answer(number, Err("No".into()), now);
            now = all.next().unwrap().max(now);
        }
        assert_eq!(times, [0, 0, 30, 30, 90, 90, 210, 210]);
    }

    #[test]
    fn a_tracker_learns_about_the_end_only_if_it_knows_the_start() {
        let mut all = trackers(&[&["http://a.example"], &["http://b.example"]]);
        let (first, _) = all.due(at(0)).unwrap();
        all.answer(first, Ok(&Answer::default()), at(0));
        all.complete(at(5));
        assert_eq!(all.due(at(5)), Some((first, Moment::Completed)));
        all.answer(first, Ok(&Answer::default()), at(6));
        assert_eq!(all.stop(), [first]);
        assert_eq!(all.stop(), []);
        assert_eq!(all.due(at(7)), Some((first, Moment::Started)));
    }

    #[test]
    fn an_interval_has_limits() {
        let mut all = trackers(&[&["http://a.example"]]);
        for (interval, expected) in [(1, 60), (600, 600), (u64::MAX, 86_400)] {
            let (number, _) = all.due(at(100_000)).unwrap();
            let answer = Answer { interval: Some(at(interval)), ..Answer::default() };
            all.answer(number, Ok(&answer), at(0));
            assert_eq!(all.next(), Some(at(expected)));
        }
        all.hurry(at(5));
        assert_eq!(all.next(), Some(at(60)));
    }
}
