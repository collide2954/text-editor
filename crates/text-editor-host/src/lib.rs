//! The program beside the files.

mod files;

use std::io::{self, Read, Write};

use text_editor_protocol::{Answer, Call, Problem, Reply, Request, VERSION, read, write};

pub use files::Files;

/// Answers the calls of one window until its connection ends.
pub fn serve(reader: &mut impl Read, writer: &mut impl Write) -> io::Result<()> {
    let mut files = Files::default();
    let mut greeted = false;
    while let Some(Request { id, call }) = read(reader)? {
        let result = match call {
            Call::Hello { version: VERSION } => {
                greeted = true;
                Ok(Answer::Hello { version: VERSION })
            }
            Call::Hello { .. } => Err(Problem::Version { host: VERSION }),
            _ if !greeted => Err(Problem::NoHello),
            Call::Open { path } => files.open(&path),
            Call::Edit { file, change } => files.edit(file, &change),
            Call::Save { file, overwrite } => files.save(file, overwrite),
            Call::Close { file } => files.close(file),
        };
        write(writer, &Reply { id, result })?;
    }
    Ok(())
}
