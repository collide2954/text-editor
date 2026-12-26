//! The speaker and the microphone of this computer. All sound has one channel and [`RATE`] samples in
//! a second.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use text_editor_interface::{Call, Outcome, Problem, RATE, RequestId, ServiceEvent, ToPlugin};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::{JoinHandle, spawn_local};

#[cfg(not(windows))]
#[path = "sound/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "sound/windows.rs"]
mod system;

/// The time between two reports of the position.
const TICK: Duration = Duration::from_millis(200);
/// The maximum number of samples that wait for the device, which is a minute.
const MOST_WAITING: usize = 60 * RATE as usize;

/// The samples that the device has not taken yet. The device gets silence if the next ones are late.
#[derive(Clone, Debug, Default)]
struct Feed(Arc<Mutex<Waiting>>);

#[derive(Debug, Default)]
struct Waiting {
    samples: VecDeque<i16>,
    is_complete: bool,
    /// The number of samples until now, and the number of samples of silence.
    added: u64,
    silent: u64,
}

impl Feed {
    fn with<T>(&self, work: impl FnOnce(&mut Waiting) -> T) -> T {
        work(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Adds samples, and returns the position after them. Returns `None` if too many are waiting, or
    /// after the last ones.
    fn add(&self, samples: Vec<i16>, is_complete: bool) -> Option<u64> {
        self.with(|waiting| {
            if waiting.is_complete || waiting.samples.len() + samples.len() > MOST_WAITING {
                return None;
            }
            waiting.added += samples.len() as u64;
            waiting.samples.extend(samples);
            waiting.is_complete = is_complete;
            Some(waiting.added)
        })
    }

    /// Fills the buffer of the device. The result is smaller than the buffer only at the end.
    fn read(&self, target: &mut [i16]) -> usize {
        self.with(|waiting| {
            let count = target.len().min(waiting.samples.len());
            for (target, sample) in target.iter_mut().zip(waiting.samples.drain(..count)) {
                *target = sample;
            }
            if waiting.is_complete {
                return count;
            }
            target[count..].fill(0);
            waiting.silent += (target.len() - count) as u64;
            target.len()
        })
    }

    /// Converts a position of the device, which counts the silence too.
    fn position(&self, played: u64) -> u64 {
        self.with(|waiting| played.saturating_sub(waiting.silent))
    }
}

/// The calls that wait until the device has played their samples, with the position after them.
type Pending = Rc<RefCell<VecDeque<(u64, RequestId)>>>;

struct Playback {
    feed: Feed,
    pending: Pending,
    task: JoinHandle<()>,
}

/// The sound of one plugin. It runs on the thread of the plugin.
pub struct Sound {
    reply: UnboundedSender<ToPlugin>,
    playback: Option<Playback>,
    recording: Option<(RequestId, JoinHandle<()>)>,
}

impl Sound {
    pub const fn new(reply: UnboundedSender<ToPlugin>) -> Self {
        Self { reply, playback: None, recording: None }
    }

    pub fn run(&mut self, request: RequestId, call: Call) {
        match call {
            Call::Play { samples, is_end } => self.play(request, samples, is_end),
            Call::StopPlayback => {
                self.stop_playback();
                answer(&self.reply, request, Ok(Outcome::Done));
            }
            Call::Record => self.record(request),
            Call::StopRecording => {
                if let Some((recording, task)) = self.recording.take()
                    && !task.is_finished()
                {
                    task.abort();
                    answer(&self.reply, recording, Ok(Outcome::Done));
                }
                answer(&self.reply, request, Ok(Outcome::Done));
            }
            _ => answer(&self.reply, request, Err(Problem::NotAllowed)),
        }
    }

    /// Adds samples to the playback. If there is none, a new one starts.
    fn play(&mut self, request: RequestId, samples: Vec<i16>, is_end: bool) {
        let is_over = |playback: &Playback| {
            playback.task.is_finished() || playback.feed.with(|waiting| waiting.is_complete)
        };
        if self.playback.as_ref().is_none_or(is_over) {
            self.stop_playback();
            self.playback = Some(self.start());
        }
        let Some(playback) = &self.playback else { return };
        if let Some(end) = playback.feed.add(samples, is_end) {
            playback.pending.borrow_mut().push_back((end, request));
        } else {
            let problem = Problem::Failed("Too much sound is waiting".into());
            answer(&self.reply, request, Err(problem));
        }
    }

    fn start(&self) -> Playback {
        let (feed, pending) = (Feed::default(), Pending::default());
        let (own, waiting, reply) = (feed.clone(), Rc::clone(&pending), self.reply.clone());
        let task = spawn_local(async move {
            let progress = |played| {
                let position = own.position(played);
                let mut waiting = waiting.borrow_mut();
                while let Some((_, request)) = waiting.pop_front_if(|(end, _)| *end <= position) {
                    answer(&reply, request, Ok(Outcome::Done));
                }
            };
            let result = system::play(own.clone(), progress).await;
            for (_, request) in waiting.take() {
                let result = result.clone().map(|()| Outcome::Done).map_err(Problem::Failed);
                answer(&reply, request, result);
            }
        });
        Playback { feed, pending, task }
    }

    fn stop_playback(&mut self) {
        if let Some(Playback { pending, task, .. }) = self.playback.take() {
            task.abort();
            for (_, request) in pending.take() {
                let problem = Problem::Failed("The playback has stopped".into());
                answer(&self.reply, request, Err(problem));
            }
        }
    }

    fn record(&mut self, request: RequestId) {
        if self.recording.as_ref().is_some_and(|(_, task)| !task.is_finished()) {
            let problem = Problem::Failed("The microphone is already recording".into());
            return answer(&self.reply, request, Err(problem));
        }
        let reply = self.reply.clone();
        let task = spawn_local(async move {
            let own = reply.clone();
            let tell = move |samples| {
                let _ = own.send(ToPlugin::Service(ServiceEvent::Recorded(samples)));
            };
            let error = system::record(tell).await;
            answer(&reply, request, Err(Problem::Failed(error)));
        });
        self.recording = Some((request, task));
    }
}

fn answer(reply: &UnboundedSender<ToPlugin>, request: RequestId, result: Result<Outcome, Problem>) {
    let _ = reply.send(ToPlugin::Replied { request, result });
}

/// Changes the rate of a recording to [`RATE`]. Between two old samples, the values follow a line.
#[cfg_attr(not(windows), allow(dead_code, reason = "the sound server changes the rate on Linux"))]
#[derive(Debug)]
struct Resampler {
    rate: u32,
    last: Option<i16>,
    /// The position of the next new sample after `last`, in units of 1 / `RATE` old samples.
    position: u64,
}

#[cfg_attr(not(windows), allow(dead_code, reason = "the sound server changes the rate on Linux"))]
impl Resampler {
    const fn new(rate: u32) -> Self {
        Self { rate, last: None, position: 0 }
    }

    fn change(&mut self, samples: impl IntoIterator<Item = i16>) -> Vec<i16> {
        let unit = u64::from(RATE);
        let mut result = Vec::new();
        for sample in samples {
            let Some(last) = self.last.replace(sample) else { continue };
            while self.position < unit {
                let step = (i64::from(sample) - i64::from(last)) * self.position.cast_signed();
                let value = i64::from(last) + step / unit.cast_signed();
                result.push(i16::try_from(value).unwrap_or_default());
                self.position += u64::from(self.rate);
            }
            self.position -= unit;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use tokio::sync::mpsc::unbounded_channel;
    use tokio::task::LocalSet;
    use tokio::time::{sleep, timeout};

    use super::*;

    /// Returns the samples of a tone.
    fn tone(hertz: f64, count: u32, rate: u32) -> Vec<i16> {
        let sample = |index: u32| (f64::from(index) * hertz * TAU / f64::from(rate)).sin() * 9000.0;
        #[expect(clippy::cast_possible_truncation, reason = "the samples are lower than 9000")]
        let round = |sample: f64| sample as i16;
        (0..count).map(sample).map(round).collect()
    }

    /// Counts the changes from a negative to a positive sample.
    fn periods(samples: &[i16]) -> usize {
        samples.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count()
    }

    #[test]
    fn a_resampler_keeps_the_tone() {
        for rate in [16_000, 44_100, 48_000, 96_000] {
            let samples = tone(440.0, rate, rate);
            let mut resampler = Resampler::new(rate);
            let new: Vec<_> =
                samples.chunks(441).flat_map(|part| resampler.change(part.to_vec())).collect();
            assert!(new.len().abs_diff(RATE as usize) <= 4, "{} at {rate}", new.len());
            assert!(periods(&new).abs_diff(440) <= 1, "{} at {rate}", periods(&new));
        }
    }

    #[test]
    fn late_samples_leave_silence_that_does_not_count() {
        let feed = Feed::default();
        assert_eq!(feed.add(vec![1, 2, 3], false), Some(3));
        let mut buffer = [9; 5];
        assert_eq!((feed.read(&mut buffer), buffer), (5, [1, 2, 3, 0, 0]));
        assert_eq!(feed.position(5), 3);
        assert_eq!(feed.add(vec![4], true), Some(4));
        assert_eq!((feed.read(&mut buffer), buffer[0]), (1, 4));
        assert_eq!(feed.position(6), 4);
        assert_eq!(feed.add(vec![5], false), None, "after the end");
        assert_eq!(Feed::default().add(vec![0; MOST_WAITING + 1], false), None);
    }

    /// The microphone has to receive the sound of the speaker, such as the monitor of a null sink:
    ///
    /// ```text
    /// pactl load-module module-null-sink sink_name=loop norewinds=1
    /// pactl set-default-sink loop
    /// pactl set-default-source loop.monitor
    /// ```
    #[tokio::test]
    #[ignore = "it needs a sound server with a loop"]
    async fn a_playback_is_recorded() {
        LocalSet::new()
            .run_until(async {
                let (reply, mut replies) = unbounded_channel();
                let mut sound = Sound::new(reply);
                let id = RequestId;
                sound.run(id(0), Call::Record);
                sleep(Duration::from_millis(500)).await;
                let samples = tone(440.0, 2 * RATE, RATE);
                for (part, number) in samples.chunks(RATE as usize / 2).zip(1..) {
                    let call = Call::Play { samples: part.to_vec(), is_end: number == 4 };
                    sound.run(id(number), call);
                }
                let (mut recorded, mut played) = (Vec::new(), Vec::new());
                let begin = std::time::Instant::now();
                while played.len() < 4 {
                    let message = timeout(Duration::from_secs(5), replies.recv());
                    match message.await.unwrap().unwrap() {
                        ToPlugin::Service(ServiceEvent::Recorded(part)) => recorded.extend(part),
                        ToPlugin::Replied { request, result: Ok(Outcome::Done) } => {
                            played.push((request, begin.elapsed().as_millis()));
                        }
                        other => panic!("{other:?}"),
                    }
                }
                sleep(Duration::from_millis(500)).await;
                sound.run(id(5), Call::StopRecording);
                assert!(played.iter().map(|(request, _)| request.0).eq(1..5), "{played:?}");
                assert!((400..1200).contains(&played[0].1), "{played:?}");
                assert!((1900..3000).contains(&played[3].1), "{played:?}");
                while let Ok(message) = replies.try_recv() {
                    if let ToPlugin::Service(ServiceEvent::Recorded(part)) = message {
                        recorded.extend(part);
                    }
                }
                let is_loud = |part: &&[i16]| part.iter().any(|sample| sample.abs() > 3000);
                let parts = recorded.chunks(RATE as usize / 100);
                let loud: Vec<i16> = parts.filter(is_loud).flatten().copied().collect();
                let length = loud.len() * 1000 / RATE as usize;
                assert!((1900..=2100).contains(&length), "{length} ms of {}", recorded.len());
                assert!((860..=900).contains(&periods(&loud)), "{} periods", periods(&loud));
            })
            .await;
    }
}
