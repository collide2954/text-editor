//! Voice messages, which are `Ogg` files with Opus audio.

use std::fmt;
use std::io::Cursor;
use std::ops::Range;
use std::time::Duration;

use opus_pure::{
    Application, MAX_PACKET_BYTES, MAX_PACKET_SAMPLES, OggOpusReader, OggOpusWriter, OggPacket,
    OpusDecoder, OpusEncoder, OpusHead, Trim,
};
use text_editor_interface::RATE;

/// The number of samples in a packet, which is 20 ms.
const FRAME: usize = 960;
/// The number of bits in a second.
const BITS: i32 = 32_000;
/// The number of values in a waveform, and the largest value.
const BARS: usize = 100;
const HIGHEST: u32 = 31;

/// The number of samples in the shortest packet, which is 2.5 ms.
const SHORTEST: usize = 120;
/// The number of packets with fewer samples that a voice message can have. A normal one has some at
/// its start and one at its end. A file with only such packets would keep the decoder busy for
/// minutes.
const MOST_SHORT: usize = 1000;

/// A finished recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub bytes: Vec<u8>,
    pub length: Duration,
    pub waveform: Vec<u8>,
}

/// Returns the length of a number of samples.
pub fn length(samples: u64) -> Duration {
    Duration::from_millis(samples * 1000 / u64::from(RATE))
}

fn explain(error: &opus_pure::Error) -> String {
    format!("The voice message is damaged: {error}")
}

/// Encodes samples during a recording.
pub struct Encoder {
    opus: OpusEncoder,
    writer: OggOpusWriter<Vec<u8>>,
    /// The samples that do not fill a packet yet.
    rest: Vec<i16>,
    samples: u64,
    /// The loudest sample of each packet.
    peaks: Vec<u16>,
}

impl fmt::Debug for Encoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder").field("samples", &self.samples).finish_non_exhaustive()
    }
}

impl Encoder {
    pub fn new() -> Result<Self, String> {
        let rate = i32::try_from(RATE).unwrap_or_default();
        let mut opus =
            OpusEncoder::new(rate, 1, Application::Voip).map_err(|error| explain(&error))?;
        opus.bitrate_bps = BITS;
        let head = OpusHead::for_encoder(&opus, RATE);
        let writer = OggOpusWriter::new(Vec::new(), head).map_err(|error| explain(&error))?;
        Ok(Self { opus, writer, rest: Vec::new(), samples: 0, peaks: Vec::new() })
    }

    pub fn length(&self) -> Duration {
        length(self.samples)
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        self.samples += samples.len() as u64;
        self.rest.extend_from_slice(samples);
        let rest = std::mem::take(&mut self.rest);
        let (frames, rest) = rest.as_chunks::<FRAME>();
        for frame in frames {
            self.peaks.push(peak(frame));
            let packet = self.encode(frame)?;
            self.writer.write_packet(&packet).map_err(|error| explain(&error))?;
        }
        self.rest = rest.to_vec();
        Ok(())
    }

    fn encode(&mut self, frame: &[i16]) -> Result<Vec<u8>, String> {
        let mut packet = vec![0; MAX_PACKET_BYTES];
        let length =
            self.opus.encode_s16(frame, FRAME, &mut packet).map_err(|error| explain(&error))?;
        packet.truncate(length);
        Ok(packet)
    }

    /// Ends the recording. The encoder returns the last samples with a delay, so it gets silence
    /// after them, and the file contains the exact length.
    pub fn finish(mut self) -> Result<Voice, String> {
        let head = OpusHead::for_encoder(&self.opus, RATE);
        let end = u64::from(head.pre_skip) + self.samples;
        let mut rest = std::mem::take(&mut self.rest);
        if !rest.is_empty() {
            self.peaks.push(peak(&rest));
        }
        while let Some(missing) = end.checked_sub(self.granule()).filter(|missing| *missing > 0) {
            let count = rest.len().min(FRAME);
            let mut frame: Vec<i16> = rest.drain(..count).collect();
            frame.resize(FRAME, 0);
            let packet = self.encode(&frame)?;
            let count = u32::try_from(missing.min(FRAME as u64)).unwrap_or_default();
            self.writer
                .write_packet_with_duration(&packet, count)
                .map_err(|error| explain(&error))?;
        }
        let (length, waveform) = (self.length(), waveform(&self.peaks));
        let bytes = self.writer.finish().map_err(|error| explain(&error))?;
        Ok(Voice { bytes, length, waveform })
    }

    fn granule(&self) -> u64 {
        self.writer.granule().try_into().unwrap_or_default()
    }
}

fn peak(samples: &[i16]) -> u16 {
    samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or_default()
}

/// Returns the waveform of Telegram, which has 100 values with 5 bits each.
fn waveform(peaks: &[u16]) -> Vec<u8> {
    let highest = u32::from(peaks.iter().copied().max().unwrap_or_default().max(1));
    let mut bytes = vec![0; (BARS * 5).div_ceil(8)];
    for bar in 0..BARS {
        let start = bar * peaks.len() / BARS;
        let end = ((bar + 1) * peaks.len() / BARS).max(start + 1).min(peaks.len());
        let peak = peaks[start.min(end)..end].iter().copied().max().unwrap_or_default();
        let value = u32::from(peak) * HIGHEST / highest;
        // The bits of a value start with the lowest one, and can continue in the next byte.
        for bit in (0..5).filter(|bit| value >> bit & 1 == 1) {
            let at = bar * 5 + bit;
            bytes[at / 8] |= 1 << (at % 8);
        }
    }
    bytes
}

/// Decodes a voice message during its playback.
pub struct Decoder {
    reader: OggOpusReader<Cursor<Vec<u8>>>,
    opus: OpusDecoder,
    trim: Trim,
    channels: usize,
    packet: OggPacket,
    block: Vec<i16>,
    /// The samples of `block` that are not returned yet.
    left: Range<usize>,
    /// The number of packets with fewer than [`SHORTEST`] samples.
    short: usize,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder").field("channels", &self.channels).finish_non_exhaustive()
    }
}

impl Decoder {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        let rate = i32::try_from(RATE).unwrap_or_default();
        let reader = OggOpusReader::new(Cursor::new(bytes)).map_err(|error| explain(&error))?;
        let channels = usize::from(reader.head().channel_count).max(1);
        Ok(Self {
            opus: reader.head().decoder(rate).map_err(|error| explain(&error))?,
            trim: Trim::new(reader.head(), rate, channels).map_err(|error| explain(&error))?,
            packet: OggPacket::default(),
            block: vec![0; MAX_PACKET_SAMPLES * channels],
            left: 0..0,
            short: 0,
            channels,
            reader,
        })
    }

    /// Writes the next samples to a buffer, and returns their number. It is lower than the length
    /// of the buffer only at the end, or before a damaged packet.
    pub fn read(&mut self, buffer: &mut [i16]) -> usize {
        let mut count = 0;
        while count < buffer.len() {
            if self.left.is_empty() {
                if !self.decode().unwrap_or_default() {
                    break;
                }
                continue;
            }
            let samples = self.block[self.left.clone()].chunks_exact(self.channels);
            let new = samples.len().min(buffer.len() - count);
            for (target, samples) in buffer[count..].iter_mut().zip(samples) {
                *target = mean(samples);
            }
            count += new;
            self.left.start += new * self.channels;
        }
        count
    }

    /// Decodes the next packet, and returns whether there was one.
    fn decode(&mut self) -> Result<bool, opus_pure::Error> {
        if !self.reader.read_packet_into(&mut self.packet)? {
            return Ok(false);
        }
        let data = &self.packet.data;
        let count = self.opus.decode_s16(data, MAX_PACKET_SAMPLES, &mut self.block)?;
        self.left = self.trim.keep_range(&self.packet, count * self.channels);
        self.short += usize::from(self.left.len() < SHORTEST * self.channels);
        Ok(self.short <= MOST_SHORT)
    }
}

/// Returns the mean of the samples of all channels.
pub fn mean(samples: &[i16]) -> i16 {
    let sum: i32 = samples.iter().map(|sample| i32::from(*sample)).sum();
    let count = i32::try_from(samples.len()).unwrap_or(1).max(1);
    i16::try_from(sum / count).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the samples of a tone.
    fn tone(hertz: f64, count: u32) -> Vec<i16> {
        let sample = |index: u32| {
            let angle = f64::from(index) * hertz * std::f64::consts::TAU / f64::from(RATE);
            #[expect(clippy::cast_possible_truncation, reason = "the value is below 10,000")]
            let value = (angle.sin() * 10_000.0) as i16;
            value
        };
        (0..count).map(sample).collect()
    }

    /// Counts the changes from a negative to a positive sample.
    fn periods(samples: &[i16]) -> usize {
        samples.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count()
    }

    fn decoded(bytes: Vec<u8>, buffer: usize) -> Vec<i16> {
        let mut decoder = Decoder::new(bytes).unwrap();
        let mut samples = Vec::new();
        loop {
            let mut buffer = vec![0; buffer];
            let count = decoder.read(&mut buffer);
            samples.extend_from_slice(&buffer[..count]);
            if count < buffer.len() {
                return samples;
            }
        }
    }

    #[test]
    fn a_recording_comes_back_with_its_length_and_its_tone() {
        for count in [1, FRAME, FRAME + 1, 33_333] {
            let samples = tone(440.0, u32::try_from(count).unwrap());
            let mut encoder = Encoder::new().unwrap();
            for part in samples.chunks(700) {
                encoder.push(part).unwrap();
            }
            let voice = encoder.finish().unwrap();
            assert_eq!(voice.length, length(count as u64));
            assert_eq!(voice.waveform.len(), 63);
            let back = decoded(voice.bytes, 1000);
            assert_eq!(back.len(), count);
            if count == 33_333 {
                assert!(periods(&back).abs_diff(periods(&samples)) <= 2);
                assert!(peak(&back) > 8000 && peak(&back) < 12_000, "{}", peak(&back));
            }
        }
    }

    #[test]
    fn a_waveform_has_five_bits_for_each_value() {
        let values = |bytes: &[u8]| -> Vec<u8> {
            let bit = |at: usize| bytes[at / 8] >> (at % 8) & 1;
            (0..BARS).map(|bar| (0..5).map(|index| bit(bar * 5 + index) << index).sum()).collect()
        };
        let peaks: Vec<u16> = (0..200).map(|index| index * 100).collect();
        let bars = values(&waveform(&peaks));
        assert_eq!((bars[0], bars[50], bars[99]), (0, 15, 31));
        assert!(bars.is_sorted());
        assert_eq!(values(&waveform(&[5])), [31; BARS]);
        assert_eq!(values(&waveform(&[])), [0; BARS]);
    }

    #[test]
    fn a_damaged_voice_message_is_an_error() {
        assert!(Decoder::new(b"no sound".to_vec()).is_err());
    }

    #[test]
    fn a_file_with_packets_without_sound_ends_early() {
        let mut encoder = Encoder::new().unwrap();
        let packet = encoder.encode(&[0; FRAME]).unwrap();
        for _ in 0..20_000 {
            encoder.writer.write_packet_with_duration(&packet, 0).unwrap();
        }
        let mut decoder = Decoder::new(encoder.writer.finish().unwrap()).unwrap();
        assert_eq!(decoder.read(&mut [0; 480]), 0);
        assert_eq!(decoder.short, MOST_SHORT + 1);
    }
}
