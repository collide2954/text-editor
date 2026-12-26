//! The sound server of Linux, which is `PulseAudio` or `PipeWire` with the same protocol.

use std::time::Duration;

use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
use pulseaudio::protocol::{
    ChannelMap, ChannelVolume, DEFAULT_SINK, DEFAULT_SOURCE, PlaybackStreamParams, PulseError,
    RecordStreamParams, SampleFormat, SampleSpec,
};
use pulseaudio::{AsPlaybackSource, Client, ClientError};
use tokio::select;
use tokio::time::sleep;

use super::{Feed, RATE, TICK};

/// The time in which a playback has to end after its stream is gone.
const END: Duration = Duration::from_secs(1);
/// The number of bytes in a sample.
const SAMPLE: usize = size_of::<i16>();
/// The number of bytes in a tenth of a second, after which the server sends a part of a recording.
const PART: u32 = RATE / 10 * 2;
/// The number of bytes that the server keeps of a playback.
const AHEAD: u32 = 4 * PART;

const FORMAT: SampleSpec =
    SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: RATE };

fn explain(error: &ClientError) -> String {
    match error {
        ClientError::ServerUnavailable | ClientError::Io(_) => {
            "There is no connection to the sound server".into()
        }
        ClientError::ServerError(PulseError::NoEntity) => "There is no device for sound".into(),
        ClientError::ServerError(error) => format!("The sound server returned an error: {error}"),
        error => format!("The connection to the sound server failed: {error}"),
    }
}

fn connect() -> Result<Client, String> {
    Client::from_env(c"text-editor").map_err(|error| explain(&error))
}

/// Plays the samples until their end. `progress` gets the number of samples that the user has heard.
pub async fn play(feed: Feed, progress: impl Fn(u64)) -> Result<(), String> {
    let source = move |bytes: &mut [u8]| {
        let mut samples = vec![0; bytes.len() / SAMPLE];
        let count = feed.read(&mut samples);
        for (target, sample) in bytes.as_chunks_mut::<SAMPLE>().0.iter_mut().zip(&samples[..count])
        {
            *target = sample.to_le_bytes();
        }
        count * SAMPLE
    };
    let parameters = PlaybackStreamParams {
        sample_spec: FORMAT,
        channel_map: ChannelMap::mono(),
        cvolume: Some(ChannelVolume::norm(1)),
        sink_name: Some(DEFAULT_SINK.to_owned()),
        buffer_attr: BufferAttr { target_length: AHEAD, ..BufferAttr::default() },
        flags: StreamFlags { adjust_latency: true, ..StreamFlags::default() },
        ..PlaybackStreamParams::default()
    };
    let client = connect()?;
    let stream = client.create_playback_stream(parameters, source.as_playback_source());
    let stream = Box::pin(stream).await.map_err(|error| explain(&error))?;
    // After the last sample, the latency can rise again, but the position does not go back.
    let report = async {
        let mut last = 0;
        loop {
            sleep(TICK).await;
            let position = match stream.timing_info().await {
                Ok(position) => position,
                Err(error) => {
                    // The stream also ends after its last sample. Then the other future is ready.
                    sleep(END).await;
                    break error;
                }
            };
            let samples = u64::try_from(position.read_offset).unwrap_or(0) / SAMPLE as u64;
            let latency = position.sink_usec * u64::from(RATE) / 1_000_000;
            last = last.max(samples.saturating_sub(latency));
            progress(last);
        }
    };
    select! {
        result = stream.play_all() => result.map_err(|error| explain(&error)),
        error = report => Err(explain(&error)),
    }
}

/// Sends the samples of the microphone to `tell`. This ends only with an error.
pub async fn record(tell: impl Fn(Vec<i16>) + Send + 'static) -> String {
    let sink = move |bytes: &[u8]| {
        let (bytes, _) = bytes.as_chunks();
        tell(bytes.iter().copied().map(i16::from_le_bytes).collect());
    };
    let parameters = RecordStreamParams {
        sample_spec: FORMAT,
        channel_map: ChannelMap::mono(),
        cvolume: Some(ChannelVolume::norm(1)),
        source_name: Some(DEFAULT_SOURCE.to_owned()),
        buffer_attr: BufferAttr { fragment_size: PART, ..BufferAttr::default() },
        flags: StreamFlags { adjust_latency: true, ..StreamFlags::default() },
        ..RecordStreamParams::default()
    };
    let client = match connect() {
        Ok(client) => client,
        Err(error) => return error,
    };
    let stream = match Box::pin(client.create_record_stream(parameters, sink)).await {
        Ok(stream) => stream,
        Err(error) => return explain(&error),
    };
    loop {
        sleep(TICK).await;
        if let Err(error) = stream.timing_info().await {
            return explain(&error);
        }
    }
}
