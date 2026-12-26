use std::path::Path;
use std::process::Command;
use std::{env, fs};

use crate::grammar::Result;

/// The files for Git itself, such as `.gitignore` and `.github`, in every folder.
const EXCLUDED: [&str; 2] = [":(exclude,glob)**/.git*", ":(exclude,glob)**/.git*/**"];

/// Writes the files of the last commit into a zip file, without the history and the files for Git.
/// Ignored files are not in a commit, so they are not in the zip file either.
pub fn pack(root: &Path, out: &Path) -> Result<String> {
    let folder = format!("text-editor-{}", env!("CARGO_PKG_VERSION"));
    let prefix = format!("--prefix={folder}/");
    // For a commit, but not for its tree, Git writes the hash of the commit into the zip file. For a
    // tree, it gives all files the current time, so the same commit would not give the same file.
    let time = git(root, &["log", "-1", "--format=--mtime=@%ct"])?;
    let time = String::from_utf8_lossy(&time);
    let archive = ["archive", "--format=zip", time.trim(), &prefix, "HEAD^{tree}", "--", "."];
    let bytes = git(root, &[&archive[..], &EXCLUDED].concat())?;
    let has_changes = !git(root, &["status", "--porcelain"])?.is_empty();
    let path = out.join(folder + ".zip");
    fs::create_dir_all(out)?;
    fs::write(&path, bytes)?;
    let note = if has_changes { ", without the changes that are not committed" } else { "" };
    Ok(format!("{}{note}", path.display()))
}

/// Runs Git and returns its output.
fn git(root: &Path, arguments: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git").args(arguments).current_dir(root).output();
    let output = output.map_err(|error| format!("git cannot run: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_source_is_packed_without_the_files_for_git() {
        let folder = tempfile::tempdir().unwrap();
        let (root, out) = (folder.path().join("root"), folder.path().join("a/out"));
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        for name in ["a b.rs", "c/.hidden", "c/git.rs", "secret", "c/secret"] {
            write(name, "text");
        }
        for name in [".gitattributes", ".github/workflows/d.yml", "c/.gitkeep", "c/.github/e"] {
            write(name, "");
        }
        write(".gitignore", "secret\n");
        let run = |line: &str| git(&root, &line.split(' ').collect::<Vec<_>>()).unwrap();
        run("init --quiet");
        run("add --all");
        run("-c user.name=A -c user.email=a@example.com -c commit.gpgsign=false commit -qm B");

        let name = format!("text-editor-{}", env!("CARGO_PKG_VERSION"));
        let path = out.join(format!("{name}.zip"));
        assert_eq!(pack(&root, &out).unwrap(), path.display().to_string());
        // The names in a zip file are not compressed.
        let zip = fs::read(&path).unwrap();
        let has = |part: &str| zip.windows(part.len()).any(|bytes| bytes == part.as_bytes());
        for file in ["a b.rs", "c/.hidden", "c/git.rs"] {
            assert!(has(&format!("{name}/{file}")), "{file}");
        }
        let commit = String::from_utf8(run("rev-parse HEAD")).unwrap();
        for part in [".git", "secret", commit.trim()] {
            assert!(!has(part), "{part}");
        }

        // The first file has the time of the commit, also a second later.
        thread::sleep(Duration::from_millis(1100));
        write("a b.rs", "changed");
        assert!(pack(&root, &out).unwrap().ends_with("not committed"));
        assert_eq!(fs::read(&path).unwrap(), zip);
        assert!(pack(folder.path(), &out).is_err());
    }
}
