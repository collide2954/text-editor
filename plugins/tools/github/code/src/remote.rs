//! The repository on GitHub that a project belongs to, from the files of Git.

use std::fmt;

const HOST: &str = "github.com";

/// The name of a repository, such as `rust-lang/rust`. Both parts are safe in an address.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// Reads a name such as `rust-lang/rust`, or the address of a repository on GitHub.
    pub fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        Self::of_path(text).or_else(|| Self::of_address(text))
    }

    /// Reads the address of a remote. Git accepts `https://`, `ssh://` and `user@host:path`.
    fn of_address(address: &str) -> Option<Self> {
        let (host, path) = match address.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            None => address.split_once(':').or_else(|| address.split_once('/'))?,
        };
        let host = host.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
        let is_known = [HOST, "www.github.com", "ssh.github.com"].contains(&&*host);
        let mut parts = path.trim_matches('/').split('/');
        let (owner, name) = (parts.next()?, parts.next()?);
        // An address of the website can continue with a page, such as `/issues`.
        Self::of_path(&format!("{owner}/{name}")).filter(|_| is_known)
    }

    fn of_path(path: &str) -> Option<Self> {
        let (owner, name) = path.split_once('/')?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        let is_safe = |part: &str| {
            let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
            part.bytes().all(is_part) && !part.bytes().all(|byte| byte == b'.')
        };
        let is_valid = is_safe(owner) && is_safe(name) && owner != HOST;
        is_valid.then(|| Self { owner: owner.to_owned(), name: name.to_owned() })
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Returns the repositories of the remotes in a Git configuration. The one that a fork comes from is
/// first, because it has the issues, and then the one with the name `origin`.
pub fn remotes(configuration: &str) -> Vec<Repository> {
    let mut found: Vec<(String, Repository)> = Vec::new();
    let mut remote = None;
    for line in configuration.lines().map(str::trim) {
        if line.starts_with('[') {
            let name = line.strip_prefix("[remote \"").and_then(|rest| rest.split_once('"'));
            remote = name.map(|(name, _)| name.to_owned());
        } else if let (Some(name), Some((key, value))) = (&remote, line.split_once('='))
            && key.trim().eq_ignore_ascii_case("url")
            && let Some(repository) = Repository::of_address(value.trim().trim_matches('"'))
            && !found.iter().any(|(_, other)| *other == repository)
        {
            found.push((name.clone(), repository));
        }
    }
    found.sort_by_key(|(name, _)| match name.as_str() {
        "upstream" => 0,
        "origin" => 1,
        _ => 2,
    });
    found.into_iter().map(|(_, repository)| repository).collect()
}

/// Returns the name of the current branch from the file `HEAD` of Git.
pub fn branch(head: &str) -> Option<&str> {
    head.trim().strip_prefix("ref: refs/heads/")
}
