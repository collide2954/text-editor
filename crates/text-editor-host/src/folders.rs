//! Folder listings, with the columns of `ls -l`.

use std::fs::{self, DirEntry, FileType, Metadata};
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use text_editor_protocol::{Folder, Item, ItemKind};

/// Reads a folder. It skips entries that are deleted in the meantime.
pub fn read(path: &Path) -> io::Result<Folder> {
    let path = dunce::canonicalize(path)?;
    let people = People::read();
    let entries = fs::read_dir(&path)?.collect::<io::Result<Vec<_>>>()?;
    let items = entries.iter().filter_map(|entry| item(entry, &people)).collect();
    Ok(Folder { path: path.to_string_lossy().into_owned(), items })
}

fn item(entry: &DirEntry, people: &People) -> Option<Item> {
    let kind = kind(&entry.path(), entry.file_type().ok()?);
    let name = entry.file_name().to_string_lossy().into_owned();
    let data = match entry.metadata() {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        // Without permission to read the metadata, only the name and the type are known.
        Err(_) => {
            let mode = format!("{}?????????", letter(&kind));
            let (owner, group) = (String::new(), String::new());
            return Some(Item { name, kind, mode, links: 0, owner, group, size: 0, changed: None });
        }
    };
    let changed = data.modified().ok().and_then(|time| {
        let after = time.duration_since(UNIX_EPOCH).map(|since| since.as_secs().try_into().ok());
        after.unwrap_or_else(|before| {
            i64::try_from(before.duration().as_secs()).ok().map(|seconds| -seconds)
        })
    });
    let (links, owner, group) = people.of(&data);
    Some(Item {
        name,
        mode: mode(&kind, &data),
        kind,
        links,
        owner,
        group,
        size: data.len(),
        changed,
    })
}

fn kind(path: &Path, kind: FileType) -> ItemKind {
    if kind.is_symlink() {
        let target = fs::read_link(path).unwrap_or_default().to_string_lossy().into_owned();
        return ItemKind::Link { target, is_folder: path.is_dir() };
    }
    match (kind.is_dir(), kind.is_file()) {
        (true, _) => ItemKind::Folder,
        (_, true) => ItemKind::File,
        _ => ItemKind::Other,
    }
}

/// Returns the character for the file type, which is the first one of the mode.
const fn letter(kind: &ItemKind) -> char {
    match kind {
        ItemKind::File => '-',
        ItemKind::Folder => 'd',
        ItemKind::Link { .. } => 'l',
        ItemKind::Other => '?',
    }
}

#[cfg(unix)]
fn mode(kind: &ItemKind, data: &Metadata) -> String {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    let kind = match (kind, data.file_type()) {
        (ItemKind::Other, kind) if kind.is_char_device() => 'c',
        (ItemKind::Other, kind) if kind.is_block_device() => 'b',
        (ItemKind::Other, kind) if kind.is_fifo() => 'p',
        (ItemKind::Other, kind) if kind.is_socket() => 's',
        _ => letter(kind),
    };
    let bits = data.permissions().mode();
    let mut mode = String::from(kind);
    for (shift, special, letters) in
        [(6, 0o4000, ['s', 'S']), (3, 0o2000, ['s', 'S']), (0, 0o1000, ['t', 'T'])]
    {
        let has = |bit: u32| bits >> shift & bit != 0;
        mode.push(if has(4) { 'r' } else { '-' });
        mode.push(if has(2) { 'w' } else { '-' });
        mode.push(match (has(1), bits & special != 0) {
            (true, true) => letters[0],
            (false, true) => letters[1],
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    mode
}

/// Returns the mode in the form that Emacs shows on Windows.
#[cfg(not(unix))]
fn mode(kind: &ItemKind, data: &Metadata) -> String {
    let write = if data.permissions().readonly() { '-' } else { 'w' };
    let run = if matches!(kind, ItemKind::Folder) { 'x' } else { '-' };
    format!("{}{}", letter(kind), format!("r{write}{run}").repeat(3))
}

/// The user names and the group names with their numeric IDs.
#[cfg(unix)]
struct People {
    users: Vec<(u32, String)>,
    groups: Vec<(u32, String)>,
}

#[cfg(unix)]
impl People {
    fn read() -> Self {
        // Fedora Silverblue keeps the system users and groups in `/usr/lib`.
        let read = |name: &str| {
            let lists = ["/etc", "/usr/lib"].map(|folder| fs::read(Path::new(folder).join(name)));
            lists
                .into_iter()
                .flatten()
                .flat_map(|list| names(&String::from_utf8_lossy(&list)))
                .collect()
        };
        Self { users: read("passwd"), groups: read("group") }
    }

    /// Returns the number of hard links, the owner and the group.
    fn of(&self, data: &Metadata) -> (u64, String, String) {
        use std::os::unix::fs::MetadataExt;

        let name = |list: &[(u32, String)], number: u32| {
            let found = list.iter().find(|(own, _)| *own == number);
            found.map_or_else(|| number.to_string(), |(_, name)| name.clone())
        };
        (data.nlink(), name(&self.users, data.uid()), name(&self.groups, data.gid()))
    }
}

/// Parses the IDs and the names in a file such as `/etc/passwd`.
#[cfg(unix)]
fn names(list: &str) -> Vec<(u32, String)> {
    let person = |line: &str| {
        let mut parts = line.split(':');
        let name = parts.next()?;
        Some((parts.nth(1)?.parse().ok()?, name.to_owned()))
    };
    list.lines().filter_map(person).collect()
}

#[cfg(not(unix))]
struct People;

#[cfg(not(unix))]
impl People {
    const fn read() -> Self {
        Self
    }

    #[expect(clippy::unused_self, reason = "the Unix version reads the names from `self`")]
    const fn of(&self, _: &Metadata) -> (u64, String, String) {
        (1, String::new(), String::new())
    }
}
