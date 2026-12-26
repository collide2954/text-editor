//! The local socket between the hosts of the windows and the background host.

use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{Listener, ListenerOptions, Stream};
use serde::{Deserialize, Serialize};
use text_editor_plugin::INTERFACE;
use text_editor_protocol::{VERSION, read, write};

/// The timeout for the start of the background host.
const START: Duration = Duration::from_secs(10);
/// The timeout for the reply to `Hello`.
const HELLO: Duration = Duration::from_secs(5);
/// The time in which a check of the lock by another process can delay the lock.
const LOCK: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(20);

/// A message to the background host. The first two variants do not change, because the versions of
/// the two programs can differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToBackground {
    Hello {
        version: String,
    },
    /// Ends the background host and all plugins.
    Quit,
    /// Connects a plugin to this window. `hash` is the SHA-256 of its stored package, and `holder` the
    /// name under which its approvals are stored.
    Attach {
        plugin: String,
        hash: [u8; 32],
        holder: String,
        zone: String,
        width: u16,
    },
    /// A message of the plugin interface.
    Message {
        plugin: String,
        body: Vec<u8>,
    },
    /// Answers a question of a plugin with a file or a folder.
    Select {
        plugin: String,
        question: u32,
        path: String,
        is_folder: bool,
    },
    Stop {
        plugin: String,
    },
    /// Closes the connection of this window.
    Close,
}

/// A message from the background host. The first variant stays the first one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromBackground {
    Hello {
        version: String,
        /// The plugins that are running without a window.
        waiting: Vec<String>,
    },
    /// A message of the plugin interface.
    Message {
        plugin: String,
        body: Vec<u8>,
    },
    Ended {
        plugin: String,
        reason: String,
    },
}

/// Returns the version of this program, of its protocol and of the plugin interface.
pub fn version() -> String {
    format!("{} {VERSION} {INTERFACE}", env!("CARGO_PKG_VERSION"))
}

/// A connection to the background host.
#[derive(Debug)]
pub struct Link {
    /// The plugins that are running without a window.
    pub waiting: Vec<String>,
    pub stream: Stream,
}

/// The folder with the socket and the lock of the background host. Only the user can open it.
#[derive(Clone, Debug)]
pub struct Place {
    folder: PathBuf,
}

impl Place {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("background") }
    }

    pub fn create(&self) -> io::Result<()> {
        let mut folder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            folder.mode(0o700);
        }
        folder.recursive(true).create(&self.folder)
    }

    /// Locks the folder for the background host. Returns `None` if there is already one.
    pub fn lock(&self) -> io::Result<Option<File>> {
        let path = self.folder.join("lock");
        let file = File::options().create(true).truncate(false).write(true).open(path)?;
        let end = Instant::now() + LOCK;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::WouldBlock) if Instant::now() < end => thread::sleep(PAUSE),
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
    }

    /// Whether a background host is running.
    pub fn is_running(&self) -> bool {
        let file = File::open(self.folder.join("lock"));
        file.is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
    }

    #[cfg(unix)]
    pub fn listen(&self) -> io::Result<Listener> {
        use interprocess::local_socket::GenericFilePath;

        let path = self.folder.join("socket");
        // The lock shows that no other process uses this file.
        if let Err(error) = fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error);
        }
        ListenerOptions::new().name(path.to_fs_name::<GenericFilePath>()?).create_sync()
    }

    #[cfg(unix)]
    fn open(&self) -> io::Result<Stream> {
        use interprocess::local_socket::GenericFilePath;

        Stream::connect(self.folder.join("socket").to_fs_name::<GenericFilePath>()?)
    }

    /// Creates a pipe. All users can see the names of the pipes, so each one has a new name, and only
    /// this user can read the file with the name.
    #[cfg(windows)]
    pub fn listen(&self) -> io::Result<Listener> {
        use std::hash::{BuildHasher, RandomState};

        use interprocess::local_socket::GenericNamespaced;

        let random = || RandomState::new().hash_one(std::process::id());
        let name = format!("text-editor-{:016x}{:016x}", random(), random());
        let listener = name.as_str().to_ns_name::<GenericNamespaced>()?;
        let listener = ListenerOptions::new().name(listener).create_sync()?;
        fs::write(self.folder.join("pipe"), name)?;
        Ok(listener)
    }

    #[cfg(windows)]
    fn open(&self) -> io::Result<Stream> {
        use interprocess::local_socket::GenericNamespaced;

        let name = fs::read_to_string(self.folder.join("pipe"))?;
        Stream::connect(name.to_ns_name::<GenericNamespaced>()?)
    }

    /// Connects to the background host that is running. One with another version ends.
    pub fn connect(&self) -> io::Result<Link> {
        let stream = self.open()?;
        // A pipe on Windows does not support this.
        let _ = stream.set_recv_timeout(Some(HELLO));
        write(&mut &stream, &ToBackground::Hello { version: version() })?;
        match read(&mut &stream) {
            Ok(Some(FromBackground::Hello { version: other, waiting })) if other == version() => {
                let _ = stream.set_recv_timeout(None);
                Ok(Link { waiting, stream })
            }
            Ok(None) => Err(ErrorKind::UnexpectedEof.into()),
            Err(error) if error.kind() != ErrorKind::InvalidData => Err(error),
            _ => {
                write(&mut &stream, &ToBackground::Quit)?;
                while let Ok(Some(_)) = read::<FromBackground>(&mut &stream) {}
                Err(ErrorKind::ConnectionReset.into())
            }
        }
    }

    /// Connects to the background host, and starts it if it is not running. `host` is the path of
    /// this program.
    pub fn connect_or_start(&self, host: &Path) -> io::Result<Link> {
        self.create()?;
        let end = Instant::now() + START;
        let mut started: Option<Child> = None;
        loop {
            if self.is_running() {
                if let Ok(link) = self.connect() {
                    if let Some(mut started) = started {
                        // Without this, the ended process stays in the process table on Unix.
                        thread::spawn(move || started.wait());
                    }
                    return Ok(link);
                }
            } else if let Some(process) = &mut started {
                if let Some(status) = process.try_wait()? {
                    if !status.success() {
                        return Err(io::Error::other(self.log()));
                    }
                    started = None;
                }
            } else {
                started = Some(self.start(host)?);
            }
            if Instant::now() > end {
                return Err(io::Error::new(ErrorKind::TimedOut, "it did not respond"));
            }
            thread::sleep(PAUSE);
        }
    }

    fn start(&self, host: &Path) -> io::Result<Child> {
        let folder = std::path::absolute(&self.folder)?;
        let data = folder.parent().unwrap_or(&folder);
        let log = File::create(folder.join("log"))?;
        let mut command = Command::new(host);
        command.arg("background").env("TEXT_EDITOR_DATA", data).current_dir(&folder);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        }
        command.spawn()
    }

    fn log(&self) -> String {
        let text = fs::read_to_string(self.folder.join("log")).unwrap_or_default();
        let line = text.lines().last().unwrap_or("it exited");
        line.trim_start_matches("text-editor-host: ").to_owned()
    }
}
