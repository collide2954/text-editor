use std::io::{self, BufReader, BufWriter};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use text_editor_protocol::{read, write};
use text_editor_telegram_protocol::{FromTelegram, Request};

use crate::connection::quiet;

/// What the program for Telegram says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelegramNews {
    Said(FromTelegram),
    /// It has ended, for this reason.
    Ended(String),
}

/// The running program for Telegram. It ends when this value goes away.
#[derive(Debug)]
pub struct TelegramProgram {
    calls: Sender<Request>,
}

impl TelegramProgram {
    /// Starts the program on a thread of its own. Calls wait until it runs.
    pub fn start(
        prepare: impl FnOnce() -> io::Result<Command> + Send + 'static,
        mut tell: impl FnMut(TelegramNews) + Send + 'static,
    ) -> Self {
        let (calls, waiting) = channel();
        thread::spawn(move || {
            let reason = prepare()
                .and_then(|command| talk(command, waiting, &mut tell))
                .unwrap_or_else(|error| format!("The program for Telegram did not start: {error}"));
            tell(TelegramNews::Ended(reason));
        });
        Self { calls }
    }

    /// Hands a call to the program without a wait.
    pub fn send(&self, request: Request) {
        let _ = self.calls.send(request);
    }
}

fn talk(
    mut command: Command,
    waiting: Receiver<Request>,
    tell: &mut impl FnMut(TelegramNews),
) -> io::Result<String> {
    let mut program = quiet(&mut command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (Some(input), Some(output)) = (program.stdin.take(), program.stdout.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    thread::spawn(move || {
        let mut input = BufWriter::new(input);
        while let Ok(call) = waiting.recv() {
            if write(&mut input, &call).is_err() {
                break;
            }
        }
    });
    let mut output = BufReader::new(output);
    let reason = loop {
        match read(&mut output) {
            Ok(Some(message)) => tell(TelegramNews::Said(message)),
            Ok(None) => break "The program for Telegram has ended".to_owned(),
            Err(error) => {
                break format!("The connection to the program for Telegram broke: {error}");
            }
        }
    };
    drop(output);
    program.wait()?;
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the window hears from a program until it ends.
    fn heard(prepare: impl FnOnce() -> io::Result<Command> + Send + 'static) -> Vec<TelegramNews> {
        let (sender, news) = channel();
        let _program = TelegramProgram::start(prepare, move |message| {
            sender.send(message).unwrap_or_default();
        });
        news.iter().collect()
    }

    #[test]
    fn a_program_that_is_missing_gives_the_reason() {
        let news = heard(|| Ok(Command::new("no-such-program-for-telegram")));
        let [TelegramNews::Ended(reason)] = news.as_slice() else { panic!("{news:?}") };
        assert!(reason.starts_with("The program for Telegram did not start: "), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn the_window_hears_all_before_the_end() {
        use text_editor_telegram_protocol::{Event, State};

        let online = FromTelegram::Event(Event::State(State::Online));
        let file = tempfile::NamedTempFile::new().unwrap();
        write(&mut file.as_file(), &online).unwrap();
        let path = file.path().to_owned();
        let news = heard(move || {
            let mut command = Command::new("cat");
            command.arg(path);
            Ok(command)
        });
        let end = TelegramNews::Ended("The program for Telegram has ended".into());
        assert_eq!(news, [TelegramNews::Said(online), end]);
    }
}
