#[cfg(not(windows))]
use std::sync::mpsc;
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

/// Reports the desktop settings now and after each change, from a separate thread. Returns the mode
/// if it arrives within [`PATIENCE`], so that the first frame has the right colors.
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

/// Reports the mode and whether animations are on. On Windows, iced reports the mode. On Linux,
/// iced reports [`Mode::None`] for each new window, and also for the light style of GNOME, so the
/// mode is read with `mundy`.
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
        let mode = watch(move |setting| sender.send(setting).unwrap());
        let next = || told.recv_timeout(Duration::from_secs(20)).unwrap();
        if cfg!(not(windows)) {
            let Setting::Mode(told) = next() else { panic!("the mode does not come first") };
            assert!(mode.is_none_or(|mode| mode == told) && told != Mode::None);
        }
        assert!(matches!(next(), Setting::Animations(_)));
    }
}
