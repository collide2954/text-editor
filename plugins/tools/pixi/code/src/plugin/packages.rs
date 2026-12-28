use text_editor_interface::text::length;
use text_editor_interface::{FromPlugin, Line, Mirror, Piece, Tone, View, ViewId, cell, keys};

use super::{At, describe};
use crate::{Contents, Environment, Package, Project, State};

pub const VIEW: ViewId = ViewId(1);
/// The number of cells before the first column.
const INDENT: usize = 2;
/// The number of cells between two columns.
const GAP: usize = 3;
/// The keys above the list with their actions.
const KEYS: [(&str, &str); 4] = [
    ("u", "update the package"),
    ("d", "remove the package"),
    ("g", "read the packages again"),
    ("q", "close this list"),
];

/// The view with the packages of an environment.
pub struct Packages {
    /// The place where the user has opened the view.
    pub at: At,
    /// The name of the environment.
    pub environment: String,
    /// All packages that were ever in the list. The index of a package is the item of its line.
    known: Vec<Package>,
    /// The view without the lines for the keys.
    view: Option<View>,
    mirror: Mirror,
}

impl Packages {
    pub fn new(at: At) -> Self {
        let mirror = Mirror::default();
        Self { at, environment: String::new(), known: Vec::new(), view: None, mirror }
    }

    /// Changes the view to an environment, and returns the messages for the editor.
    pub fn show(
        &mut self,
        project: &Project,
        environment: &Environment,
        contents: &Contents,
        width: usize,
    ) -> Vec<FromPlugin> {
        let Contents { packages, state } = contents;
        let count = packages.len();
        let noun = if count == 1 { "package" } else { "packages" };
        let mut status = format!("{} of {}, {count} {noun}", environment.name, project.name());
        if *state != State::Installed {
            status = format!("{status}, {}", describe(*state));
        }
        self.environment.clone_from(&environment.name);
        self.view = Some(View {
            id: VIEW,
            name: "*packages*".into(),
            kind: "pixi-packages".into(),
            status,
            is_unfinished: false,
            lines: self.lines(contents),
            input: None,
        });
        self.draw(width)
    }

    /// Returns the messages for a window with this width. The cursor of a new view is at the first
    /// package.
    pub fn draw(&mut self, width: usize) -> Vec<FromPlugin> {
        let Some(mut view) = self.view.clone() else { return Vec::new() };
        let mut lines = keys::lines(&KEYS, width);
        lines.push(Line::default());
        lines.append(&mut view.lines);
        view.lines = lines;
        let first = view.lines.iter().position(|line| line.item.is_some());
        let mut messages = self.mirror.update(view);
        if let ([FromPlugin::Open(_)], Some(Ok(line))) = (&*messages, first.map(u32::try_from)) {
            messages.push(FromPlugin::Go { view: VIEW, line, cell: cell(INDENT) });
        }
        messages
    }

    /// Returns the messages that show the view in another window.
    pub fn show_again(&mut self, width: usize) -> Vec<FromPlugin> {
        self.mirror = Mirror::default();
        self.draw(width)
    }

    /// Returns the package of a line.
    pub fn package(&self, item: u64) -> Option<&Package> {
        self.known.get(usize::try_from(item).ok()?)
    }

    /// Returns the head of the list and a line for each package. Those of the manifest are first. If only
    /// some packages are not installed, their lines say so.
    fn lines(&mut self, Contents { packages, state }: &Contents) -> Vec<Line> {
        let widest = |head: &str, width: fn(&Package) -> usize| {
            packages.iter().map(width).max().unwrap_or(0).max(length(head)) + GAP
        };
        let version = INDENT + widest("Package", |package| length(&package.name));
        let source = version
            + widest("Version", |package| package.version.as_ref().map_or(0, |own| length(own)));
        let place = source + widest("Source", |_| 0);
        let head = |heads: &[(usize, &str)]| {
            let piece = |(cell, text): &(usize, &str)| Piece::new(*cell, *text, Tone::Quiet);
            Line { pieces: heads.iter().map(piece).collect(), ..Line::default() }
        };
        let is_missing = |package: &&Package| *state == State::Different && !package.is_installed;
        let mut heads = vec![(INDENT, "Package"), (version, "Version"), (source, "Source")];
        if packages.iter().any(|package| is_missing(&package)) {
            heads.push((place, "State"));
        }
        let mut lines = vec![head(&heads)];
        let (direct, others): (Vec<_>, Vec<_>) =
            packages.iter().partition(|package| package.is_direct);
        let count = direct.len();
        for (index, package) in direct.into_iter().chain(others).enumerate() {
            if index == count {
                lines.extend([Line::default(), head(&[(INDENT, "Dependencies")])]);
            }
            let tone = if package.is_direct { Tone::Plain } else { Tone::Quiet };
            let mut pieces = vec![
                Piece::new(INDENT, &package.name, tone),
                Piece::new(version, package.version.as_deref().unwrap_or_default(), tone),
                Piece::new(source, package.source.name(), Tone::Quiet),
            ];
            if is_missing(&package) {
                pieces.push(Piece::new(place, "not installed", Tone::Plain));
            }
            lines.push(Line { pieces, item: Some(self.item(package)), strip: None });
        }
        lines
    }

    fn item(&mut self, package: &Package) -> u64 {
        let id = |own: &Package| (own.name.clone(), own.source);
        let known = self.known.iter().position(|own| id(own) == id(package));
        let index = known.unwrap_or(self.known.len());
        if let Some(own) = self.known.get_mut(index) {
            own.clone_from(package);
        } else {
            self.known.push(package.clone());
        }
        u64::try_from(index).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::{At, KEYS, Packages};
    use crate::{Contents, Package, Source, State};

    #[test]
    fn only_a_package_that_is_missing_among_others_has_a_state() {
        let package = |name: &str, is_direct, is_installed| Package {
            name: name.into(),
            version: Some("1.0".into()),
            source: Source::Conda,
            is_direct,
            is_installed,
        };
        let packages =
            vec![package("b", false, false), package("a", true, true), package("c", false, true)];
        let lines = |packages: &[Package], state| {
            let contents = Contents { packages: packages.to_vec(), state };
            let lines =
                Packages::new(At { folder: "/p".into(), path: "/p".into(), environment: None })
                    .lines(&contents);
            let text = |line: &text_editor_interface::Line| {
                line.pieces.iter().map(|piece| piece.text.clone()).collect::<Vec<_>>().join(" ")
            };
            lines.iter().map(text).collect::<Vec<_>>()
        };
        let head = "Package Version Source";
        assert_eq!(
            lines(&packages, State::Different),
            [
                "Package Version Source State",
                "a 1.0 Conda",
                "",
                "Dependencies",
                "b 1.0 Conda not installed",
                "c 1.0 Conda",
            ]
        );
        // The mode line says that the whole environment is missing.
        let missing = lines(&packages, State::Missing);
        assert_eq!((&*missing[0], &*missing[4]), (head, "b 1.0 Conda"));
        assert_eq!(lines(&packages[1..2], State::Installed), [head, "a 1.0 Conda"]);
        assert_eq!(lines(&[], State::Installed), [head]);
    }

    #[test]
    fn the_list_explains_each_of_its_keys() {
        let manifest = include_str!("../../../plugin.toml");
        let lines = manifest.lines().filter_map(|line| line.strip_prefix("keys = "));
        let mut keys: Vec<_> = lines.map(|keys| keys.trim_matches(['[', ']', '"'])).collect();
        // The editor has this key in each view.
        keys.push("q");
        assert_eq!(keys, KEYS.map(|(key, _)| key));
    }
}
