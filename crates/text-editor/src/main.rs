//! The `text-editor` executable, which draws the window and connects it to a host process.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alarm;
mod browser;
mod desktop;
#[cfg(test)]
mod git_view;
mod keyboard;
mod motion;
mod options;
mod page;
#[cfg(test)]
mod slice;
#[cfg(feature = "speed")]
mod speed;
#[cfg(test)]
mod views;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::{UnboundedSender, unbounded};
use iced::system;
use iced::theme::Mode;
use iced::{Element, Event, Subscription, Task, Theme, clipboard, event, theme, window};
use text_editor_window::{
    Active, Command, Connection, Editor, Effect, Here, Journal, JournalNews, News, PluginNews,
    Plugins, Recent, Screen, Settings, data_folder, settings_folder,
};

use alarm::Alarms;
use browser::Pages;
use desktop::Setting;
use options::{Options, USAGE};
use page::{Draw, FONT, Input, Look, Page};

/// The application ID of the window. The desktop uses it to find the launcher and the icon, whose
/// files have the same name.
#[cfg(target_os = "linux")]
const ID: &str = "io.github.collide2954.TextEditor";

/// The pixels of the icon of the window. The title bar and the taskbar do not use the one of the
/// program.
#[cfg(windows)]
const ICON: (&[u8], u32) = (include_bytes!("../windows/icon-64.rgba"), 64);

/// Maximum time that a save waits for the formatter.
const LIMIT: Duration = Duration::from_millis(2500);
/// Delay before the minibuffer shows the type of the name at the cursor.
const REST: Duration = Duration::from_millis(300);

const FONTS: [&[u8]; 4] = [
    include_bytes!("../fonts/AdwaitaMono-Regular.ttf"),
    include_bytes!("../fonts/AdwaitaMono-Bold.ttf"),
    include_bytes!("../fonts/Icons.ttf"),
    include_bytes!("../fonts/NotoEmoji-Regular.ttf"),
];

fn main() -> ExitCode {
    let options = match Options::read(env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let (data, settings) = match (data_folder(), settings_folder()) {
        (Ok(data), Ok(settings)) => (data, Settings::new(&settings)),
        (Err(error), _) | (_, Err(error)) => {
            eprintln!("Could not find the home folder: {error}");
            return ExitCode::FAILURE;
        }
    };
    #[cfg(feature = "speed")]
    return speed::run(options, data, settings);
    #[cfg(not(feature = "speed"))]
    start(options, data, settings)
}

#[cfg_attr(feature = "speed", expect(dead_code, reason = "the speed test has its own entry point"))]
fn start(options: Options, data: PathBuf, own: Settings) -> ExitCode {
    let settings = iced::Settings { vsync: false, default_font: FONT, ..iced::Settings::default() };
    let window = window::Settings {
        exit_on_close_request: false,
        #[cfg(windows)]
        icon: window::icon::from_rgba(ICON.0.to_vec(), ICON.1, ICON.1).ok(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: ID.into(),
            ..Default::default()
        },
        ..window::Settings::default()
    };
    let application = iced::application(
        move || App::new(&options, &data, &own),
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
    Journal(JournalNews),
    Plugins(PluginNews),
    Limit(u64),
    Rested(Here),
    Pasted(Option<String>),
    /// The reason why a page did not open in the browser.
    NotBrowsed(String),
    /// The position of a middle click, as in [`Input::ClickMiddle`], and the primary selection to
    /// paste there.
    PastedAt(Option<(usize, usize)>, Option<String>),
    Desktop(Setting),
    Opened(window::Id),
    /// The scale factor of the window.
    Scale(f32),
    CloseRequested,
    Focused,
    Unfocused,
}

/// Opens a page in the browser, by its URL or its path.
fn browse(page: String) -> Task<Message> {
    Task::future(browser::open(page)).then(|reason| {
        let reason = reason.ok().flatten().map(Message::NotBrowsed);
        reason.map_or_else(Task::none, Task::done)
    })
}

/// Starts a host. The journal answers before the window gets the content of a file.
fn connect(options: &Options, journal: &Journal, sender: &UnboundedSender<Message>) -> Connection {
    let (host, reader, sender) = (options.clone(), journal.reader(), sender.clone());
    Connection::start(
        move || host.host_command(),
        move |news| {
            let before = reader.before(&news).map(Message::Journal);
            for message in before.into_iter().chain([Message::News(news)]) {
                let _ = sender.unbounded_send(message);
            }
        },
    )
}

struct App {
    editor: Editor,
    connection: Connection,
    /// The start of the host.
    started: Instant,
    options: Options,
    /// The channel for the messages of each host.
    news: UnboundedSender<Message>,
    journal: Journal,
    plugins: Plugins,
    recent: Recent,
    alarms: Alarms<Message>,
    resting: Option<Here>,
    screen: Screen,
    /// The rows and cells of the text area, or `None` until the window has its size.
    size: Option<(usize, usize)>,
    mode: Mode,
    look: Look,
    scale: f32,
    pages: Pages,
}

impl App {
    fn new(options: &Options, data: &Path, settings: &Settings) -> (Self, Task<Message>) {
        let (sender, news) = unbounded();
        let own = sender.clone();
        let journal = Journal::start(data, move |news| {
            let _ = own.unbounded_send(Message::Journal(news));
        });
        let connection = connect(options, &journal, &sender);
        let hosts = sender;
        let (sender, plugin_news) = unbounded();
        let file = options.plugin.as_deref();
        let (plugins, active) = Plugins::start(data, settings.clone(), file, move |news| {
            let _ = sender.unbounded_send(news);
        });
        let Active { plugins: active, theme, mode_line, keys } = active;
        let (recent, commands) = Recent::start(data);
        let (sender, alarms) = unbounded();
        let desktop = sender.clone();
        desktop::watch(move |setting| {
            let _ = desktop.unbounded_send(Message::Desktop(setting));
        });
        let mode = desktop::first_mode();
        let mut app = Self {
            editor: Editor::default(),
            connection,
            started: Instant::now(),
            options: options.clone(),
            news: hosts,
            journal,
            plugins,
            recent,
            alarms: Alarms::start(move |message| {
                let _ = sender.unbounded_send(message);
            }),
            resting: None,
            screen: Screen::default(),
            size: None,
            mode,
            look: Look::new(theme.as_ref(), mode_line.as_ref(), mode),
            scale: 1.0,
            pages: Pages::default(),
        };
        app.editor.set_formats(!options.no_format);
        app.editor.set_theme(theme);
        app.editor.set_mode_line(mode_line);
        app.editor.set_key_table(keys);
        app.editor.set_recent(&commands);
        // The host receives the plugins before it opens a file, so that highlighting starts at
        // once.
        let mut effects = app.editor.set_plugins(active);
        // Without a path, the window shows `*scratch*`.
        if let Some(path) = &options.path {
            effects.extend(app.editor.open(path));
        }
        let tasks = [
            app.perform(effects),
            Task::stream(news),
            Task::run(plugin_news, Message::Plugins),
            Task::stream(alarms),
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

    #[expect(clippy::unused_self, reason = "iced requires this signature")]
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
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

    /// Returns the theme of the title bar on Linux, because the application draws the title bar
    /// itself on GNOME. Windows draws its own title bar, and does not report a change of the mode
    /// to a window with an explicit theme.
    fn theme(&self) -> Option<Theme> {
        let theme = if self.look.grays.is_light() { Theme::Light } else { Theme::Dark };
        cfg!(target_os = "linux").then_some(theme)
    }

    const fn style(&self, _: &Theme) -> theme::Style {
        theme::Style { background_color: self.look.grays.window, text_color: self.look.grays.text }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let mut effects = Vec::new();
        match message {
            Message::Input(Input::Key(key)) => effects = self.editor.press(key),
            Message::Input(Input::Click { row, cell, extend }) => {
                effects = self.editor.click(row, cell, extend);
            }
            Message::Input(Input::ClickButton(row)) => effects = self.editor.click_button(row),
            Message::Input(Input::Release) => effects = self.editor.release(),
            Message::Input(Input::ClickMiddle(place)) => {
                return clipboard::read_primary().map(move |text| Message::PastedAt(place, text));
            }
            Message::Input(Input::In(pane, input)) => {
                if self.editor.enter_file(pane) {
                    return self.update(Message::Input(*input));
                }
            }
            Message::Input(Input::MoveBorder { split, second, of }) => {
                effects = self.editor.move_border(split, second, of);
            }
            Message::Input(Input::Wheel(lines)) => self.editor.scroll(lines),
            Message::Input(Input::WheelIn(pane, lines)) => self.editor.scroll_file(pane, lines),
            Message::Input(Input::WheelInPane(lines)) => {
                effects = self.editor.scroll_pane(lines);
            }
            Message::Input(Input::ClickList(row)) => effects = self.editor.click_list(row),
            Message::Input(Input::ClickMode) => effects = self.editor.click_mode(),
            Message::Input(Input::ClickPane(place)) => effects = self.editor.click_pane(place),
            Message::Input(Input::SelectInPane { row, cell }) => {
                self.editor.select_in_pane(row, cell);
            }
            Message::Input(Input::Size { rows, cells, width, seam }) => {
                self.size = Some((rows, cells));
                self.editor.set_seam(seam);
                effects = self.editor.set_size(rows, width);
            }
            Message::News(News::Reply(reply)) => effects = self.editor.receive(reply),
            Message::News(News::Event(event)) => effects = self.editor.hear(event),
            Message::News(News::Closed(reason)) => {
                effects = self.editor.disconnect(&reason, self.started.elapsed());
            }
            Message::Journal(news) => effects = self.editor.hear_journal(news),
            Message::Plugins(news) => effects = self.editor.hear_plugins(news),
            Message::Limit(call) => effects = self.editor.give_up(call),
            Message::Rested(here) => effects = self.editor.describe(here),
            Message::Pasted(Some(text)) => effects = self.editor.paste(&text),
            Message::Pasted(None) => effects = self.editor.paste_nothing(),
            Message::NotBrowsed(reason) => self.editor.report(reason),
            Message::PastedAt(place, text) => {
                effects = text.map_or_default(|text| self.editor.paste_at(place, &text));
            }
            Message::Desktop(Setting::Mode(mode)) => self.mode = desktop::known(mode),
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
        // The journal comes first, because the last effect can quit.
        let mut all = self.editor.journal();
        all.append(&mut effects);
        let task = self.perform(all);
        let resting = self.editor.resting();
        if resting != self.resting {
            self.resting = resting;
            if let Some(here) = resting {
                self.alarms.set(REST, Message::Rested(here));
            }
        }
        self.look = Look::new(self.editor.theme(), self.editor.mode_line(), self.mode);
        // A smaller size than the real one would scroll the first lines of a listing out of view.
        let Some((rows, cells)) = self.size else { return task };
        self.screen = self.editor.screen(rows, cells);
        let effects = self.editor.after_screen();
        Task::batch([task, self.perform(effects)])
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
            Effect::StartHost => {
                self.connection = connect(&self.options, &self.journal, &self.news);
                self.started = Instant::now();
                Task::none()
            }
            Effect::Plugins(job) => {
                self.plugins.send(job);
                Task::none()
            }
            Effect::Remember(command) => {
                self.recent.add(command);
                Task::none()
            }
            Effect::Journal(job) => {
                self.journal.send(job);
                Task::none()
            }
            Effect::Copy(text) => clipboard::write(text),
            Effect::Paste => clipboard::read().map(Message::Pasted),
            Effect::OfferSelection(text) => clipboard::write_primary(text),
            Effect::Browse(path) => browse(path),
            Effect::OpenPage(format, content) => match self.pages.store(format, &content) {
                Ok(path) => browse(path),
                Err(error) => {
                    let reason = format!("Could not store the page for the browser: {error}");
                    Task::done(Message::NotBrowsed(reason))
                }
            },
            Effect::Quit => {
                self.pages = Pages::default();
                self.journal.finish();
                iced::exit()
            }
            Effect::Limit(call) => {
                self.alarms.set(LIMIT, Message::Limit(call));
                Task::none()
            }
        }))
    }

    fn view<Renderer>(&self) -> Element<'_, Message, Theme, Renderer>
    where
        Renderer: Draw + 'static,
    {
        Element::from(Page::new(&self.screen, &self.look, self.scale)).map(Message::Input)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_icon_has_the_right_number_of_pixels() {
        assert!(window::icon::from_rgba(ICON.0.to_vec(), ICON.1, ICON.1).is_ok());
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
