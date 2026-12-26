use text_editor_interface::{FromPlugin, Line, Mirror, Piece, Tone, View, ViewId};

use super::{At, describe};
use crate::{Contents, Environment, Package, Project, Source, State};

pub const VIEW: ViewId = ViewId(1);
/// The cells between two columns.
const GAP: usize = 2;

/// The view with the packages of an environment.
pub struct Packages {
    /// The place where the user has opened the view.
    pub at: At,
    /// The name of the environment.
    pub environment: String,
    mirror: Mirror,
}

impl Packages {
    pub fn new(at: At) -> Self {
        Self { at, environment: String::new(), mirror: Mirror::default() }
    }

    /// Changes the view to an environment, and returns the messages for the editor.
    pub fn show(
        &mut self,
        project: &Project,
        environment: &Environment,
        contents: &Contents,
    ) -> Vec<FromPlugin> {
        self.environment.clone_from(&environment.name);
        self.mirror.update(view(project, environment, contents))
    }

    /// Returns the messages that show the view in another window.
    pub fn show_again(&mut self) -> Vec<FromPlugin> {
        let view = self.mirror.view().cloned();
        self.mirror = Mirror::default();
        view.map_or_default(|view| self.mirror.update(view))
    }
}

fn view(project: &Project, environment: &Environment, contents: &Contents) -> View {
    let Contents { packages, state } = contents;
    let mut status =
        format!("{} of {}, {} packages", environment.name, project.name(), packages.len());
    if *state != State::Installed {
        status = format!("{status}, {}", describe(*state));
    }
    View {
        id: VIEW,
        name: "*packages*".into(),
        kind: "pixi-packages".into(),
        status,
        is_unfinished: false,
        lines: lines(packages),
        input: None,
    }
}

/// Returns a line for each package. Those of the manifest are first, and the others have a quiet tone.
fn lines(packages: &[Package]) -> Vec<Line> {
    let version = |package: &Package| package.version.clone().unwrap_or_default();
    let widest = |width: fn(&Package) -> usize| packages.iter().map(width).max().unwrap_or(0) + GAP;
    let versions = widest(|package| package.name.len());
    let sources = versions + widest(|package| package.version.as_ref().map_or(0, String::len));
    let states = sources + "Conda".len() + GAP;
    let (direct, others): (Vec<_>, Vec<_>) = packages.iter().partition(|package| package.is_direct);
    let line = |package: &Package| {
        let tone = if package.is_direct { Tone::Plain } else { Tone::Quiet };
        let piece = |cell: usize, text: String| Piece {
            cell: u16::try_from(cell).unwrap_or(u16::MAX),
            text,
            tone,
        };
        let source = match package.source {
            Source::Conda => "Conda",
            Source::PyPi => "PyPI",
        };
        let mut pieces = vec![
            piece(0, package.name.clone()),
            piece(versions, version(package)),
            piece(sources, source.into()),
        ];
        if !package.is_installed {
            pieces.push(piece(states, "not installed".into()));
        }
        Line { pieces, item: None, strip: None }
    };
    direct.into_iter().chain(others).map(line).collect()
}
