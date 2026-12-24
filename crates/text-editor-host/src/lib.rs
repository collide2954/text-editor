//! The program beside the files.

mod allowed;
mod files;
mod painter;
mod plugin;
mod plugins;
mod server;

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::channel;
use std::thread;

use text_editor_protocol::{Answer, Call, FromHost, Problem, Reply, Request, VERSION, read, write};

pub use files::Files;
use plugins::Plugins;

/// Answers the calls of one window until its connection ends. The folder is for the data of the
/// host.
pub fn serve(
    data: &Path,
    reader: &mut impl Read,
    writer: &mut (impl Write + Send),
) -> io::Result<()> {
    let (sender, messages) = channel();
    thread::scope(|scope| {
        let writing = scope.spawn(move || {
            messages.into_iter().try_for_each(|message: FromHost| write(writer, &message))
        });
        let tell = sender.clone();
        let mut plugins = Plugins::new(data, move |event| {
            let _ = tell.send(FromHost::Event(event));
        });
        let read = answer(reader, &mut plugins, |reply| {
            sender.send(FromHost::Reply(reply)).map_err(|_| io::ErrorKind::BrokenPipe.into())
        });
        drop((plugins, sender));
        let written = writing.join().unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into()));
        written.and(read)
    })
}

fn answer(
    reader: &mut impl Read,
    plugins: &mut Plugins,
    send: impl Fn(Reply) -> io::Result<()>,
) -> io::Result<()> {
    let mut files = Files::default();
    let mut greeted = false;
    while let Some(Request { id, call }) = read(reader)? {
        let result = match &call {
            Call::Hello { version: VERSION } => {
                greeted = true;
                Ok(Answer::Hello { version: VERSION })
            }
            Call::Hello { .. } => Err(Problem::Version { host: VERSION }),
            _ if !greeted => Err(Problem::NoHello),
            Call::Open { path } => files.open(path),
            Call::Edit { file, change } => files.edit(*file, change),
            Call::Save { file, overwrite } => files.save(*file, *overwrite),
            Call::Close { file } => files.close(*file),
            Call::Allow { plugin } => plugins.allow(plugin),
        };
        let done = result.as_ref().ok().cloned();
        send(Reply { id, result })?;
        if let Some(answer) = done {
            plugins.follow(call, answer);
        }
    }
    Ok(())
}
