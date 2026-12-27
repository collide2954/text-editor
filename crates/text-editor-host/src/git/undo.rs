//! Brings discarded changes back.
//!
//! All checks come before the first change. If one of the files is different now, nothing changes. Git
//! applies a patch only where the lines around it are still the same, and never over an existing file.

use std::fs;
use std::path::Path;
use std::process::Stdio;

use text_editor_protocol::{Discard, Problem};

use super::arrange::{Stores, apply};
use super::discarded::Record;
use super::look::Look;
use super::originals::{self, NoFit, Original};
use super::patch::quoted;
use super::run_with_input;
use crate::bin::{Bin, Kept};
use crate::files::system;
use crate::work::is_there;

/// Returns the last discard of the repository that is not back yet.
pub fn last(look: &Look, stores: &Stores) -> Result<Option<Discard>, Problem> {
    let id = stores.discarded.last(&look.project.folder);
    id.map(|id| describe(look, id, stores)).transpose()
}

/// Returns the names of the files in a discard, and its age.
pub fn describe(look: &Look, id: String, stores: &Stores) -> Result<Discard, Problem> {
    let record = read(stores, &id)?;
    let mut paths = names(look, &record.patches.concat());
    paths.extend(without_patch(look, &record).map(|own| own.path.clone()));
    for own in record.in_bin.iter().filter_map(|kept| relative(look, kept)) {
        if !paths.contains(&own) {
            paths.push(own);
        }
    }
    Ok(Discard { id, paths, age: record.age.as_secs() })
}

/// Whether an undo would change nothing, because Git has changed none of the files.
pub fn is_unused(look: &Look, id: &str, stores: &Stores) -> Result<bool, Problem> {
    let record = read(stores, id)?;
    Ok(record.patches.is_empty() && without_patch(look, &record).next().is_none())
}

/// Brings the changes of a discard back, and returns the names of their files.
pub fn bring_back(look: &Look, id: &str, stores: &Stores) -> Result<Vec<String>, Problem> {
    let record = read(stores, id)?;
    let refuse = |reason: String, place: &Path| {
        let reason = format!("{reason}, so the old text does not fit");
        let place = place.display();
        let output = format!("The old text stays here for 30 days after the discard:\n\n{place}");
        Err(Problem::GitFailed { reason, output, is_clear: false })
    };
    // The file in the recycle bin is exactly the old one. The patch only replaces a missing one.
    let (from_bin, gone): (Vec<_>, Vec<_>) =
        record.in_bin.iter().partition(|kept| is_there(&kept.held));
    let has_patch = |kept: &Kept| {
        let name = relative(look, kept);
        name.is_some_and(|name| record.patches.iter().any(|patch| is_of(patch, &name)))
    };
    if let Some(kept) = gone.into_iter().find(|kept| !has_patch(kept)) {
        let name = relative(look, kept).unwrap_or_default();
        let name = name.trim_end_matches('/');
        return Err(Problem::System(format!("{name} is no longer in the recycle bin")));
    }
    let names_in_bin: Vec<_> = from_bin.iter().filter_map(|kept| relative(look, kept)).collect();
    let taken = from_bin.iter().zip(&names_in_bin).find(|(kept, _)| is_there(&kept.path));
    if let Some((_, name)) = taken {
        return refuse(format!("{} exists again", name.trim_end_matches('/')), &record.path);
    }
    // An exact copy brings the old file back. If the file has changed since the discard, the patch changes
    // it, unless a filter hides a part of the old or the new text. After an abort, the texts are merged.
    let (exact, others): (Vec<_>, Vec<_>) =
        record.originals.iter().partition(|own| own.is_unchanged(look));
    let own_only: Vec<_> = without_patch(look, &record).map(|own| own.path.clone()).collect();
    let texts = match texts(look, &record, others) {
        Ok(texts) => texts,
        Err(own) => {
            let held = own.held.as_deref().filter(|held| is_there(held));
            let place = held.unwrap_or(&record.path);
            return refuse(format!("{} is different now", own.path), place);
        }
    };
    let is_in_bin = |patch: &&Vec<u8>| names_in_bin.iter().any(|name| is_of(patch, name));
    let is_exact = |patch: &&Vec<u8>| {
        exact.iter().any(|own| is_from(patch, own.from.as_deref().unwrap_or(&own.path), &own.path))
    };
    let is_on_disk = |patch: &&Vec<u8>| !is_in_bin(patch) && !is_exact(patch);
    let joined = |wanted: &dyn Fn(&&Vec<u8>) -> bool| -> Vec<u8> {
        record.patches.iter().filter(wanted).flatten().copied().collect()
    };
    let on_disk = joined(&is_on_disk);
    let in_index = if record.is_staged { record.patches.concat() } else { Vec::new() };
    let fits = |patch: &[u8], is_on_disk: bool| {
        (!is_on_disk || apply(look, &["--check"], patch).is_ok())
            && (!record.is_staged || apply(look, &["--cached", "--check"], patch).is_ok())
    };
    let is_whole = apply(look, &["--check"], &on_disk).is_ok()
        && apply(look, &["--cached", "--check"], &in_index).is_ok();
    if !is_whole {
        let other = record.patches.iter().find(|patch| !fits(patch, is_on_disk(patch)));
        let name = other.map_or_default(|patch| names(look, patch).concat());
        let is_new = other.is_some_and(|patch| is_new(patch)) && is_there(&look.top.join(&name));
        let reason = if is_new { "exists again" } else { "is different now" };
        return refuse(format!("{name} {reason}"), &record.path);
    }
    apply(look, &["--cached"], &in_index)?;
    if let Err(problem) = apply(look, &[], &on_disk) {
        apply(look, &["--cached", "--reverse"], &in_index)?;
        return Err(problem);
    }
    let get_back = |own: &&Original| {
        own.bring_back(look).map_err(|error| partly(&format!("{}: {error}", own.path)))
    };
    exact.iter().try_for_each(get_back)?;
    for (own, text) in texts {
        let written = originals::replace(&look.top.join(&own.path), &text);
        written.map_err(|error| partly(&format!("{}: {error}", own.path)))?;
    }
    from_bin.into_iter().try_for_each(restore)?;
    stores.discarded.finish(id).map_err(system)?;
    let mut paths = names(look, &joined(&|patch| !is_in_bin(patch)));
    paths.extend(own_only);
    paths.extend(names_in_bin);
    Ok(paths)
}

/// Returns the text of each file that is not complete after its patch, or the first file whose old text does
/// not fit.
fn texts<'a>(
    look: &Look,
    record: &Record,
    changed: Vec<&'a Original>,
) -> Result<Vec<(&'a Original, Vec<u8>)>, &'a Original> {
    let is_file = |path: &&str| look.top.join(path).is_file();
    let files = changed.iter().map(|own| own.path.as_str()).filter(is_file);
    let converted = originals::converted(look, &files.collect::<Vec<_>>());
    let mut texts = Vec::new();
    for own in changed {
        // Git has left such a file as it was.
        if own.before.is_some() && !is_in_patches(record, own) && own.is_back(look) {
            continue;
        }
        let text = own.after_patch(look, !converted.contains(&own.path.as_str()));
        texts.extend(text.map_err(|NoFit| own)?.map(|text| (own, text)));
    }
    Ok(texts)
}

/// Returns the changed files whose changes Git does not see, because a filter hides them.
fn without_patch<'a>(look: &Look, record: &'a Record) -> impl Iterator<Item = &'a Original> {
    let is_own = |own: &&Original| own.before.is_some() && !is_in_patches(record, own);
    record.originals.iter().filter(is_own).filter(|own| !own.is_back(look))
}

fn is_in_patches(record: &Record, own: &Original) -> bool {
    let from = own.from.as_deref().unwrap_or(&own.path);
    record.patches.iter().any(|patch| is_from(patch, from, &own.path))
}

/// Moves a file or a folder out of the recycle bin.
fn restore(kept: &Kept) -> Result<(), Problem> {
    let folder = kept.path.parent().map_or(Ok(()), fs::create_dir_all);
    let result = folder.map_err(|error| error.to_string()).and_then(|()| Bin::restore(kept));
    result.map_err(|error| partly(&error))
}

fn partly(error: &str) -> Problem {
    Problem::System(format!("Only some of the changes are back. {error}"))
}

fn read(stores: &Stores, id: &str) -> Result<Record, Problem> {
    stores.discarded.read(id).ok_or(Problem::BadChange)?.map_err(system)
}

/// Returns the path of a file or a folder in the recycle bin relative to the top folder. A folder
/// ends with a slash.
fn relative(look: &Look, kept: &Kept) -> Option<String> {
    let path = kept.path.strip_prefix(&look.top).ok()?;
    let names: Option<Vec<_>> = path.iter().map(|name| name.to_str()).collect();
    let end = if kept.held.is_dir() { "/" } else { "" };
    Some(names?.join("/") + end)
}

/// Whether a patch creates or changes the file with this name.
fn is_of(patch: &[u8], name: &str) -> bool {
    is_from(patch, name, name)
}

/// Whether a patch is for a file with this old and this new name.
fn is_from(patch: &[u8], old: &str, name: &str) -> bool {
    let line = format!("diff --git {} {}\n", quoted("a/", old), quoted("b/", name));
    patch.starts_with(line.as_bytes())
}

fn is_new(patch: &[u8]) -> bool {
    let mut lines = patch.split(|byte| *byte == b'\n').take(3);
    lines.any(|line| line.starts_with(b"new file mode "))
}

/// Returns the new names of the files in a patch.
fn names(look: &Look, patch: &[u8]) -> Vec<String> {
    let mut git = look.command();
    git.args(["apply", "--numstat", "-z", "-"]).stderr(Stdio::null());
    let list = run_with_input(&mut git, patch.to_vec()).unwrap_or_default();
    let list = String::from_utf8_lossy(&list);
    let names = list.split('\0').filter_map(|entry| entry.splitn(3, '\t').nth(2));
    names.map(str::to_owned).collect()
}
