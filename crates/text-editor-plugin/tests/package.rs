#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use proptest::prelude::*;
use tar::{Builder, EntryType, Header};
use text_editor_plugin::{
    Manifest, Package, TagSyntax, files_in, hex, pack, pack_code, plugin_folder, plugin_folders,
    sha256, unhex,
};

const MANIFEST: &str = "id = 'a'\nname = 'A'\nversion = '1.2.3'\ninterface = '1'\nextensions = ['a']\n\
    [grammar]\nname = 'a'\nwasm = 'g/a.wasm'\nhighlights = 'g/a.scm'\n";

fn files() -> BTreeMap<String, Vec<u8>> {
    [("plugin.toml", MANIFEST), ("g/a.wasm", "\0asm"), ("g/a.scm", "(a) @type")]
        .map(|(name, text)| (name.to_owned(), text.into()))
        .into()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap()
}

/// A package that nobody checked, with one more entry.
fn with_entry(name: &str, kind: EntryType, content: &[u8]) -> Vec<u8> {
    let mut archive = Builder::new(Vec::new());
    let mut add = |name: &str, kind, content: &[u8]| {
        let mut header = Header::new_ustar();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_size(content.len() as u64);
        header.set_entry_type(kind);
        header.set_cksum();
        archive.append(&header, content).unwrap();
    };
    for (name, content) in files() {
        add(&name, EntryType::Regular, &content);
    }
    add(name, kind, content);
    gzip(&archive.into_inner().unwrap())
}

fn refusal(package: &[u8]) -> String {
    Package::read(package).unwrap_err()
}

#[test]
fn a_package_gives_its_files_back() {
    let (package, bytes) = pack(&files()).unwrap();
    assert_eq!(Package::read(&bytes).unwrap(), package);
    assert_eq!(package.manifest.version.to_string(), "1.2.3");
    assert_eq!(package.file("g/a.wasm").unwrap(), b"\0asm");
    assert_eq!(package.text("g/a.scm").unwrap(), "(a) @type");
    assert_eq!(package.file("b").unwrap_err(), "the package lacks b");
}

#[test]
fn the_plugins_of_this_repository_are_packed_the_same_way_twice() {
    for folder in plugin_folders(Path::new("../../plugins")).unwrap() {
        let mut files = files_in(&folder).unwrap();
        let manifest = Manifest::read(str::from_utf8(&files["plugin.toml"]).unwrap()).unwrap();
        assert!(!files.keys().any(|name| name.starts_with("code/")), "{:?}", files.keys());
        // The folder has only the source of the code.
        if let Some(code) = manifest.code {
            assert_eq!(pack(&files).unwrap_err(), format!("the package lacks {}", code.wasm));
            files.insert(code.wasm, b"\0asm\x0d\0\x01\0".to_vec());
        }
        let (package, bytes) = pack(&files).unwrap();
        assert_eq!(*package.manifest.id, *folder.file_name().unwrap());
        assert_eq!(pack(&files).unwrap().1, bytes);
        assert_eq!(bytes[4..8], [0; 4], "a time is in the package");
    }
}

#[test]
fn a_plugin_is_found_in_the_folder_of_its_type() {
    let plugins = tempfile::tempdir().unwrap();
    let path = |name: &str| plugins.path().join(name);
    for folder in ["themes/c", "languages/b", "languages/a", "languages/empty"] {
        fs::create_dir_all(path(folder)).unwrap();
    }
    for file in ["themes/c/plugin.toml", "languages/b/plugin.toml", "languages/a/plugin.toml"] {
        fs::write(path(file), "").unwrap();
    }
    fs::write(path("note"), "").unwrap();
    let folders = ["languages/a", "languages/b", "themes/c"].map(path);
    assert_eq!(plugin_folders(plugins.path()).unwrap(), folders);
    assert_eq!(plugin_folder(plugins.path(), "c").unwrap(), path("themes/c"));
    for id in ["themes", "empty", "themes/c", ""] {
        let error = plugin_folder(plugins.path(), id).unwrap_err();
        assert!(error.starts_with(&format!("the plugin {id} is not in ")), "{error}");
    }
}

#[test]
fn a_name_that_leaves_the_folder_is_refused() {
    let file = EntryType::Regular;
    for name in ["../a", "/a", "a/../../b", "C:/a", "a\\b", "./a", "a//b", "a/", "", "a\nb"] {
        assert!(refusal(&with_entry(name, file, b"")).contains("invalid name"), "{name:?}");
    }
}

#[test]
fn only_plain_files_are_taken() {
    use EntryType::{Directory, GNULongName, Link, Symlink, XHeader};
    for kind in [Symlink, Link, Directory, GNULongName, XHeader, EntryType::Fifo] {
        assert!(refusal(&with_entry("b", kind, b"")).contains("not a regular file"), "{kind:?}");
    }
}

#[test]
fn a_package_has_only_text_and_webassembly() {
    let elf = b"\x7fELF\x02\x01\x01\0".as_slice();
    let windows = b"MZ\x90\0\x03\0\0\0".as_slice();
    let mac = b"\xcf\xfa\xed\xfe\x07\0\0\x01".as_slice();
    for program in [elf, windows, mac, b"#!/bin/sh\n", b"\xff"] {
        let error = refusal(&with_entry("bin/a", EntryType::Regular, program));
        assert_eq!(error, "bin/a is not text or WebAssembly", "{program:?}");
    }
    for file in ["", "a text with é", "\0asm\x01\0\0\0"] {
        assert!(Package::read(&with_entry("b", EntryType::Regular, file.as_bytes())).is_ok());
    }
}

#[test]
fn the_code_of_a_package_is_webassembly() {
    let manifest = "id = 'a'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n\
                    [code]\nwasm = 'a.wasm'\n";
    let with = |code: &str| {
        let files = [("plugin.toml", manifest), ("a.wasm", code)];
        pack(&files.map(|(name, file)| (name.to_owned(), file.as_bytes().to_vec())).into())
    };
    assert!(with("\0asm\x0d\0\x01\0").is_ok());
    assert_eq!(with("print(1)").unwrap_err(), "a.wasm is not WebAssembly");
}

#[test]
fn a_built_file_is_packed_with_the_nearest_manifest() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, content: &str| {
        let path = folder.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    };
    let built = write("own/target/release/own.wasm", "\0asm new");
    let pack = || pack_code(&built);
    let missing = "no plugin.toml is in its folder or in a folder above it";
    assert_eq!(pack().unwrap_err(), missing);
    let code = "id = 'a'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n\
                [code]\nwasm = 'a.wasm'\n[[command]]\nname = 'a'\nhelp = 'Helps.'\n";
    write("plugin.toml", "id = 'other'");
    write("own/plugin.toml", MANIFEST);
    assert_eq!(pack().unwrap_err(), "its plugin.toml does not have a [code] table");
    write("own/plugin.toml", code);
    write("own/a.wasm", "\0asm old");
    write("own/notes.txt", "not a part of the plugin");
    let (package, bytes) = pack().unwrap();
    assert_eq!(Package::read(&bytes).unwrap(), package);
    assert_eq!(package.file("a.wasm").unwrap(), b"\0asm new");
    assert!(package.file("notes.txt").is_err());

    let grammar = MANIFEST.split_once("[grammar]").unwrap().1;
    write("own/plugin.toml", &format!("extensions = ['a']\n{code}[grammar]{grammar}"));
    assert!(pack().unwrap_err().contains("a.wasm: "));
    write("own/g/a.wasm", "\0asm");
    write("own/g/a.scm", "(a) @type");
    assert_eq!(pack().unwrap().0.text("g/a.scm").unwrap(), "(a) @type");
}

#[test]
fn a_package_has_limits() {
    let large = vec![0; 65 * 1024 * 1024];
    let packed = with_entry("large", EntryType::Regular, &large);
    assert!(packed.len() < 1024 * 1024);
    assert_eq!(refusal(&packed), "the unpacked package is too large");
    let many = (0..200).map(|n| (format!("f{n}"), Vec::new())).chain(files()).collect();
    assert_eq!(pack(&many).unwrap_err(), "the package has too many files");
}

#[test]
fn a_plugin_can_have_several_grammars() {
    let head = MANIFEST.split("[grammar]").next().unwrap();
    let one = "[[grammar]]\nname = 'a'\nwasm = 'g/a.wasm'\nhighlights = ['g/a.scm', 'g/a.scm']\n";
    let with = |more: &str| {
        let mut files = files();
        let text = format!("{head}{one}{one}{more}");
        files.insert("plugin.toml".into(), text.into_bytes());
        pack(&files).map(|(package, _)| package.manifest)
    };
    let more = "extensions = []\ninjections = 'g/a.scm'\ntags = 'jsx'\n";
    let grammars = with(more).unwrap().grammars;
    assert_eq!(grammars[0].highlights, ["g/a.scm", "g/a.scm"]);
    assert_eq!((&grammars[0].extensions, grammars[0].tags), (&None, None));
    assert_eq!((&grammars[1].extensions, grammars[1].tags), (&Some(vec![]), Some(TagSyntax::Jsx)));
    assert_eq!(with("injections = 'b'").unwrap_err(), "the package lacks b");
    let error = "it has a grammar for .b, but not for these files";
    assert_eq!(with("extensions = ['b']").unwrap_err(), error);
    assert_eq!(with(&one.repeat(7)).unwrap_err(), "it has more than 8 grammars");
}

#[test]
fn a_package_has_the_mode_lines_of_its_manifest() {
    const MODE_LINE: &str = "about = 'A bar'\nleft = [[{ field = 'name' }]]\nright = []\n\
        space = { height = 24, text = 12, gap = 18, near = 6 }\n\
        bar = { active = 'bar', idle = 'idle-bar' }\n";
    let packed = |names: &str, mode_line: &str| {
        let manifest = format!(
            "id = 'a'\nname = 'A'\nversion = '1.2.3'\ninterface = '1'\nmode-lines = [{names}]"
        );
        let files = [("plugin.toml", &*manifest), ("b.toml", MODE_LINE), ("a.toml", mode_line)];
        pack(&files.map(|(name, text)| (name.to_owned(), text.into())).into())
            .map(|(package, _)| package)
    };
    let package = packed("'b.toml', 'a.toml'", MODE_LINE).unwrap();
    assert_eq!(package.manifest.files(), ["b.toml", "a.toml"]);
    let names: Vec<_> = package.mode_lines().unwrap().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["b", "a"]);
    let refusal = |names: &str, mode_line: &str| packed(names, mode_line).unwrap_err();
    assert_eq!(refusal("'c.toml'", MODE_LINE), "the package lacks c.toml");
    for name in ["b", "b.txt", "B.toml", "x/b.toml", ".toml"] {
        let expected = format!("{name} is not the name of a mode line, such as status-bar.toml");
        assert_eq!(refusal(&format!("'{name}'"), MODE_LINE), expected);
    }
    let wrong = MODE_LINE.replace("'name'", "'branch'");
    let expected = "a.toml: the name must always be visible";
    assert_eq!(refusal("'b.toml', 'a.toml'", &wrong), expected);
}

#[test]
fn the_end_of_a_comment_needs_a_start() {
    let read = |lines: &str| {
        Manifest::read(&MANIFEST.replace("[grammar]", &format!("{lines}\n[grammar]")))
    };
    let manifest = read("comment = '<!--'\ncomment_end = '-->'").unwrap();
    assert_eq!(manifest.comment_end.as_deref(), Some("-->"));
    let error = "the end of a comment must be short ASCII and needs a start";
    assert_eq!(read("comment_end = '-->'").unwrap_err(), error);
    assert_eq!(read("comment = '/*'\ncomment_end = '* /'").unwrap_err(), error);
}

#[test]
fn a_package_that_is_not_whole_is_refused() {
    assert!(refusal(&with_entry("plugin.toml", EntryType::Regular, b"")).contains("twice"));
    let (_, mut bytes) = pack(&files()).unwrap();
    bytes.push(0);
    assert_eq!(refusal(&bytes), "the package has trailing data");
    for missing in files().keys() {
        let mut files = files();
        files.remove(missing);
        assert_eq!(pack(&files).unwrap_err(), format!("the package lacks {missing}"));
    }
}

#[test]
fn a_hash_is_written_in_small_letters() {
    let expected = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(hex(&sha256(b"")), expected);
    assert_eq!(unhex(expected), Some(sha256(b"")));
    for wrong in ["", "e3", &expected.replace('e', "+"), &"é".repeat(32)] {
        assert_eq!(unhex(wrong), None, "{wrong}");
    }
}

proptest! {
    #[test]
    fn bad_bytes_are_refused_without_a_panic(
        noise in prop::collection::vec(any::<u8>(), 0..2000),
        changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
    ) {
        prop_assert!(Package::read(&noise).is_err());
        prop_assert!(Package::read(&gzip(&noise)).is_err());
        // The gzip checksum hides the archive from single changes, so they also go inside.
        let mut archive = Builder::new(Vec::new());
        for (name, content) in files() {
            let mut header = Header::new_ustar();
            header.set_size(content.len() as u64);
            archive.append_data(&mut header, name, content.as_slice()).unwrap();
        }
        let mut inside = archive.into_inner().unwrap();
        let (_, mut outside) = pack(&files()).unwrap();
        for (at, byte) in changes {
            let place = at.index(inside.len());
            inside[place] = byte;
            let place = at.index(outside.len());
            outside[place] ^= byte;
        }
        let _ = Package::read(&gzip(&inside));
        let _ = Package::read(&outside);
    }
}

#[test]
fn each_mode_line_of_this_repository_has_all_fields() {
    let files = files_in(Path::new("../../plugins/themes/adwaita-mode-line")).unwrap();
    let (package, _) = pack(&files).unwrap();
    let mode_lines = package.mode_lines().unwrap();
    assert_eq!(mode_lines.len(), 3);
    for (name, file) in mode_lines {
        let sides = [&file.left, &file.center, &file.right].into_iter().flatten().flatten();
        let mut fields: Vec<_> = sides.map(|item| item.field.to_string()).collect();
        fields.sort();
        let expected = [
            "branch",
            "changed",
            "counts",
            "editing",
            "errors",
            "folder",
            "keys",
            "language",
            "line-ends",
            "name",
            "notes",
            "part",
            "place",
            "read-only",
            "servers",
            "warnings",
        ];
        assert_eq!(fields, expected, "{name}");
    }
}
