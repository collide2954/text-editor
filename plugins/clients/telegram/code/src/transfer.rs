//! The long requests, which run beside the others. They continue without a connection to Telegram as
//! long as they do not need one.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::clock::Clock;
use text_editor_interface::picture::{Decoded, jpeg};
use text_editor_interface::{self as interface, Calls, NewFile, Outcome, RATE, SelectedFile};
use tokio::io::{AsyncWriteExt as _, DuplexStream, duplex};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, Semaphore, watch};
use tokio::time::{Instant, sleep_until};

use crate::messages::{Answer, Call, ChatId, Event, Form, FromTelegram, MessageId, Problem};
use crate::serve::{Client, LIMIT, SEND_LIMIT, problem, within};
use crate::telegram::{Attachment, Download as _, Failure, Media, Part, Telegram};
use crate::voice::{self, Decoder, Encoder, Voice};

/// The maximum length of the caption of a file in UTF-16 code units.
pub const LONGEST_CAPTION: usize = 1024;

/// The number of pictures and of files that are transferred at the same time.
const PICTURES: usize = 3;
const FILES: usize = 2;
/// The longest time without progress during a transfer.
const STALL: Duration = Duration::from_secs(90);
/// The shortest time between two reports of the progress.
const REPORT: Duration = Duration::from_millis(100);
/// The largest picture and the largest voice message that the client loads into memory, in bytes.
const LARGEST_PICTURE: u64 = 30_000_000;
const LARGEST_VOICE: u64 = 100_000_000;
/// The longest recording.
const LONGEST_RECORDING: Duration = Duration::from_hours(1);
/// The number of bytes of a file that one call reads, and the number that wait for the upload.
const CHUNK: u32 = 512 * 1024;
const WAITING: usize = 256 * 1024;
/// The number of samples in one call for the playback, which is 200 ms, and the number of calls that
/// wait for the speaker.
const SOUND: usize = RATE as usize / 5;
const AHEAD: usize = 10;

/// A request that runs beside the others.
#[derive(Debug)]
pub struct Job {
    id: u64,
    call: Call,
    cancel: Rc<Notify>,
}

/// A voice message that is recorded or waits until the user sends it.
#[derive(Debug)]
struct Recording {
    id: u64,
    stop: Rc<Notify>,
    voice: watch::Receiver<Option<Voice>>,
}

/// The state of the long requests.
#[derive(Debug)]
pub struct Jobs {
    queue: UnboundedSender<Job>,
    running: RefCell<HashMap<u64, Rc<Notify>>>,
    pictures: Semaphore,
    files: Semaphore,
    recording: RefCell<Option<Recording>>,
    playing: Cell<Option<u64>>,
}

impl Jobs {
    pub fn new() -> (Self, UnboundedReceiver<Job>) {
        let (queue, jobs) = unbounded_channel();
        let state = Self {
            queue,
            running: RefCell::default(),
            pictures: Semaphore::new(PICTURES),
            files: Semaphore::new(FILES),
            recording: RefCell::default(),
            playing: Cell::default(),
        };
        (state, jobs)
    }

    /// Allows to cancel a request before it starts.
    pub fn expect(&self, id: u64) {
        self.running.borrow_mut().entry(id).or_default();
    }

    /// Removes a request that does not start.
    pub fn forget(&self, id: u64) {
        self.running.borrow_mut().remove(&id);
    }

    pub fn start(&self, id: u64, call: Call) {
        let cancel = Rc::clone(self.running.borrow_mut().entry(id).or_default());
        let _ = self.queue.send(Job { id, call, cancel });
    }

    /// Cancels a request, and deletes its recording.
    pub fn cancel(&self, id: u64) {
        self.recording.borrow_mut().take_if(|recording| recording.id == id);
        if let Some(cancel) = self.running.borrow().get(&id) {
            cancel.notify_one();
        }
    }
}

/// Whether a request runs beside the others.
pub const fn is_long(call: &Call) -> bool {
    matches!(
        call,
        Call::Picture { .. }
            | Call::Save { .. }
            | Call::Play { .. }
            | Call::SendFile { .. }
            | Call::SendVoice { .. }
    )
}

/// The progress of a transfer.
struct Progress<'a, F> {
    id: u64,
    total: Option<u64>,
    /// The time of the last change.
    changed: Cell<Instant>,
    reported: Cell<Option<Instant>>,
    tell: &'a F,
}

impl<'a, F: Fn(FromTelegram)> Progress<'a, F> {
    fn new(id: u64, total: Option<u64>, tell: &'a F) -> Self {
        Self { id, total, changed: Cell::new(Instant::now()), reported: Cell::new(None), tell }
    }

    fn set(&self, done: u64) {
        let now = Instant::now();
        self.changed.set(now);
        if self.reported.get().is_none_or(|last| now - last >= REPORT) {
            self.reported.set(Some(now));
            let event = Event::Progress { id: self.id, done, total: self.total };
            (self.tell)(FromTelegram::Event(event));
        }
    }

    /// Waits until the transfer has made no progress for some time.
    async fn stall(&self) -> Failure {
        loop {
            let end = self.changed.get() + STALL;
            if end <= Instant::now() {
                return Failure::Offline("Telegram did not respond".into());
            }
            sleep_until(end).await;
        }
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis().try_into().unwrap_or(u64::MAX)
}

fn refused(reason: &str) -> Problem {
    Problem::Refused(reason.into())
}

pub fn long_caption() -> Problem {
    refused("The caption of a file can have at most 1024 characters")
}

/// The problem of a message that Telegram has possibly received.
pub fn unsure(failure: &Failure) -> Problem {
    match failure {
        Failure::Offline(_) => Problem::Unsure,
        other => problem(other),
    }
}

impl<T: Telegram, F: Fn(FromTelegram)> Client<'_, T, F> {
    /// Runs the long requests at the same time. It does not end.
    pub async fn run_jobs(&self, mut jobs: UnboundedReceiver<Job>) {
        let mut running = FuturesUnordered::new();
        loop {
            select! {
                Some(job) = jobs.recv() => running.push(self.run_job(job)),
                Some(()) = running.next() => {}
                else => return,
            }
        }
    }

    async fn run_job(&self, Job { id, call, cancel }: Job) {
        let result = select! {
            biased;
            () = cancel.notified() => Err(Problem::Canceled),
            result = Box::pin(self.do_job(id, call)) => result,
        };
        self.jobs.running.borrow_mut().remove(&id);
        self.reply(id, result);
    }

    async fn do_job(&self, id: u64, call: Call) -> Result<Answer, Problem> {
        match call {
            Call::Picture { chat, message, size } => self.picture(chat, message, size).await,
            Call::Save { chat, message } => self.save(id, chat, message).await,
            Call::Play { chat, message } => self.play(id, chat, message).await,
            Call::SendFile { chat, file, form, text, original } => {
                self.send_file(id, (chat, original), file, form, &text).await
            }
            Call::Record => self.record(id).await,
            Call::SendVoice { chat, recording, original } => {
                self.send_voice(id, (chat, original), recording).await
            }
            _ => Err(refused("This request is not a long one")),
        }
    }

    fn check(&self, chat: ChatId) -> Result<(), Problem> {
        if self.account.borrow().has(chat) { Ok(()) } else { Err(Problem::UnknownChat) }
    }

    /// Downloads an attachment into memory.
    async fn fetch(
        &self,
        chat: ChatId,
        message: MessageId,
        part: Part,
        most: u64,
    ) -> Result<Vec<u8>, Problem> {
        let download = within(LIMIT, self.telegram.download(chat, message, part)).await;
        let mut download = download.map_err(|failure| problem(&failure))?;
        let mut bytes = Vec::new();
        while let Some(part) =
            within(STALL, download.next()).await.map_err(|failure| problem(&failure))?
        {
            bytes.extend(part);
            if bytes.len() as u64 > most {
                return Err(refused("The file is too large"));
            }
        }
        Ok(bytes)
    }

    async fn picture(
        &self,
        chat: ChatId,
        message: MessageId,
        size: [u32; 2],
    ) -> Result<Answer, Problem> {
        self.check(chat)?;
        let _permit = self.jobs.pictures.acquire().await;
        let bytes = self.fetch(chat, message, Part::Picture(size), LARGEST_PICTURE).await?;
        let picture = jpeg(&bytes).map_err(Problem::Refused)?;
        let Decoded { size, pixels } = picture.fitted(size);
        Ok(Answer::Picture { size, pixels })
    }

    async fn save(&self, id: u64, chat: ChatId, message: MessageId) -> Result<Answer, Problem> {
        self.check(chat)?;
        let _permit = self.jobs.files.acquire().await;
        let download = within(LIMIT, self.telegram.download(chat, message, Part::File)).await;
        let mut download = download.map_err(|failure| problem(&failure))?;
        let attachment = download.attachment().clone();
        let system = |error| Problem::System(format!("The file cannot be saved: {error}"));
        let name = name_of(&attachment, self.clock);
        let file = NewFile::create(self.calls, name).await.map_err(system)?;
        let progress = Progress::new(id, Some(attachment.size), self.tell);
        let mut done = 0;
        progress.set(done);
        while let Some(part) =
            within(STALL, download.next()).await.map_err(|failure| problem(&failure))?
        {
            done += part.len() as u64;
            file.append(part).await.map_err(system)?;
            progress.set(done);
        }
        if done < attachment.size {
            return Err(Problem::Offline);
        }
        Ok(Answer::Saved { path: file.finish().await.map_err(system)? })
    }

    /// Uploads and sends a file. `original` is the message that it is a reply to.
    async fn deliver(
        &self,
        id: u64,
        (chat, original): (ChatId, Option<MessageId>),
        (content, name, size): (Content, String, u64),
        media: Media,
        text: &str,
    ) -> Result<Answer, Problem> {
        let progress = Progress::new(id, Some(size), self.tell);
        progress.set(0);
        let (mut source, target) = duplex(WAITING);
        let result = {
            let mut upload = pin!(self.telegram.upload(&mut source, name, size));
            let mut read = pin!(self.read_to(target, content, |done| progress.set(done)));
            select! {
                file = &mut upload => file,
                Err(error) = &mut read => {
                    Err(Failure::Refused(format!("The file cannot be read: {error}")))
                }
                failure = progress.stall() => Err(failure),
            }
        };
        let file = result.map_err(|failure| problem(&failure))?;
        // From now on, Telegram can receive the message, so the user can no longer cancel it.
        self.jobs.running.borrow_mut().remove(&id);
        let sent = self.telegram.send_file(chat, file, media, text, original);
        let sent = within(SEND_LIMIT, sent).await;
        let message = sent.map_err(|failure| unsure(&failure))?;
        Ok(self.sent(chat, message))
    }

    /// Writes the content of an upload to its queue. `progress` receives the number of bytes.
    async fn read_to(
        &self,
        mut target: DuplexStream,
        content: Content,
        progress: impl Fn(u64),
    ) -> Result<(), String> {
        let mut done = 0;
        let mut write = async |bytes: &[u8]| {
            for part in bytes.chunks(WAITING) {
                // An error means that the upload has ended, which has its own reason.
                let _ = target.write_all(part).await;
                done += part.len() as u64;
                progress(done);
            }
            done
        };
        let file = match content {
            Content::Voice(bytes) => {
                write(&bytes).await;
                return Ok(());
            }
            Content::File(file) => file,
        };
        let mut start = 0;
        loop {
            let read = interface::Call::Read { file: file.id(), start, length: CHUNK };
            match self.calls.call(read).await? {
                Outcome::Content(bytes) if !bytes.is_empty() => start = write(&bytes).await,
                _ => return Ok(()),
            }
        }
    }

    async fn send_file(
        &self,
        id: u64,
        place: (ChatId, Option<MessageId>),
        file: Rc<SelectedFile>,
        form: Form,
        text: &str,
    ) -> Result<Answer, Problem> {
        self.check(place.0)?;
        if text.encode_utf16().count() > LONGEST_CAPTION {
            return Err(long_caption());
        }
        let _permit = self.jobs.files.acquire().await;
        let media = match form {
            Form::Picture => Media::Picture,
            Form::File => Media::File,
        };
        let (name, size) = (file.name().to_owned(), file.size());
        self.deliver(id, place, (Content::File(file), name, size), media, text).await
    }

    async fn play(&self, id: u64, chat: ChatId, message: MessageId) -> Result<Answer, Problem> {
        self.check(chat)?;
        self.stop_playback(Some(id));
        let bytes = self.fetch(chat, message, Part::File, LARGEST_VOICE).await?;
        let voice = Decoder::new(bytes).map_err(Problem::Refused)?;
        let progress = Progress::new(id, None, self.tell);
        progress.set(0);
        let play = self.play_voice(voice, |position| progress.set(millis(position)));
        // The playback does not depend on this request.
        let mark = async {
            let _ = within(LIMIT, self.telegram.mark_played(chat, message)).await;
        };
        let (result, ()) = tokio::join!(play, mark);
        result.map_err(Problem::System)?;
        Ok(Answer::Done)
    }

    /// Plays a voice message until its end. `progress` receives the position.
    async fn play_voice(
        &self,
        mut voice: Decoder,
        progress: impl Fn(Duration),
    ) -> Result<(), String> {
        let _stop = AtEnd { calls: self.calls, call: interface::Call::StopPlayback };
        let (mut waiting, mut is_end, mut played) = (VecDeque::new(), false, 0);
        loop {
            while !is_end && waiting.len() < AHEAD {
                let mut samples = vec![0; SOUND];
                let count = voice.read(&mut samples);
                samples.truncate(count);
                is_end = count < SOUND;
                let call = interface::Call::Play { samples, is_end };
                waiting.push_back((count as u64, self.calls.call(call)));
            }
            let Some((count, outcome)) = waiting.pop_front() else { return Ok(()) };
            outcome.await?;
            played += count;
            progress(voice::length(played));
        }
    }

    /// Stops the current playback, because only one voice message plays at a time.
    fn stop_playback(&self, next: Option<u64>) {
        if let Some(old) = self.jobs.playing.replace(next) {
            self.jobs.cancel(old);
        }
    }

    async fn record(&self, id: u64) -> Result<Answer, Problem> {
        let stop = Rc::new(Notify::new());
        let (finished, voice) = watch::channel(None);
        {
            let mut recording = self.jobs.recording.borrow_mut();
            let is_running = |old: &Recording| old.voice.has_changed().is_ok();
            if recording.as_ref().is_some_and(is_running) {
                return Err(refused("A voice message is being recorded"));
            }
            *recording = Some(Recording { id, stop: Rc::clone(&stop), voice });
        }
        self.stop_playback(None);
        match self.voice(id, &stop).await {
            Ok((voice, problem)) => {
                finished.send_replace(Some(voice));
                Ok(problem.map_or(Answer::Done, |reason| Answer::Stopped { reason }))
            }
            Err(error) => {
                self.jobs.recording.borrow_mut().take_if(|recording| recording.id == id);
                Err(Problem::System(error))
            }
        }
    }

    /// Records until `stop` or until the device fails. If there are samples until the failure, the
    /// result contains them and the reason.
    async fn voice(&self, id: u64, stop: &Notify) -> Result<(Voice, Option<String>), String> {
        let mut encoder = Box::new(Encoder::new()?);
        let progress = Progress::new(id, None, self.tell);
        progress.set(0);
        let (end, mut samples) = self.calls.record();
        let mut end = pin!(end);
        let mut problem = None;
        {
            let _stop = AtEnd { calls: self.calls, call: interface::Call::StopRecording };
            while encoder.length() < LONGEST_RECORDING {
                select! {
                    biased;
                    () = stop.notified() => break,
                    Some(part) = samples.recv() => {
                        encoder.push(&part)?;
                        progress.set(millis(encoder.length()));
                    }
                    result = &mut end => {
                        problem = Some(result.err().unwrap_or_else(|| "The recording ended".into()));
                        break;
                    }
                }
            }
        }
        // The microphone sends its last samples before the end of the call.
        while let Some(part) = samples.recv().await {
            encoder.push(&part)?;
        }
        if encoder.length().is_zero() {
            return Err(problem.unwrap_or_else(|| "The recording is empty".into()));
        }
        Ok((encoder.finish()?, problem))
    }

    async fn send_voice(
        &self,
        id: u64,
        place: (ChatId, Option<MessageId>),
        recording: u64,
    ) -> Result<Answer, Problem> {
        self.check(place.0)?;
        let missing = || refused("The recording does not exist");
        let mut voice = {
            let current = self.jobs.recording.borrow();
            let current = current.as_ref().filter(|current| current.id == recording);
            let current = current.ok_or_else(missing)?;
            current.stop.notify_one();
            current.voice.clone()
        };
        let voice = voice.wait_for(Option::is_some).await.map_err(|_| missing())?.clone();
        let Voice { bytes, length, waveform } = voice.ok_or_else(missing)?;
        let _permit = self.jobs.files.acquire().await;
        let size = bytes.len() as u64;
        let source = (Content::Voice(bytes), "voice.ogg".to_owned(), size);
        let sent = self.deliver(id, place, source, Media::Voice { length, waveform }, "").await?;
        self.jobs.recording.borrow_mut().take_if(|current| current.id == recording);
        Ok(sent)
    }
}

/// The content of an upload.
enum Content {
    File(Rc<SelectedFile>),
    Voice(Vec<u8>),
}

/// Sends a call when it is dropped, so that the sound also stops when a request is canceled.
struct AtEnd<'a> {
    calls: &'a Calls,
    call: interface::Call,
}

impl Drop for AtEnd<'_> {
    fn drop(&mut self) {
        self.calls.send(self.call.clone());
    }
}

/// Returns the name for an attachment. If the sender has not chosen one, it contains the kind and the
/// time of the message.
fn name_of(attachment: &Attachment, clock: &Clock) -> String {
    let last = attachment.name.rsplit(['/', '\\']).next().unwrap_or_default();
    if last.chars().any(|one| one != '.' && !one.is_whitespace()) {
        return attachment.name.clone();
    }
    let kind = match attachment.media_type.split('/').next().unwrap_or_default() {
        "image" => "Picture",
        "video" => "Video",
        "audio" => "Sound",
        _ => "File",
    };
    let extension = match attachment.media_type.as_str() {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        "image/gif" => ".gif",
        "video/mp4" => ".mp4",
        "video/webm" => ".webm",
        "video/quicktime" => ".mov",
        "audio/ogg" => ".ogg",
        "audio/mpeg" => ".mp3",
        "audio/mp4" => ".m4a",
        "application/pdf" => ".pdf",
        "application/zip" => ".zip",
        "text/plain" => ".txt",
        _ => "",
    };
    format!("{kind} {}{extension}", clock.stamp(attachment.time))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_a_name_gets_its_kind_and_its_time() {
        // Friday, 25 December 2026, 20:02.
        let clock = Clock::new(|| 0);
        let name = |name: &str, media_type: &str| {
            let (name, media_type) = (name.into(), media_type.into());
            name_of(&Attachment { name, media_type, size: 1, time: 1_798_228_920 }, &clock)
        };
        assert_eq!(name("plan.pdf", "image/png"), "plan.pdf");
        assert_eq!(name("", "image/jpeg"), "Picture 2026-12-25 20.02.jpg");
        assert_eq!(name("a/b/. .", "video/mp4"), "Video 2026-12-25 20.02.mp4");
        assert_eq!(name("  ", "font/ttf"), "File 2026-12-25 20.02");
    }
}
