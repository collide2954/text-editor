use text_editor_protocol::ItemKind;

use super::Line;
use crate::path;

/// The icon before a name in a listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowIcon {
    /// The first of its two cells.
    pub cell: usize,
    pub icon: Icon,
    /// Whether Git ignores the file.
    pub is_ignored: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Folder,
    /// The icon of a text file, and of each file without another icon.
    File,
    Code,
    Picture,
    Archive,
}

const CODE: &[&str] = &[
    "asm", "bash", "bat", "c", "cc", "clj", "cpp", "cs", "css", "cxx", "dart", "el", "erl", "ex",
    "exs", "fish", "fs", "go", "h", "hpp", "hs", "html", "java", "jl", "js", "jsx", "kt", "lisp",
    "lua", "m", "ml", "mli", "nim", "nix", "nu", "php", "pl", "ps1", "py", "r", "rb", "rs", "s",
    "scala", "scm", "scss", "sh", "sql", "swift", "ts", "tsx", "vim", "vue", "wat", "zig", "zsh",
];
const PICTURES: &[&str] = &[
    "avif", "bmp", "gif", "heic", "icns", "ico", "jpeg", "jpg", "jxl", "png", "svg", "tif", "tiff",
    "webp", "xcf",
];
const ARCHIVES: &[&str] = &[
    "7z", "bz2", "crate", "deb", "gz", "jar", "rar", "rpm", "tar", "tbz2", "tgz", "txz", "whl",
    "xz", "zip", "zst",
];

impl Icon {
    pub(super) fn of(line: &Line) -> Self {
        match &line.item.kind {
            _ if line.is_folder() => Self::Folder,
            ItemKind::Link { target, .. } => Self::of_file(path::name(target)),
            _ => Self::of_file(&line.item.name),
        }
    }

    fn of_file(name: &str) -> Self {
        // A name such as `.zip` is a hidden file without an extension.
        let extension = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty());
        let extension = extension.map(|(_, extension)| extension.to_ascii_lowercase());
        let is_in = |all: &[&str]| extension.as_deref().is_some_and(|own| all.contains(&own));
        match () {
            () if is_in(CODE) => Self::Code,
            () if is_in(PICTURES) => Self::Picture,
            () if is_in(ARCHIVES) => Self::Archive,
            () => Self::File,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_of_a_file_selects_its_icon() {
        for (name, icon) in [
            ("main.rs", Icon::Code),
            ("PHOTO.JPG", Icon::Picture),
            ("a.tar.gz", Icon::Archive),
            ("notes.txt", Icon::File),
            ("Cargo.toml", Icon::File),
            ("Makefile", Icon::File),
            ("zip", Icon::File),
            (".zip", Icon::File),
            ("a.", Icon::File),
            ("", Icon::File),
        ] {
            assert_eq!(Icon::of_file(name), icon, "{name}");
        }
    }
}
