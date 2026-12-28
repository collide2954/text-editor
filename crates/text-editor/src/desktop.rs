use std::thread;
#[cfg(not(windows))]
use std::time::Duration;

use iced::theme::Mode;

/// A desktop setting for the appearance of windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Mode(Mode),
    Animations(bool),
}

/// Maximum time that the start of the editor waits for the mode.
#[cfg(not(windows))]
const PATIENCE: Duration = Duration::from_millis(200);

/// Returns the mode for the first frame. iced only answers after it has drawn that frame, so the
/// window would start in the wrong colors.
#[cfg(not(windows))]
pub fn first_mode() -> Mode {
    use mundy::{ColorScheme, Interest, Preferences};

    match Preferences::once_blocking(Interest::ColorScheme, PATIENCE) {
        Some(wishes) if wishes.color_scheme != ColorScheme::Dark => Mode::Light,
        _ => Mode::Dark,
    }
}

#[cfg(windows)]
pub const fn first_mode() -> Mode {
    Mode::Dark
}

/// Returns the mode to show for the one of the desktop. The light style of GNOME is no preference.
pub const fn known(mode: Mode) -> Mode {
    match mode {
        Mode::None if cfg!(not(windows)) => Mode::Light,
        mode => mode,
    }
}

/// Reports whether animations are on, now and after each change, from a separate thread.
pub fn watch(tell: impl Fn(Setting) + Send + 'static) {
    thread::spawn(move || follow(tell));
}

#[cfg(not(windows))]
fn follow(tell: impl Fn(Setting)) {
    use iced::futures::executor::block_on_stream;
    use mundy::{Interest, Preferences};

    for wishes in block_on_stream(Preferences::stream(Interest::ReducedMotion)) {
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
    // `UISettings` reports changes only until it is dropped, so this function never returns.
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
        watch(move |setting| sender.send(setting).unwrap());
        let told = told.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(told, Setting::Animations(_)));
        assert_ne!(first_mode(), Mode::None);
    }

    #[test]
    fn a_desktop_without_a_preference_is_light_on_linux() {
        assert_eq!(known(Mode::None) == Mode::Light, cfg!(not(windows)));
        assert_eq!([Mode::Light, Mode::Dark].map(known), [Mode::Light, Mode::Dark]);
    }
}
