//! Measures the time from a key to a finished frame in the real window with a real host.

mod timed;

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use iced::{Element, Size, Subscription, Task, Theme};
use text_editor_window::{Key, Screen};

use crate::options::Options;
use crate::page::{FONT, Input};
use crate::{App, FONTS, Message};
use timed::{Timed, clock};

/// The limit at the 99th percentile, in milliseconds.
const LIMIT: f64 = 8.0;
const KEYS: u64 = 300;
const SCROLLS: u64 = 200;
const TEXT: &str = "let value = first.checked_add(second);\n";

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Goes to the middle of the file, and answers no to a question.
    Start,
    Type(char),
    Scroll,
    End,
}

#[derive(Clone, Debug)]
enum Event {
    App(Message),
    Step(Step, Instant),
}

pub fn run(options: Options, data: PathBuf) -> ExitCode {
    let settings = iced::Settings { vsync: false, default_font: FONT, ..iced::Settings::default() };
    let boot = move || {
        let (app, task) = App::new(&options, &data);
        (app, task.map(Event::App))
    };
    let window = iced::application::<_, Event, Theme, Timed>(boot, update, view)
        .settings(settings)
        .window_size(Size::new(1200.0, 800.0))
        .title("Speed test")
        .subscription(|_| Subscription::run(steps));
    if let Err(error) = FONTS.into_iter().fold(window, iced::Application::font).run() {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    let clock = clock();
    println!("{}", clock.card);
    let keys = line("key", &clock.keys);
    line("scroll", &clock.scrolls);
    if keys <= LIMIT { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Prints the times of one kind and returns the 99th percentile.
fn line(name: &str, times: &[Duration]) -> f64 {
    let mut times: Vec<f64> = times.iter().map(|time| time.as_secs_f64() * 1000.0).collect();
    times.sort_by(f64::total_cmp);
    let at = |percent: usize| {
        let place = (times.len() * percent).div_ceil(100).saturating_sub(1);
        times.get(place).copied().unwrap_or(f64::INFINITY)
    };
    let (half, most, all) = (at(50), at(99), at(100));
    println!("{name}: {} times, p50 {half:.2} ms, p99 {most:.2} ms, max {all:.2} ms", times.len());
    most
}

fn steps() -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let step = |wait, step| {
            thread::sleep(Duration::from_millis(wait));
            let _ = sender.unbounded_send(Event::Step(step, Instant::now()));
        };
        step(8000, Step::Start);
        thread::sleep(Duration::from_secs(1));
        // The waits run through 47 values in a mixed order, from 23 to 69 ms.
        for (n, character) in (0..KEYS).zip(TEXT.chars().cycle()) {
            step(23 + n * 17 % 47, Step::Type(character));
        }
        thread::sleep(Duration::from_millis(500));
        for _ in 0..SCROLLS {
            step(16, Step::Scroll);
        }
        step(500, Step::End);
    });
    receiver
}

fn update(app: &mut App, event: Event) -> Task<Event> {
    let input = match event {
        Event::App(message) => return app.update(message).map(Event::App),
        Event::Step(Step::End, _) => return iced::exit(),
        Event::Step(Step::Start, _) => {
            if app.editor.prompt().is_some() {
                let _ = app.update(Message::Input(Input::Key(Key::character('n'))));
            }
            if let Ok(key) = "next".parse() {
                for _ in 0..10 {
                    let _ = app.update(Message::Input(Input::Key(key)));
                }
            }
            println!("{}, {} lines in the window, {}", app.title(), app.size.0, app.screen.place);
            // Plain text is drawn faster than a file with colors.
            if !has_colors(&app.screen) {
                eprintln!("The file has no colors. Install its plugin, or give it with --plugin.");
                return iced::exit();
            }
            return Task::none();
        }
        Event::Step(Step::Type(character), start) => {
            clock().waiting.push((true, start));
            match character {
                '\n' => Input::Key("RET".parse().unwrap_or(Key::character(' '))),
                _ => Input::Key(Key::character(character)),
            }
        }
        Event::Step(Step::Scroll, start) => {
            clock().waiting.push((false, start));
            Input::Wheel(3)
        }
    };
    app.update(Message::Input(input)).map(Event::App)
}

fn has_colors(screen: &Screen) -> bool {
    screen.rows.iter().flat_map(|row| &row.parts).any(|part| part.kind.is_some())
}

fn view(app: &App) -> Element<'_, Event, Theme, Timed> {
    app.view().map(Event::App)
}

#[cfg(test)]
mod tests {
    use text_editor_window::{Editor, Kind};

    use super::*;

    #[test]
    fn a_plain_file_has_no_colors() {
        let mut editor = Editor::default();
        editor.press(Key::character('a'));
        let mut screen = editor.screen(9, 40);
        assert!(!has_colors(&screen));
        let part = screen.rows.iter_mut().flat_map(|row| &mut row.parts).next();
        part.unwrap().kind = Some(Kind::Keyword);
        assert!(has_colors(&screen));
    }
}
