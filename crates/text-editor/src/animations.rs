use std::thread;

/// Tells whether the system setting allows animations, and tells it again after each change. The
/// question can take a while, so it has a thread of its own.
pub fn watch(tell: impl Fn(bool) + Send + 'static) {
    thread::spawn(move || {
        #[cfg(windows)]
        let _ = follow(tell);
        #[cfg(not(windows))]
        tell(true);
    });
}

#[cfg(windows)]
fn follow(tell: impl Fn(bool) + Send + 'static) -> windows::core::Result<()> {
    use windows::Foundation::TypedEventHandler;
    use windows::UI::ViewManagement::UISettings;

    let settings = UISettings::new()?;
    tell(settings.AnimationsEnabled()?);
    settings.AnimationsEnabledChanged(&TypedEventHandler::new(
        move |settings: windows::core::Ref<'_, UISettings>, _| {
            tell(settings.ok()?.AnimationsEnabled()?);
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
        watch(move |is_on| sender.send(is_on).unwrap());
        let is_on = told.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(is_on || cfg!(windows));
    }
}
