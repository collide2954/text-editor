//! The program that the user starts. It draws the window and connects it to a host.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarm;
#[cfg(test)]
mod chats;
mod desktop;
mod keyboard;
mod motion;
mod options;
mod page;
#[cfg(test)]
mod slice;
#[cfg(feature = "speed")]
mod speed;

use std::env;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::time::Duration;

use iced::advanced::text;
use iced::futures::channel::mpsc::{UnboundedSender, unbounded};
#[cfg(windows)]
use iced::system;
use iced::theme::Mode;
use iced::{Element, Event, Font, Subscription, Task, Theme, clipboard, event, theme, window};
use text_editor_window::{
    Command, Connection, Editor, Effect, Here, News, PluginNews, Plugins, Recent, Screen,
    TelegramJob, TelegramNews, TelegramProgram, data_folder,
};

use alarm::Alarms;
use desktop::Setting;
use options::{Options, USAGE};
use page::{DARK, FONT, Grays, Input, LIGHT, Page};

/// The name of the launcher and of the icon, by which a desktop finds them for the window.
#[cfg(target_os = "linux")]
const ID: &str = "io.github.collide2954.TextEditor";

/// How long a save waits for the usual form of a file.
const LIMIT: Duration = Duration::from_millis(2500);
/// How long the cursor rests on a name before its type shows.
const REST: Duration = Duration::from_millis(300);

const FONTS: [&[u8]; 2] = [
    include_bytes!("../fonts/AdwaitaMono-Regular.ttf"),
    include_bytes!("../fonts/AdwaitaMono-Bold.ttf"),
];

fn main() -> ExitCode {
    let options = match Options::read(env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let data = match data_folder() {
        Ok(data) => data,
        Err(error) => {
            eprintln!("There is no folder for the plugins: {error}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(feature = "speed")]
    return speed::run(options, data);
    #[cfg(not(feature = "speed"))]
    start(options, data)
}

#[cfg_attr(feature = "speed", expect(dead_code, reason = "the speed test has its own start"))]
fn start(options: Options, data: PathBuf) -> ExitCode {
    let settings = iced::Settings { vsync: false, default_font: FONT, ..iced::Settings::default() };
    let window = window::Settings {
        exit_on_close_request: false,
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: ID.into(),
            ..Default::default()
        },
        ..window::Settings::default()
    };
    let application = iced::application(
        move || App::new(&options, &data),
        App::update,
        App::view::<iced::Renderer>,
    )
    .settings(settings)
    .window(window)
    .title(App::title)
    .subscription(App::subscription)
    .theme(App::theme)
    .style(App::style);
    match FONTS.into_iter().fold(application, iced::Application::font).run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Clone, Debug)]
enum Message {
    Input(Input),
    News(News),
    Plugins(PluginNews),
    Telegram(TelegramNews),
    Limit(u64),
    Rested(Here),
    Pasted(Option<String>),
    /// What the mouse has selected in any program, for the place of a middle click.
    PastedAt(Option<(usize, usize)>, Option<String>),
    Desktop(Setting),
    Opened(window::Id),
    /// The pixels of the screen for each pixel of the window.
    Scale(f32),
    CloseRequested,
    Focused,
    Unfocused,
}

struct App {
    editor: Editor,
    connection: Connection,
    plugins: Plugins,
    recent: Recent,
    options: Options,
    telegram: Option<TelegramProgram>,
    /// The way for what the program for Telegram says.
    telegram_news: UnboundedSender<TelegramNews>,
    alarms: Alarms<Message>,
    resting: Option<Here>,
    screen: Screen,
    size: (usize, usize),
    grays: Grays,
    scale: f32,
}

fn grays(mode: Mode) -> Grays {
    if mode == Mode::Light { LIGHT } else { DARK }
}

impl App {
    fn new(options: &Options, data: &Path) -> (Self, Task<Message>) {
        let (sender, news) = unbounded();
        let host = options.clone();
        let connection = Connection::start(
            move || host.host_command(),
            move |news| {
                let _ = sender.unbounded_send(news);
            },
        );
        let (sender, plugin_news) = unbounded();
        let (plugins, active) = Plugins::start(data, options.plugin.as_deref(), move |news| {
            let _ = sender.unbounded_send(news);
        });
        let (recent, commands) = Recent::start(data);
        let (telegram_news, news_of_telegram) = unbounded();
        let (sender, alarms) = unbounded();
        let desktop = sender.clone();
        let mode = desktop::watch(move |setting| {
            let _ = desktop.unbounded_send(Message::Desktop(setting));
        });
        let mut app = Self {
            editor: Editor::default(),
            connection,
            plugins,
            recent,
            options: options.clone(),
            telegram: None,
            telegram_news,
            alarms: Alarms::start(move |message| {
                let _ = sender.unbounded_send(message);
            }),
            resting: None,
            screen: Screen::default(),
            size: (1, 1),
            grays: mode.map_or(DARK, grays),
            scale: 1.0,
        };
        app.editor.set_formats(!options.no_format);
        app.editor.set_recent(&commands);
        if let Ok(program) = options.telegram_program() {
            app.editor.set_telegram_program(program.display().to_string());
        }
        // The host needs the plugins before it opens a file, so that the colors come at once.
        let mut effects = app.editor.set_plugins(active);
        effects.extend(app.editor.open(options.first()));
        let tasks = [
            app.perform(effects),
            Task::run(news, Message::News),
            Task::run(plugin_news, Message::Plugins),
            Task::run(news_of_telegram, Message::Telegram),
            Task::stream(alarms),
            #[cfg(windows)]
            system::theme().map(Setting::Mode).map(Message::Desktop),
        ];
        (app, Task::batch(tasks))
    }

    fn title(&self) -> String {
        match self.editor.name() {
            "" => "Text Editor".into(),
            name => format!("{name} - Text Editor"),
        }
    }

    #[expect(clippy::unused_self, reason = "the toolkit hands over the program")]
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            #[cfg(windows)]
            system::theme_changes().map(Setting::Mode).map(Message::Desktop),
            window::close_requests().map(|_| Message::CloseRequested),
            window::open_events().map(Message::Opened),
            event::listen_with(|event, _, _| match event {
                Event::Window(window::Event::Rescaled(scale)) => Some(Message::Scale(scale)),
                Event::Window(window::Event::Focused) => Some(Message::Focused),
                Event::Window(window::Event::Unfocused) => Some(Message::Unfocused),
                _ => None,
            }),
        ])
    }

    /// The colors of the title bar, which the program draws itself on GNOME. Windows draws its own,
    /// and says nothing about a change of its mode to a program with a theme.
    fn theme(&self) -> Option<Theme> {
        let theme = if self.grays.is_light() { Theme::Light } else { Theme::Dark };
        cfg!(target_os = "linux").then_some(theme)
    }

    const fn style(&self, _: &Theme) -> theme::Style {
        theme::Style { background_color: self.grays.page, text_color: self.grays.text }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let mut effects = Vec::new();
        match message {
            Message::Input(Input::Key(key)) => effects = self.editor.press(key),
            Message::Input(Input::Click { row, cell, extend }) => {
                effects = self.editor.click(row, cell, extend);
            }
            Message::Input(Input::Release) => effects = self.editor.release(),
            Message::Input(Input::ClickMiddle(place)) => {
                return clipboard::read_primary().map(move |text| Message::PastedAt(place, text));
            }
            Message::Input(Input::Wheel(lines)) => self.editor.scroll(lines),
            Message::Input(Input::WheelInPane(lines)) => self.editor.scroll_pane(lines),
            Message::Input(Input::EnterPane) => self.editor.enter_pane(),
            Message::Input(Input::Size { rows, cells, width }) => {
                self.size = (rows, cells);
                effects = self.editor.set_size(rows, width);
            }
            Message::News(News::Reply(reply)) => effects = self.editor.receive(reply),
            Message::News(News::Event(event)) => effects = self.editor.hear(event),
            Message::News(News::Closed(reason)) => self.editor.disconnect(&reason),
            Message::Plugins(news) => effects = self.editor.hear_plugins(news),
            Message::Telegram(TelegramNews::Said(message)) => {
                effects = self.editor.hear_telegram(message);
            }
            Message::Telegram(TelegramNews::Ended(reason)) => {
                self.telegram = None;
                self.editor.lose_telegram(&reason);
            }
            Message::Limit(call) => effects = self.editor.give_up(call),
            Message::Rested(here) => effects = self.editor.describe(here),
            Message::Pasted(text) => {
                effects = text.map_or_default(|text| self.editor.paste(&text));
            }
            Message::PastedAt(place, text) => {
                effects = text.map_or_default(|text| self.editor.paste_at(place, &text));
            }
            Message::Desktop(Setting::Mode(mode)) => self.grays = grays(mode),
            Message::Desktop(Setting::Animations(is_on)) => self.editor.set_motion(is_on),
            Message::Opened(window) => return window::scale_factor(window).map(Message::Scale),
            Message::Scale(scale) => self.scale = scale,
            Message::CloseRequested => effects = self.editor.run(Command::Quit),
            Message::Focused => {
                self.editor.set_focus(true);
                effects = self.editor.look();
            }
            Message::Unfocused => self.editor.set_focus(false),
        }
        let task = self.perform(effects);
        let resting = self.editor.resting();
        if resting != self.resting {
            self.resting = resting;
            if let Some(here) = resting {
                self.alarms.set(REST, Message::Rested(here));
            }
        }
        self.screen = self.editor.screen(self.size.0, self.size.1);
        let effects = self.editor.after_screen();
        Task::batch([task, self.perform(effects)])
    }

    fn start_telegram(&mut self) {
        let news = self.telegram_news.clone();
        let options = self.options.clone();
        self.telegram = Some(TelegramProgram::start(
            move || options.telegram_program().map(process::Command::new),
            move |message| {
                let _ = news.unbounded_send(message);
            },
        ));
    }

    fn perform(&mut self, effects: Vec<Effect>) -> Task<Message> {
        Task::batch(effects.into_iter().map(|effect| match effect {
            Effect::Send(request) => {
                #[cfg(feature = "speed")]
                if let Some(reply) = speed::answer(&request, &self.editor) {
                    return Task::done(Message::News(News::Reply(reply)));
                }
                self.connection.send(request);
                Task::none()
            }
            Effect::Plugins(job) => {
                self.plugins.send(job);
                Task::none()
            }
            Effect::Telegram(TelegramJob::Start) => {
                self.start_telegram();
                Task::none()
            }
            Effect::Telegram(TelegramJob::Send(request)) => {
                if let Some(telegram) = &self.telegram {
                    telegram.send(request);
                }
                Task::none()
            }
            Effect::Remember(command) => {
                self.recent.add(command);
                Task::none()
            }
            Effect::Copy(text) => clipboard::write(text),
            Effect::Paste => clipboard::read().map(Message::Pasted),
            Effect::OfferSelection(text) => clipboard::write_primary(text),
            Effect::Quit => iced::exit(),
            Effect::Limit(call) => {
                self.alarms.set(LIMIT, Message::Limit(call));
                Task::none()
            }
        }))
    }

    fn view<Renderer>(&self) -> Element<'_, Message, Theme, Renderer>
    where
        Renderer: text::Renderer<Font = Font> + 'static,
    {
        Element::from(Page::new(&self.screen, self.grays, self.scale)).map(Message::Input)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_launcher_and_the_icon_belong_to_the_window() {
        let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("linux/share");
        let launcher = share.join(format!("applications/{ID}.desktop"));
        let launcher = fs::read_to_string(launcher).unwrap();
        assert!(launcher.lines().any(|line| line == format!("Icon={ID}")));
        assert!(share.join(format!("icons/hicolor/scalable/apps/{ID}.svg")).is_file());
    }
}
