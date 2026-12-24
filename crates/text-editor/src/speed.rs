//! Measures the time from a key to a finished frame in the real window with a real host. The names
//! that can go on are made up, so that no language server is needed.

mod timed;

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{UnboundedReceiver, unbounded};
use iced::{Element, Size, Subscription, Task, Theme};
use text_editor_protocol::{Answer, Call, Entry, Reply, Request};
use text_editor_window::{Editor, Key, Screen};

use crate::motion::{FRAME, GLIDE};
use crate::options::Options;
use crate::page::{FONT, Input};
use crate::{App, FONTS, Message};
use timed::{Kind, Timed, clock};

/// The limit at the 99th percentile, in milliseconds.
const LIMIT: f64 = 8.0;
/// The first key ends a glide, but it can come while a frame is drawn, and then it waits for two.
const LIMIT_IN_GLIDE: f64 = 16.0;
/// WSL can take a while to start.
const SECONDS_TO_OPEN: u64 = 60;
const KEYS: u64 = 300;
const SCROLLS: u64 = 200;
const TEXT: &str = "let value = first.checked_add(second);\n";
const KEYS_IN_LIST: u64 = 300;
const NAME: &str = "checked_add";
const ENTRIES: usize = 200;
const KEYS_IN_GLIDE: u64 = 200;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Looks whether the file is open.
    Look,
    /// Goes to the middle of the file, and answers no to a question.
    Start,
    Type(char),
    Scroll,
    /// Types a letter, which counts if a list is open.
    TypeInList(char),
    /// Starts a glide. The next letter comes before its end, and counts only then.
    Glide(isize),
    TypeInGlide(char),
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
    let line = |name, kind, sent| {
        let times = clock.times.iter().filter(|(other, _)| *other == kind);
        line(name, &times.map(|(_, time)| *time).collect::<Vec<_>>(), sent)
    };
    let scroll = line("scroll", Kind::Scroll, SCROLLS);
    let keys = [
        line("key", Kind::Key, KEYS) <= LIMIT,
        line("key in a list", Kind::KeyInList, KEYS_IN_LIST) <= LIMIT,
        line("key in a glide", Kind::KeyInGlide, KEYS_IN_GLIDE) <= LIMIT_IN_GLIDE,
    ];
    if scroll.is_finite() && keys == [true; 3] { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Makes up names for the letters before the cursor. Each letter of [`NAME`] leaves fewer of them.
pub fn answer(request: &Request, editor: &Editor) -> Option<Reply> {
    let Call::Complete { position, .. } = request.call else { return None };
    let text = editor.document().text();
    let line = text.slice(text.line_start(text.place(position).line)..position);
    let is_part = |letter: &char| letter.is_alphanumeric() || *letter == '_';
    let start = position - line.chars().rev().take_while(is_part).count();
    let entry = |number| {
        let label = format!("{}{number}", &NAME[..=number % NAME.len()]);
        Entry {
            detail: "fn(self, usize) -> Option<usize>".into(),
            filter: label.clone(),
            range: start..position,
            text: label.clone(),
            stops: Vec::new(),
            label,
        }
    };
    let entries = (0..ENTRIES).map(entry).collect();
    Some(Reply { id: request.id, result: Ok(Answer::Entries { list: request.id, entries }) })
}

/// Prints the times of one kind and returns the 99th percentile, or no limit when less than half of
/// what was sent has a time.
fn line(name: &str, times: &[Duration], sent: u64) -> f64 {
    let mut times: Vec<f64> = times.iter().map(|time| time.as_secs_f64() * 1000.0).collect();
    times.sort_by(f64::total_cmp);
    let at = |percent: usize| {
        let place = (times.len() * percent).div_ceil(100).saturating_sub(1);
        times.get(place).copied().unwrap_or(f64::INFINITY)
    };
    let (half, most, all) = (at(50), at(99), at(100));
    println!("{name}: {} times, p50 {half:.2} ms, p99 {most:.2} ms, max {all:.2} ms", times.len());
    if u64::try_from(2 * times.len()).is_ok_and(|twice| twice >= sent) {
        return most;
    }
    println!("{name}: too few times for {sent} of them");
    f64::INFINITY
}

/// Whether the text moves from one screen to the next.
fn glides(old: &Screen, new: &Screen) -> bool {
    let top = |screen: &Screen| screen.rows.first().map(|row| row.line);
    new.moves.text.is_some() && top(old) != top(new)
}

/// Whether a glide that began this long ago still moves. It can be a frame ahead.
fn is_on_the_way(passed: Duration) -> bool {
    passed + FRAME < GLIDE
}

fn steps() -> UnboundedReceiver<Event> {
    let (sender, receiver) = unbounded();
    thread::spawn(move || {
        let step = |wait, step| {
            thread::sleep(Duration::from_millis(wait));
            let _ = sender.unbounded_send(Event::Step(step, Instant::now()));
        };
        for _ in 0..SECONDS_TO_OPEN {
            step(1000, Step::Look);
            if clock().is_open {
                break;
            }
        }
        if !clock().is_open {
            eprintln!("no file is open");
            step(0, Step::End);
            return;
        }
        // The colors and errors of the file come in the meantime.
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
        thread::sleep(Duration::from_millis(500));
        for (n, character) in (0..KEYS_IN_LIST).zip(format!(".{NAME};\n").chars().cycle()) {
            step(23 + n * 17 % 47, Step::TypeInList(character));
        }
        for (n, character) in (0..KEYS_IN_GLIDE).zip(TEXT.chars().cycle()) {
            step(200, Step::Glide(if n % 2 == 0 { 20 } else { -20 }));
            step(16 + n * 17 % 47, Step::TypeInGlide(character));
        }
        step(500, Step::End);
    });
    receiver
}

fn update(app: &mut App, event: Event) -> Task<Event> {
    let input = match event {
        Event::App(message) => return app.update(message).map(Event::App),
        Event::Step(Step::End, _) => return iced::exit(),
        Event::Step(Step::Look, _) => {
            clock().is_open = !app.editor.name().is_empty();
            return Task::none();
        }
        Event::Step(Step::Start, _) => {
            app.editor.set_motion(true);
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
            clock().waiting.push((Kind::Key, start));
            typed(character)
        }
        Event::Step(Step::TypeInList(character), start) => {
            if app.screen.list.is_some() {
                clock().waiting.push((Kind::KeyInList, start));
            }
            typed(character)
        }
        Event::Step(Step::Glide(lines), _) => {
            let old = app.screen.clone();
            let task = app.update(Message::Input(Input::Wheel(lines))).map(Event::App);
            clock().glide = glides(&old, &app.screen).then(Instant::now);
            return task;
        }
        Event::Step(Step::TypeInGlide(character), start) => {
            let mut clock = clock();
            let glides = app.screen.moves.text.is_some();
            if glides && clock.glide.is_some_and(|glide| is_on_the_way(glide.elapsed())) {
                clock.waiting.push((Kind::KeyInGlide, start));
            }
            typed(character)
        }
        Event::Step(Step::Scroll, start) => {
            clock().waiting.push((Kind::Scroll, start));
            Input::Wheel(3)
        }
    };
    app.update(Message::Input(input)).map(Event::App)
}

fn has_colors(screen: &Screen) -> bool {
    screen.rows.iter().flat_map(|row| &row.parts).any(|part| part.kind.is_some())
}

fn typed(character: char) -> Input {
    match character {
        '\n' => Input::Key("RET".parse().unwrap_or(Key::character(' '))),
        _ => Input::Key(Key::character(character)),
    }
}

fn view(app: &App) -> Element<'_, Event, Theme, Timed> {
    app.view().map(Event::App)
}

#[cfg(test)]
mod tests {
    use text_editor_window::{Kind, Moves, Row};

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

    #[test]
    fn a_kind_with_too_few_times_fails() {
        let times = |count| vec![Duration::from_millis(2); count];
        assert!(line("key", &times(150), 300) <= LIMIT);
        assert!(line("key", &times(149), 300) > LIMIT);
        assert!(line("key", &[], 300) > LIMIT);
    }

    #[test]
    fn only_a_text_that_moves_glides() {
        let at = |line, text| {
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
        };
        assert!(glides(&at(1, None), &at(21, Some(1))));
        assert!(!glides(&at(1, None), &at(1, Some(1))));
        assert!(!glides(&at(1, None), &at(21, None)));
    }

    #[test]
    fn a_glide_that_has_arrived_does_not_count() {
        assert!(is_on_the_way(Duration::from_millis(60)));
        assert!(!is_on_the_way(GLIDE));
    }
}
