//! The current branch and the branches on servers, as far as they are known without a connection.

use text_editor_protocol::{RemoteBranch, Remotes, Target};

use super::look::Look;

/// The folder of the references that Git keeps for the branches on servers.
const KNOWN: &str = "refs/remotes/";

impl Look {
    /// Returns the current branch and its last commit.
    pub fn current(&self) -> (Option<String>, Option<String>) {
        let line = |arguments: &[&str]| Some(self.git(arguments).ok()?.trim_end().to_owned());
        (
            line(&["symbolic-ref", "--quiet", "--short", "HEAD"]),
            line(&["rev-parse", "--verify", "--quiet", "HEAD"]),
        )
    }

    pub fn setting(&self, name: &str) -> Option<String> {
        let value = self.git(&["config", "--get", name]).ok()?;
        Some(value.strip_suffix('\n').unwrap_or(&value).to_owned())
    }

    /// Returns the names of the remotes. The first one is the one for a new branch.
    pub fn remotes(&self, branch: Option<&str>) -> Result<Vec<String>, String> {
        let names = self.git(&["remote"])?;
        let mut names: Vec<_> = names.lines().map(str::to_owned).collect();
        let own = branch.and_then(|branch| self.setting(&format!("branch.{branch}.pushRemote")));
        let first = own.or_else(|| self.setting("remote.pushDefault"));
        let first = first.filter(|first| names.contains(first)).unwrap_or_else(|| "origin".into());
        names.sort_by_key(|name| *name != first);
        Ok(names)
    }

    /// Returns the number of commits that only one or only the other version has.
    pub fn distance(&self, one: &str, other: &str) -> Option<(u64, u64)> {
        let range = format!("{one}...{other}");
        let counts = self.git(&["rev-list", "--left-right", "--count", &range, "--"]).ok()?;
        let (one, other) = counts.trim_end().split_once('\t')?;
        Some((one.parse().ok()?, other.parse().ok()?))
    }

    /// Returns the known branches on servers with their last commits. A name such as `origin/HEAD`,
    /// which only stands for another branch, is left out.
    pub fn known(&self) -> Result<Vec<(String, String)>, String> {
        let format = "--format=%(refname)%00%(objectname)%00%(symref)";
        let list = self.git(&["for-each-ref", format, KNOWN])?;
        let own = |line: &str| {
            let (name, commit) = line.strip_suffix('\0')?.split_once('\0')?;
            Some((name.strip_prefix(KNOWN)?.to_owned(), commit.to_owned()))
        };
        Ok(list.lines().filter_map(own).collect())
    }
}

/// Returns what the questions of a push, a fetch and a pull need.
pub fn remotes(look: &Look) -> Result<Remotes, String> {
    let (branch, commit) = look.current();
    let names = look.remotes(branch.as_deref())?;
    let known = look.known()?;
    let target = |name: RemoteBranch| {
        let own = name.to_string();
        let last = known.iter().find(|(other, _)| *other == own).map(|(_, commit)| commit.clone());
        let distance = last.as_ref().zip(commit.as_ref());
        let distance = distance.and_then(|(last, commit)| look.distance(commit, last));
        Target { name, commit: last, distance }
    };
    let upstream = branch.as_deref().and_then(|branch| followed(look, branch));
    let branches: Vec<_> = known.iter().filter_map(|(name, _)| split(&names, name)).collect();
    // The names begin with the remote that a setting chooses for each push.
    let own_remote = upstream.as_ref().filter(|_| !has_push_remote(look, branch.as_deref()));
    let remote = own_remote.map(|own| &own.remote).or(names.first());
    let push = remote.zip(branch.as_ref());
    let push = push
        .map(|(remote, branch)| RemoteBranch { remote: remote.clone(), branch: branch.clone() });
    let push = push.filter(|push| Some(push) != upstream.as_ref());
    let (upstream, push) = (upstream.map(target), push.map(target));
    Ok(Remotes { branch, commit, names, upstream, push, branches })
}

/// Whether a setting names the remote for a push.
fn has_push_remote(look: &Look, branch: Option<&str>) -> bool {
    let own = branch.and_then(|branch| look.setting(&format!("branch.{branch}.pushRemote")));
    own.or_else(|| look.setting("remote.pushDefault")).is_some()
}

/// Returns the branch on a server that a branch follows.
fn followed(look: &Look, branch: &str) -> Option<RemoteBranch> {
    let format = "--format=%(upstream:remotename)%00%(upstream:remoteref)%00";
    // Without a wildcard, the pattern matches only this branch.
    let line = look.git(&["for-each-ref", format, &format!("refs/heads/{branch}")]).ok()?;
    let mut parts = line.split('\0');
    let (remote, name) = (parts.next()?, parts.next()?.strip_prefix("refs/heads/")?);
    // The remote `.` is this repository.
    let is_server = !remote.is_empty() && remote != ".";
    is_server.then(|| RemoteBranch { remote: remote.into(), branch: name.into() })
}

/// Splits a name such as `origin/main`. The name of a remote can also contain a slash.
pub fn split(remotes: &[String], name: &str) -> Option<RemoteBranch> {
    let own = remotes.iter().filter_map(|remote| {
        let branch = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
        Some(RemoteBranch { remote: remote.clone(), branch: branch.to_owned() })
    });
    own.max_by_key(|own| own.remote.len())
}
