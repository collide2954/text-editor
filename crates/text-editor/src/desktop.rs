#[cfg(not(windows))]
use std::sync::mpsc;
use std::thread;
#[cfg(not(windows))]
use std::time::Duration;

use iced::theme::Mode;

/// What the settings of the desktop say about the look of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Mode(Mode),
    /// Whether things may move.
    Animations(bool),
}

/// How long the start waits for the mode.
#[cfg(not(windows))]
const PATIENCE: Duration = Duration::from_millis(200);

/// Tells the settings of the desktop, and tells them again after each change, from a thread of its
/// own. Returns the mode if it comes soon, so that the first picture has the right colors.
#[cfg(not(windows))]
pub fn watch(tell: impl Fn(Setting) + Send + 'static) -> Option<Mode> {
    let (sender, first) = mpsc::channel();
    thread::spawn(move || {
        follow(|setting| {
            let _ = sender.send(setting);
            tell(setting);
        });
    });
    match first.recv_timeout(PATIENCE) {
        Ok(Setting::Mode(mode)) => Some(mode),
        _ => None,
    }
}

#[cfg(windows)]
pub fn watch(tell: impl Fn(Setting) + Send + 'static) -> Option<Mode> {
    thread::spawn(move || {
        let _ = follow(tell);
    });
    None
}

/// The toolkit tells the mode on Windows. On Linux it reports none for each new window, which is
/// also what it says for the light style of GNOME.
#[cfg(not(windows))]
fn follow(tell: impl Fn(Setting)) {
    use iced::futures::executor::block_on_stream;
    use mundy::{Interest, Preferences};

    let interest = Interest::ColorScheme | Interest::ReducedMotion;
    for wishes in block_on_stream(Preferences::stream(interest)) {
        let mode = if wishes.color_scheme.is_dark() { Mode::Dark } else { Mode::Light };
        tell(Setting::Mode(mode));
        tell(Setting::Animations(!wishes.reduced_motion.is_reduce()));
    }
}

#[cfg(windows)]
fn follow(tell: impl Fn(Setting) + Send + 'static) -> windows::core::Result<()> {
    use windows::Foundation::TypedEventHandler;
    use windows::UI::ViewManagement::UISettings;

    let settings = UISettings::new()?;
    tell(Setting::Animations(settings.AnimationsEnabled()?));
    settings.AnimationsEnabledChanged(&TypedEventHandler::new(
        move |settings: windows::core::Ref<'_, UISettings>, _| {
            tell(Setting::Animations(settings.ok()?.AnimationsEnabled()?));
            Ok(())
        },
    ))?;
    // The changes arrive only as long as the settings are there.
    loop {
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_system_answers() {
        let (sender, told) = channel();
        let mode = watch(move |setting| sender.send(setting).unwrap());
        let next = || told.recv_timeout(Duration::from_secs(20)).unwrap();
        if cfg!(not(windows)) {
            let Setting::Mode(told) = next() else { panic!("the mode does not come first") };
            assert!(mode.is_none_or(|mode| mode == told) && told != Mode::None);
        }
        assert!(matches!(next(), Setting::Animations(_)));
    }
}
