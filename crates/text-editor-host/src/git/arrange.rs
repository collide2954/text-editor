//! Stages and discards whole files or some of their lines, or takes them out of the staged changes.
//!
//! Each act first compares the state of the repository with the one that the window shows. If they
//! differ, it changes nothing.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::Stdio;

use text_editor_protocol::{Area, ChangeState, ChosenPart, Problem, StageAct};

use super::discarded::{Discarded, note_original, note_place};
use super::look::{Compared, Entry, Look, PLAIN_DIFF};
use super::originals::{self, Original};
use super::patch::{Direction, FilePatch};
use super::{command, first_line, run_with_input};
use crate::bin::{Bin, Kept};
use crate::files::system;

/// Arguments for a patch that Git reads from its input and applies as it is.
const APPLY: [&str; 4] = ["apply", "--whitespace=nowarn", "--no-ignore-whitespace", "-"];

type Done = Result<(), Problem>;

/// The folders that the acts need besides the repository.
#[derive(Debug)]
pub struct Stores {
    pub discarded: Discarded,
    pub bin: Bin,
}

/// A changed file, or some of its lines.
#[derive(Debug)]
struct Chosen {
    entry: Entry,
    /// The chosen lines with the diff that contains them.
    lines: Option<(FilePatch, BTreeSet<usize>)>,
}

/// The way in which a change leaves the working tree.
#[derive(Debug)]
enum Removal {
    /// The file gets the content of the index again.
    FromIndex,
    /// The file and the index get the content of the last commit again.
    FromCommit,
    /// The new file goes to the recycle bin.
    ToBin { is_staged: bool },
    /// The file gets its old name back.
    ToOldName { from: String },
    /// The lines of a patch go away, and those of a staged change also in the index.
    Lines { patch: Vec<u8>, is_staged: bool },
}

/// Runs an act on the chosen parts. After a discard, this returns the ID of the kept changes.
pub fn arrange(
    look: &Look,
    act: StageAct,
    parts: &[ChosenPart],
    stores: &Stores,
) -> Result<Option<String>, Problem> {
    let entries = look.entries().map_err(Problem::System)?;
    let chosen: Result<Vec<_>, _> = parts.iter().map(|part| choose(look, &entries, part)).collect();
    let chosen = chosen?;
    let fits = |chosen: &Chosen| match act {
        StageAct::Stage => chosen.entry.area != Area::Staged,
        StageAct::Unstage => chosen.entry.area == Area::Staged,
        StageAct::Discard => true,
    };
    if !chosen.iter().all(fits) {
        return Err(Problem::BadChange);
    }
    match act {
        StageAct::Stage => {
            apply(look, &["--cached"], &patches(&chosen, Direction::Forward)?)?;
            let add =
                ["--literal-pathspecs", "add", "--pathspec-from-file=-", "--pathspec-file-nul"];
            run_on_paths(look, &add, whole(&chosen))?;
        }
        StageAct::Unstage => {
            let back = ["--cached", "--reverse"];
            apply(look, &back, &patches(&chosen, Direction::Backward)?)?;
            unstage(look, whole(&chosen))?;
        }
        StageAct::Discard => return discard(look, &chosen, &entries, stores).map(Some),
    }
    Ok(None)
}

/// Finds the change that the window means, and checks that it is still the one that the window shows.
fn choose(look: &Look, entries: &[Entry], part: &ChosenPart) -> Result<Chosen, Problem> {
    let entry = entries.iter().find(|entry| (entry.area, &entry.path) == (part.area, &part.path));
    let entry = entry.ok_or(Problem::Outdated)?.clone();
    if !entry.has_exact_path {
        let text = format!("The name of {} is not UTF-8. Use Git in the terminal", entry.path);
        return Err(Problem::System(text));
    }
    if part.lines.is_none() && part.id == entry.id {
        return Ok(Chosen { entry, lines: None });
    }
    let compared = compare(look, &entry)?;
    if compared.id != part.id {
        return Err(Problem::Outdated);
    }
    let Some(lines) = &part.lines else { return Ok(Chosen { entry, lines: None }) };
    let patch = compared.divisible().ok_or(Problem::BadChange)?;
    let lines: BTreeSet<_> = lines.iter().copied().collect();
    // All lines of a new file are the file itself. In a changed file, the mode is not a line.
    let is_whole = matches!(entry.state, ChangeState::New | ChangeState::Deleted);
    let lines =
        Some((patch.clone(), lines)).filter(|(_, lines)| !is_whole || !patch.is_whole(lines));
    Ok(Chosen { entry, lines })
}

fn compare(look: &Look, entry: &Entry) -> Result<Compared, Problem> {
    let mut compared = look.compare(entry.area, &[entry]).map_err(Problem::System)?;
    compared.pop().ok_or(Problem::Outdated)
}

/// Returns the paths of the files that are chosen as a whole.
fn whole(chosen: &[Chosen]) -> impl Iterator<Item = &str> {
    chosen.iter().filter(|chosen| chosen.lines.is_none()).flat_map(|chosen| chosen.entry.paths())
}

/// Returns one patch for the chosen lines of all files.
fn patches(chosen: &[Chosen], direction: Direction) -> Result<Vec<u8>, Problem> {
    let mut all = Vec::new();
    for Chosen { entry, lines } in chosen {
        if let Some((patch, lines)) = lines {
            all.extend(patch.part(&entry.path, lines, direction).ok_or(Problem::BadChange)?);
        }
    }
    Ok(all)
}

/// Applies a patch. Either all of its files change, or none.
pub fn apply(look: &Look, arguments: &[&str], patch: &[u8]) -> Done {
    if patch.is_empty() {
        return Ok(());
    }
    let mut git = command(&look.top);
    git.args(&APPLY[..3]).args(arguments).arg(APPLY[3]);
    run_with_input(&mut git, patch.to_vec()).map(drop).map_err(Problem::System)
}

/// Runs a command that reads its paths from the input, because a command line has a maximum length.
fn run_on_paths<'a>(look: &Look, arguments: &[&str], paths: impl Iterator<Item = &'a str>) -> Done {
    let list: Vec<u8> = paths.flat_map(|path| [path.as_bytes(), b"\0"].concat()).collect();
    if list.is_empty() {
        return Ok(());
    }
    let mut git = command(&look.top);
    run_with_input(git.args(arguments), list).map(drop).map_err(Problem::System)
}

fn unstage<'a>(look: &Look, paths: impl Iterator<Item = &'a str>) -> Done {
    let reset = ["--literal-pathspecs", "reset", "--quiet", "--pathspec-from-file=-"];
    run_on_paths(look, &[&reset[..], &["--pathspec-file-nul"]].concat(), paths)
}

/// Removes changes from the working tree, and returns the ID of their copy. All checks come before the
/// first change, and the copy too.
fn discard(
    look: &Look,
    chosen: &[Chosen],
    entries: &[Entry],
    stores: &Stores,
) -> Result<String, Problem> {
    // The changes come back together, either into the index and the files or only into the files.
    let is_staged = |chosen: &Chosen| chosen.entry.area == Area::Staged;
    if chosen.iter().any(is_staged) && !chosen.iter().all(is_staged) {
        return Err(Problem::BadChange);
    }
    let mut removals = Vec::new();
    for chosen in chosen {
        let removal = removal(look, chosen, entries)?;
        if let Removal::ToBin { .. } | Removal::ToOldName { .. } = removal {
            let path = look.top.join(&chosen.entry.path);
            if fs::symlink_metadata(&path).is_ok() {
                stores.bin.check(&path).map_err(Problem::System)?;
            }
        }
        removals.push((&chosen.entry, removal));
    }
    let discarded = &stores.discarded;
    let is_staged = chosen.iter().any(is_staged);
    let mut copy = Copy::default();
    let (id, mut file) = discarded.write(&look.project.folder, is_staged, |id, file| {
        copy.keep(look, file, &removals, |number| discarded.place(id, number))
    })?;
    for (number, (entry, removal)) in removals.iter().enumerate() {
        match remove(look, entry, removal, &stores.bin) {
            Ok(kept) => copy.in_bin.extend(kept),
            Err(problem) => {
                // The copy stays if the file cannot come back.
                let own = copy.originals.iter().find(|(own, _)| *own == number);
                own.map_or(Ok(()), |(_, own)| own.put_back(look)).map_err(Problem::System)?;
                if number == 0 {
                    // Windows deletes a file only after its end of use.
                    drop(file);
                    discarded.delete(&id);
                } else {
                    copy.shorten(look, &mut file, number).map_err(system)?;
                }
                return Err(not_discarded(&entry.path, problem));
            }
        }
    }
    copy.finish(look, &mut file).map_err(system)?;
    Ok(id)
}

fn not_discarded(path: &str, problem: Problem) -> Problem {
    match problem {
        Problem::System(text) => Problem::System(format!("{path} is not discarded: {text}")),
        problem => problem,
    }
}

/// The contents of the file with the discarded changes, while the discard is running.
#[derive(Default)]
struct Copy {
    /// The length of the file before the patch of each change.
    starts: Vec<u64>,
    /// The exact copies, each with the number of its change.
    originals: Vec<(usize, Original)>,
    /// The new files and folders that are already in the recycle bin.
    in_bin: Vec<Kept>,
}

impl Copy {
    /// Writes all changes to the file, from which they can come back. `place` returns the path for the
    /// exact copy of the file with a number.
    fn keep(
        &mut self,
        look: &Look,
        file: &mut File,
        removals: &[(&Entry, Removal)],
        place: impl Fn(usize) -> PathBuf,
    ) -> Done {
        for (number, (entry, removal)) in removals.iter().enumerate() {
            let from = match removal {
                // The recycle bin gets the file itself.
                Removal::ToBin { .. } => continue,
                Removal::ToOldName { from } => Some(from.as_str()),
                _ => None,
            };
            let own = Original::keep(look, &entry.path, from, place(number)).map_err(system)?;
            self.originals.extend(own.map(|own| (number, own)));
        }
        originals::compare(look, self.originals.iter_mut().map(|(_, own)| own));
        for (number, (entry, removal)) in removals.iter().enumerate() {
            self.starts.push(file.metadata().map_err(system)?.len());
            if let Some((_, own)) = self.originals.iter().find(|(own, _)| *own == number) {
                note_original(file, own).map_err(system)?;
            }
            write(look, file, entry, removal)?;
        }
        Ok(())
    }

    /// Notes what is in the place of the changes after the discard.
    fn finish(&mut self, look: &Look, file: &mut File) -> io::Result<()> {
        for kept in &self.in_bin {
            note_place(file, kept);
        }
        originals::finish(look, self.originals.iter_mut().map(|(_, own)| own));
        for (_, own) in &self.originals {
            note_original(file, own)?;
        }
        file.sync_all()
    }

    /// Leaves only the first changes in the file, because the discard has stopped after them.
    fn shorten(&mut self, look: &Look, file: &mut File, count: usize) -> io::Result<()> {
        self.originals.retain(|(number, _)| *number < count);
        file.set_len(self.starts[count])?;
        file.seek(SeekFrom::End(0))?;
        self.finish(look, file)
    }
}

/// Writes one change as a patch.
fn write(look: &Look, file: &mut File, entry: &Entry, removal: &Removal) -> Done {
    if let Removal::Lines { patch, .. } = removal {
        return file.write_all(patch).map_err(system);
    }
    if entry.state == ChangeState::NewFolder {
        let line = format!("The folder {} went to the recycle bin\n", entry.path);
        return writeln!(file, "{line}").map_err(system);
    }
    let mut arguments = match entry.area {
        Area::Untracked => vec!["--no-index", "--", "/dev/null"],
        Area::Unstaged => vec!["--"],
        Area::Staged => vec!["--cached", "--"],
    };
    match entry.area {
        Area::Untracked => arguments.push(&entry.path),
        _ => arguments.extend(entry.paths()),
    }
    add_diff(look, file, &arguments)
}

/// Adds the output of a `git diff` to a copy. The repository is trusted, so its filters run here as they
/// do when the patch comes back.
pub fn add_diff(look: &Look, copy: &File, arguments: &[&str]) -> Done {
    let mut git = command(&look.top);
    git.args(PLAIN_DIFF).arg("--binary").args(arguments);
    let output = git.stdout(Stdio::from(copy.try_clone().map_err(system)?)).output();
    let output = output.map_err(system)?;
    // Two files without a repository differ with the code 1.
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(Problem::System(first_line(&output)));
    }
    Ok(())
}

/// Decides how to discard a change, or returns the reason why the editor does not.
fn removal(look: &Look, chosen: &Chosen, entries: &[Entry]) -> Result<Removal, Problem> {
    let Chosen { entry, lines } = chosen;
    let Entry { area, path, state, .. } = entry;
    let refuse = |text: String| Err(Problem::System(text));
    let is_there = |path: &str| fs::symlink_metadata(look.top.join(path)).is_ok();
    let is_staged = *area == Area::Staged;
    match state {
        ChangeState::Conflict { .. } => {
            return refuse(format!(
                "{path} has a merge conflict. Solve it in the file and stage it"
            ));
        }
        ChangeState::Submodule => {
            return refuse(format!("{path} is a submodule. Discard its changes in its own folder"));
        }
        _ => {}
    }
    if let ChangeState::Renamed { from } = state
        && let Some(part) = in_way(look, from)
    {
        return refuse(format!("{part} is no longer a folder. Rename or delete it first"));
    }
    if let Some(part) = in_way(look, path) {
        return refuse(format!("{part} is no longer a folder. Rename or delete it first"));
    }
    if let Some((patch, lines)) = lines {
        let patch = patch.part(path, lines, Direction::Backward).ok_or(Problem::BadChange)?;
        return checked(look, path, patch, is_staged);
    }
    let is_unstaged =
        entries.iter().any(|other| other.area == Area::Unstaged && other.path == *path);
    if is_staged && is_unstaged && is_there(path) {
        // The unstaged changes stay, so only the lines of the staged ones can go away.
        let compared = compare(look, entry)?;
        let patch = compared.divisible().filter(|_| *state == ChangeState::Modified);
        let patch = patch.filter(|patch| patch.diff().notes.is_empty());
        let patch = patch.and_then(|patch| patch.part(path, &patch.all(), Direction::Backward));
        return match patch {
            Some(patch) => checked(look, path, patch, true),
            None => {
                refuse(format!("{path} also has unstaged changes. Discard or stage them first"))
            }
        };
    }
    Ok(match state {
        ChangeState::New | ChangeState::NewFolder => {
            Removal::ToBin { is_staged: *area != Area::Untracked }
        }
        ChangeState::Renamed { from } if is_there(from) => {
            return refuse(format!("{from} exists again as a new file. Rename or delete it first"));
        }
        ChangeState::Renamed { from } => Removal::ToOldName { from: from.clone() },
        ChangeState::Deleted if is_there(path) => {
            return refuse(format!("{path} exists again as a new file. Rename or delete it first"));
        }
        _ if is_staged => Removal::FromCommit,
        _ => Removal::FromIndex,
    })
}

/// Returns the part of a path that is not a folder, although the path is inside of it. Git would delete
/// such a new file to write the old one.
fn in_way<'a>(look: &Look, path: &'a str) -> Option<&'a str> {
    let is_other = |part: &&str| {
        fs::symlink_metadata(look.top.join(part)).is_ok_and(|data| !data.file_type().is_dir())
    };
    path.match_indices('/').map(|(at, _)| &path[..at]).find(is_other)
}

/// Checks that the lines of a patch can go away.
fn checked(look: &Look, name: &str, patch: Vec<u8>, is_staged: bool) -> Result<Removal, Problem> {
    let is_free = apply(look, &["--reverse", "--check"], &patch).is_ok();
    if is_staged && !is_free {
        let text = format!("{name} has unstaged changes beside these. Discard or stage them first");
        return Err(Problem::System(text));
    }
    Ok(Removal::Lines { patch, is_staged })
}

/// Removes one change, or changes nothing except the file itself. Returns the place of a new file or
/// folder in the recycle bin.
fn remove(
    look: &Look,
    entry: &Entry,
    removal: &Removal,
    bin: &Bin,
) -> Result<Option<Kept>, Problem> {
    let restore = |from: &[&str], path: &str| {
        let restore = ["--literal-pathspecs", "restore", "--quiet", "--pathspec-from-file=-"];
        let arguments = [&restore[..], &["--pathspec-file-nul"], from].concat();
        run_on_paths(look, &arguments, std::iter::once(path))
    };
    let from_commit = ["--source=HEAD", "--worktree"];
    let throw_away = || {
        let path = look.top.join(&entry.path);
        if fs::symlink_metadata(&path).is_err() {
            return Ok(None);
        }
        bin.put(&path).map(Some).map_err(Problem::System)
    };
    let get_back = |kept: &Option<Kept>| kept.as_ref().map_or(Ok(()), Bin::restore);
    match removal {
        Removal::FromIndex => restore(&["--worktree"], &entry.path)?,
        Removal::FromCommit => {
            // The index changes last, because the filter of a file can fail.
            restore(&from_commit, &entry.path)?;
            restore(&["--source=HEAD", "--staged"], &entry.path)?;
        }
        Removal::ToBin { is_staged } => {
            let kept = throw_away()?;
            if *is_staged && let Err(problem) = unstage(look, entry.paths()) {
                get_back(&kept).map_err(Problem::System)?;
                return Err(problem);
            }
            return Ok(kept);
        }
        Removal::ToOldName { from } => {
            let is_staged = entry.area == Area::Staged;
            restore(if is_staged { &from_commit } else { &["--worktree"] }, from)?;
            let mut kept = None;
            let mut rest = || {
                kept = throw_away()?;
                if is_staged {
                    return unstage(look, entry.paths());
                }
                // The index only has a note that the new name belongs to Git.
                unstage(look, std::iter::once(entry.path.as_str()))
            };
            if let Err(problem) = rest() {
                get_back(&kept).map_err(Problem::System)?;
                let _ = fs::remove_file(look.top.join(from));
                return Err(problem);
            }
        }
        Removal::Lines { patch, is_staged } => {
            apply(look, &["--reverse"], patch)?;
            if *is_staged {
                apply(look, &["--cached", "--reverse"], patch)?;
            }
        }
    }
    Ok(None)
}
