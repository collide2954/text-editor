//! The sound of Windows.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Error, SampleFormat, StreamConfig};
use tokio::sync::mpsc::unbounded_channel;

use super::{Feed, RATE, Resampler, TICK};

/// The time between the last samples and the end of the stream, which the device needs for them.
const REST: Duration = Duration::from_millis(300);

fn explain(error: &Error) -> String {
    format!("The device for sound returned an error: {error}")
}

/// Runs work with a stream on its own thread, because a stream cannot move between threads. The
/// sender of the result is dropped when the future is dropped, and this ends the work.
struct Stop(#[expect(dead_code, reason = "only its end counts")] mpsc::Sender<()>);

/// Waits until the caller drops [`Stop`], or for a time. Returns whether to continue.
fn waits(stop: &mpsc::Receiver<()>, time: Duration) -> bool {
    matches!(stop.recv_timeout(time), Err(mpsc::RecvTimeoutError::Timeout))
}

/// Plays the samples until their end. `progress` gets the number of samples that the user has heard.
pub async fn play(feed: Feed, progress: impl Fn(u64)) -> Result<(), String> {
    enum Report {
        Position(u64),
        End(Result<(), String>),
    }
    let (sender, mut reports) = unbounded_channel();
    let (stop, stopped) = mpsc::channel();
    let _stop = Stop(stop);
    thread::spawn(move || {
        let work = || {
            let device = cpal::default_host().default_output_device();
            let device = device.ok_or("There is no speaker")?;
            let position = Arc::new(AtomicU64::new(0));
            let is_over = Arc::new(AtomicBool::new(false));
            let (errors, failed) = mpsc::channel();
            let configuration = StreamConfig {
                channels: 1,
                sample_rate: RATE,
                buffer_size: cpal::BufferSize::Default,
            };
            let fill = {
                let (position, is_over) = (Arc::clone(&position), Arc::clone(&is_over));
                move |samples: &mut [i16], _: &_| {
                    let count = feed.read(samples);
                    samples[count..].fill(0);
                    position.fetch_add(count as u64, Ordering::Relaxed);
                    is_over.fetch_or(count < samples.len(), Ordering::Relaxed);
                }
            };
            let fail = move |error: Error| drop(errors.send(explain(&error)));
            let stream = device.build_output_stream(configuration, fill, fail, None);
            let stream = stream.map_err(|error| explain(&error))?;
            stream.play().map_err(|error| explain(&error))?;
            while waits(&stopped, TICK) {
                if let Ok(error) = failed.try_recv() {
                    return Err(error);
                }
                if is_over.load(Ordering::Relaxed) {
                    waits(&stopped, REST);
                    break;
                }
                let position = position.load(Ordering::Relaxed);
                let _ = sender.send(Report::Position(position));
            }
            Ok(())
        };
        let result = work();
        let _ = sender.send(Report::End(result));
    });
    while let Some(report) = reports.recv().await {
        match report {
            Report::Position(position) => progress(position),
            Report::End(result) => return result,
        }
    }
    Err("The playback stopped with an error".into())
}

/// Sends the samples of the microphone to `tell`. This ends only with an error.
pub async fn record(tell: impl Fn(Vec<i16>) + Send + 'static) -> String {
    let (sender, mut result) = unbounded_channel();
    let (stop, stopped) = mpsc::channel();
    let _stop = Stop(stop);
    thread::spawn(move || {
        let error = capture(tell, &stopped).err();
        let _ = sender.send(error.unwrap_or_default());
    });
    let error = result.recv().await;
    error.unwrap_or_else(|| "The recording stopped with an error".into())
}

/// Records until `stopped` ends. The device selects the rate and the number of channels.
fn capture(
    tell: impl Fn(Vec<i16>) + Send + 'static,
    stopped: &mpsc::Receiver<()>,
) -> Result<(), String> {
    let device = cpal::default_host().default_input_device().ok_or("There is no microphone")?;
    let supported = device.default_input_config().map_err(|error| explain(&error))?;
    let format = supported.sample_format();
    let configuration: StreamConfig = supported.into();
    let channels = usize::from(configuration.channels).max(1);
    let mut resampler = Resampler::new(configuration.sample_rate);
    let mut send = move |all: Vec<i16>| {
        let mono = all.chunks_exact(channels).map(mean);
        tell(resampler.change(mono));
    };
    let (errors, failed) = mpsc::channel();
    let fail = move |error: Error| drop(errors.send(explain(&error)));
    let stream = match format {
        SampleFormat::I16 => device.build_input_stream(
            configuration,
            move |data: &[i16], _: &_| send(data.to_vec()),
            fail,
            None,
        ),
        SampleFormat::F32 => device.build_input_stream(
            configuration,
            move |data: &[f32], _: &_| send(data.iter().copied().map(whole).collect()),
            fail,
            None,
        ),
        other => return Err(format!("The microphone has the unknown format {other}")),
    };
    let stream = stream.map_err(|error| explain(&error))?;
    stream.play().map_err(|error| explain(&error))?;
    while waits(stopped, TICK) {
        if let Ok(error) = failed.try_recv() {
            return Err(error);
        }
    }
    Ok(())
}

/// Returns the mean of the samples of all channels.
fn mean(samples: &[i16]) -> i16 {
    let sum: i32 = samples.iter().map(|sample| i32::from(*sample)).sum();
    let count = i32::try_from(samples.len()).unwrap_or(1).max(1);
    i16::try_from(sum / count).unwrap_or_default()
}

/// Converts a sample between -1 and 1.
fn whole(sample: f32) -> i16 {
    #[expect(clippy::cast_possible_truncation, reason = "a cast of a large number saturates")]
    let sample = (sample * f32::from(i16::MAX)) as i16;
    sample
}
