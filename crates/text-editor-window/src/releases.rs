use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use text_editor_plugin::{Head, LONGEST_PACKAGE, Package, Version, file_name, sha256, unhex};
use ureq::http::{HeaderMap, StatusCode, Uri};
use ureq::{Agent, Error};

/// URL of the release list, which contains every plugin. No setting changes it.
const RELEASES: &str = "https://api.github.com/repos/collide2954/text-editor/releases";
const PAGE: usize = 100;
const PAGES: usize = 20;
/// Maximum number of releases of a plugin that are checked for compatibility.
const TRIES: usize = 20;
const REDIRECTS: usize = 5;
const LONGEST_LIST: usize = 16 * 1024 * 1024;
const LONGEST_TEXT: usize = 64 * 1024;
const CONNECT: Duration = Duration::from_secs(10);
const REQUEST: Duration = Duration::from_secs(60);
const VISIT: Duration = Duration::from_secs(120);

type Result<T> = std::result::Result<T, String>;

/// The reason why a request to GitHub failed.
struct Failure {
    text: String,
    /// Whether the next request would fail for the same reason.
    is_general: bool,
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self { text, is_general: false }
    }
}

impl From<Failure> for String {
    fn from(failure: Failure) -> Self {
        failure.text
    }
}

/// The URL of the release list, and a filter for the URLs that the editor is allowed to request.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    releases: &'a str,
    allows: fn(&Uri) -> bool,
}

impl Source<'_> {
    pub const GITHUB: Self = Source { releases: RELEASES, allows: is_github };
}

fn is_github(address: &Uri) -> bool {
    let host = address.host().unwrap_or_default();
    address.scheme_str() == Some("https")
        && (["api.github.com", "github.com"].contains(&host)
            || host.ends_with(".githubusercontent.com"))
}

/// A release in the format of the GitHub API.
#[derive(Debug, Deserialize)]
struct Listed {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// The SHA-256 of the file. Old releases do not have it.
    digest: Option<String>,
}

/// A release of a plugin that is compatible with this editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub version: Version,
    package: Asset,
    sums: Asset,
}

/// The newest compatible release, and the reason why a newer one cannot be used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Newest {
    pub release: Option<Release>,
    pub misfit: Option<String>,
}

/// A series of requests to GitHub with a common timeout.
pub struct Visit<'a> {
    source: Source<'a>,
    agent: Agent,
    until: Instant,
    listed: Vec<Listed>,
}

impl<'a> Visit<'a> {
    pub fn new(source: Source<'a>) -> Self {
        // `get` follows the redirects, because it checks each URL first.
        let config = Agent::config_builder().max_redirects(0).user_agent("text-editor");
        // As an error, a response would not have its headers.
        let config = config.http_status_as_error(false).timeout_connect(Some(CONNECT));
        let agent = config.build().new_agent();
        Self { source, agent, until: Instant::now() + VISIT, listed: Vec::new() }
    }

    /// Downloads the list of all releases.
    pub fn list(&mut self) -> Result<()> {
        for page in 1..=PAGES {
            let address = format!("{}?per_page={PAGE}&page={page}", self.source.releases);
            let listed: Vec<Listed> = self.json(&address)?;
            let is_last = listed.len() < PAGE;
            self.listed.extend(listed);
            if is_last {
                break;
            }
        }
        Ok(())
    }

    /// Returns the newest compatible release of a plugin from the downloaded list.
    pub fn newest(&self, id: &str) -> Result<Newest> {
        let released = self.listed.iter().filter(|listed| !listed.draft && !listed.prerelease);
        let mut found: Vec<_> = released
            .filter_map(|listed| {
                let version = listed.tag_name.strip_prefix(id)?.strip_prefix("-v")?;
                Some((Version::parse(version).ok()?, listed))
            })
            .filter(|(version, _)| version.pre.is_empty())
            .collect();
        found.sort_by(|(one, _), (other, _)| other.cmp(one));
        let mut newest = Newest::default();
        for (version, Listed { assets, .. }) in found.into_iter().take(TRIES) {
            let asset = |name: &str| assets.iter().find(|asset| asset.name == name).cloned();
            let package = asset(&file_name(id, &version));
            let (Some(manifest), Some(package), Some(sums)) =
                (asset("plugin.toml"), package, asset("SHA256SUMS"))
            else {
                continue;
            };
            let misfit = match self.head(&manifest, id, &version) {
                Ok(head) => head.misfit(),
                Err(failure) if failure.is_general => return Err(failure.text),
                Err(Failure { text, .. }) => Some(format!("{id} {version} cannot be used: {text}")),
            };
            if let Some(misfit) = misfit {
                newest.misfit.get_or_insert(misfit);
                continue;
            }
            newest.release = Some(Release { id: id.to_owned(), version, package, sums });
            break;
        }
        Ok(newest)
    }

    fn head(
        &self,
        manifest: &Asset,
        id: &str,
        version: &Version,
    ) -> std::result::Result<Head, Failure> {
        let head = Head::read(&self.text(manifest)?)?;
        if head.id != id || head.version != *version {
            return Err("its plugin.toml is for a different plugin or version".into());
        }
        Ok(head)
    }

    /// Downloads a package and verifies its checksums.
    pub fn load(&self, release: &Release) -> Result<(Package, Vec<u8>)> {
        let Release { id, version, package, sums } = release;
        let sums = self.text(sums)?;
        let sum = sums.lines().find_map(|line| {
            let (sum, name) = line.split_once("  ")?;
            (name == package.name).then_some(sum)
        });
        let sum = sum.and_then(unhex).ok_or("the release lacks a checksum for its package")?;
        let bytes = self.get(&package.browser_download_url, LONGEST_PACKAGE)?;
        let digest = package.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:"));
        let hash = sha256(&bytes);
        if hash != sum || digest.is_some_and(|digest| unhex(digest) != Some(hash)) {
            return Err("the download does not match its checksum".into());
        }
        let read = Package::read(&bytes)?;
        if read.manifest.id != *id || read.manifest.version != *version {
            return Err("the package is for a different plugin or version".into());
        }
        Ok((read, bytes))
    }

    fn json<T: DeserializeOwned>(&self, address: &str) -> Result<T> {
        let bytes = self.get(address, LONGEST_LIST)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| "the release list from GitHub is not valid".into())
    }

    fn text(&self, asset: &Asset) -> std::result::Result<String, Failure> {
        let bytes = self.get(&asset.browser_download_url, LONGEST_TEXT)?;
        String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", asset.name).into())
    }

    fn get(&self, address: &str, limit: usize) -> std::result::Result<Vec<u8>, Failure> {
        let mut address = address.to_owned();
        for _ in 0..=REDIRECTS {
            let uri: Uri = address.parse().map_err(|_| "GitHub sent an invalid URL")?;
            if !(self.source.allows)(&uri) {
                let host = uri.host().unwrap_or("an unknown host");
                return Err(
                    format!("the download URL points to {host}, which is not GitHub").into()
                );
            }
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Failure { text: SLOW.into(), is_general: true });
            }
            let request = self.agent.get(uri).config().timeout_global(Some(left.min(REQUEST)));
            let mut response = request.build().call().map_err(|error| failure(&error))?;
            if response.status().is_client_error() || response.status().is_server_error() {
                return Err(refusal(response.status(), response.headers()));
            }
            if !response.status().is_redirection() {
                let body = response.body_mut().with_config().limit(limit as u64);
                return body.read_to_vec().map_err(|error| failure(&error));
            }
            let next = response.headers().get("location").and_then(|next| next.to_str().ok());
            next.ok_or("GitHub sent an invalid redirect")?.clone_into(&mut address);
        }
        Err("GitHub sent too many redirects".into())
    }
}

const SLOW: &str = "GitHub did not respond in time";

/// Returns the failure for a response with an error status. GitHub also refuses a request with the
/// status 403 for other reasons than its rate limit.
fn refusal(status: StatusCode, headers: &HeaderMap) -> Failure {
    let has_none_left = headers.get("x-ratelimit-remaining").is_some_and(|left| left == "0");
    let is_limit =
        status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN && has_none_left;
    let text = if is_limit {
        "the rate limit of GitHub is reached, so try again in an hour".into()
    } else {
        format!("GitHub returned HTTP error {}", status.as_u16())
    };
    let is_general = is_limit || status == StatusCode::FORBIDDEN || status.is_server_error();
    Failure { text, is_general }
}

fn failure(error: &Error) -> Failure {
    let is_general = !matches!(error, Error::BodyExceedsLimit(_));
    Failure { text: explain(error), is_general }
}

fn explain(error: &Error) -> String {
    match error {
        Error::HostNotFound | Error::ConnectionFailed | Error::Io(_) => {
            "there is no connection to GitHub".into()
        }
        Error::Timeout(_) | Error::BodyStalled => SLOW.into(),
        Error::BodyExceedsLimit(_) => "the response from GitHub is too large".into(),
        other => format!("the connection to GitHub failed: {other}"),
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{Shutdown, TcpListener};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use serde_json::{Value, json};
    use text_editor_plugin::hex;

    use super::*;
    use crate::shelf::tests::plugin;

    /// A release that nobody can download.
    pub fn release(id: &str, version: &str) -> Release {
        let asset =
            Asset { name: String::new(), browser_download_url: String::new(), digest: None };
        let (id, version) = (id.to_owned(), version.parse().unwrap());
        Release { id, version, package: asset.clone(), sums: asset }
    }

    /// A server on this computer in the place of GitHub.
    pub struct Server {
        pub address: String,
        files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
        /// The lines of all requests.
        pub heard: Arc<Mutex<Vec<String>>>,
        listed: Vec<Value>,
    }

    impl Server {
        pub fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let files = Arc::new(Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
            let heard = Arc::new(Mutex::new(Vec::new()));
            let (own_files, own_heard) = (Arc::clone(&files), Arc::clone(&heard));
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                    let lines: Vec<_> =
                        lines.map_while(|line| line.ok().filter(|line| !line.is_empty())).collect();
                    let path = lines.first().and_then(|line| line.split(' ').nth(1));
                    let answer = path.and_then(|path| own_files.lock().unwrap().get(path).cloned());
                    let missing = || {
                        b"HTTP/1.1 404 No\r\nconnection: close\r\ncontent-length: 0\r\n\r\n"
                            .to_vec()
                    };
                    own_heard.lock().unwrap().extend(lines);
                    let _ = stream.write_all(&answer.unwrap_or_else(missing));
                    let _ = stream.shutdown(Shutdown::Write);
                }
            });
            let server = Self { address, files, heard, listed: Vec::new() };
            server.list();
            server
        }

        pub fn source(&self) -> Source<'_> {
            Source { releases: &self.address, allows: |uri| uri.host() == Some("127.0.0.1") }
        }

        /// A source that outlives the server, for a thread.
        pub fn kept_source(&self) -> Source<'static> {
            Source { releases: self.address.clone().leak(), ..self.source() }
        }

        pub fn answer(&self, path: &str, answer: &str, body: &[u8]) {
            let mut bytes = format!(
                "HTTP/1.1 {answer}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            bytes.extend(body);
            self.files.lock().unwrap().insert(path.into(), bytes);
        }

        fn list(&self) {
            for (page, listed) in self.listed.chunks(PAGE).chain([&[][..]]).enumerate() {
                let path = format!("/?per_page={PAGE}&page={}", page + 1);
                self.answer(&path, "200 OK", Value::from(listed).to_string().as_bytes());
            }
        }

        fn asset(&self, tag: &str, name: &str, body: &[u8]) -> Value {
            let path = format!("/{tag}/{name}");
            self.answer(&path, "200 OK", body);
            json!({
                "name": name,
                "browser_download_url": format!("{}{path}", self.address),
                "digest": format!("sha256:{}", hex(&sha256(body))),
            })
        }

        /// Puts a release at the start of the list, as GitHub does. The changes come last.
        pub fn release(&mut self, id: &str, version: &str, interface: &str) -> &mut Value {
            let tag = format!("{id}-v{version}");
            let (_, bytes) = plugin(id, version);
            let name = format!("{id}-{version}.tar.gz");
            let manifest =
                format!("id = '{id}'\nversion = '{version}'\ninterface = '{interface}'\nnew = 1");
            let sums = format!("{}  {name}\n", hex(&sha256(&bytes)));
            let assets = [
                self.asset(&tag, &name, &bytes),
                self.asset(&tag, "plugin.toml", manifest.as_bytes()),
                self.asset(&tag, "SHA256SUMS", sums.as_bytes()),
            ];
            let release = json!({
                "tag_name": tag, "draft": false, "prerelease": false, "assets": assets, "body": "é",
            });
            self.listed.insert(0, release);
            self.list();
            &mut self.listed[0]
        }

        /// Changes the newest release.
        fn change(&mut self, change: impl Fn(&mut Value)) {
            change(&mut self.listed[0]);
            self.list();
        }
    }

    fn newest(server: &Server) -> Newest {
        let mut visit = Visit::new(server.source());
        visit.list().unwrap();
        visit.newest("a").unwrap()
    }

    fn version(newest: &Newest) -> String {
        newest.release.as_ref().map_or_default(|release| release.version.to_string())
    }

    fn load(server: &Server) -> Result<(Package, Vec<u8>)> {
        Visit::new(server.source()).load(&newest(server).release.unwrap())
    }

    #[test]
    fn the_newest_version_that_fits_is_found() {
        let mut server = Server::start();
        assert_eq!(version(&newest(&server)), "");
        server.release("a", "1.10.0", "^1.0");
        server.release("a", "1.9.0", "^1.0");
        server.release("a-b", "4.0.0", "^1.0");
        server.release("a", "2.0.0", "^2.0");
        server.release("a", "3.0.0-beta", "^1.0");
        server.release("a", "4.0.0", "^1.0");
        server.change(|release| release["draft"] = true.into());
        server.release("a", "5.0.0", "^1.0");
        server.change(|release| release["prerelease"] = true.into());
        let found = newest(&server);
        assert_eq!(version(&found), "1.10.0");
        assert!(found.misfit.unwrap().starts_with("a 2.0.0 requires plugin interface ^2"));
        assert_eq!(load(&server).unwrap().1, plugin("a", "1.10.0").1);
    }

    #[test]
    fn a_broken_release_does_not_hide_the_one_before() {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        server.release("a", "1.1.0", "1");
        let manifest = "/a-v1.1.0/plugin.toml";
        for (answer, body, reason) in [
            ("200 OK", &b"\xff"[..], "plugin.toml is not UTF-8 text"),
            ("200 OK", b"id = 1", "invalid type"),
            ("200 OK", &vec![b' '; LONGEST_TEXT + 1], "is too large"),
            ("404 No", b"", "HTTP error 404"),
        ] {
            server.answer(manifest, answer, body);
            let newest = newest(&server);
            assert_eq!(version(&newest), "1.0.0");
            let misfit = newest.misfit.unwrap();
            assert!(misfit.starts_with("a 1.1.0 cannot be used: "), "{misfit}");
            assert!(misfit.contains(reason), "{misfit}");
        }
        for answer in ["403 Forbidden", "429 Too Many Requests", "500 Error"] {
            server.answer(manifest, answer, b"");
            let mut visit = Visit::new(server.source());
            visit.list().unwrap();
            assert!(visit.newest("a").is_err(), "{answer}");
        }
    }

    #[test]
    fn a_long_list_has_pages() {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        for _ in 0..PAGE {
            server.listed.insert(
                0,
                json!({
                    "tag_name": "v0.1.0", "draft": false, "prerelease": false, "assets": [],
                }),
            );
        }
        server.list();
        assert_eq!(version(&newest(&server)), "1.0.0");
    }

    #[test]
    fn a_wrong_download_is_refused() {
        let wrong = "the download does not match its checksum";
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        server.answer("/a-v1.0.0/a-1.0.0.tar.gz", "200 OK", &plugin("a", "1.0.1").1);
        assert_eq!(load(&server).unwrap_err(), wrong);
        server.release("a", "1.0.1", "1");
        let other = format!("sha256:{}", hex(&sha256(b"other")));
        server.change(|release| release["assets"][0]["digest"] = other.as_str().into());
        assert_eq!(load(&server).unwrap_err(), wrong);
        server.change(|release| release["assets"][0]["digest"] = Value::Null);
        assert!(load(&server).is_ok());
        server.answer("/a-v1.0.1/SHA256SUMS", "200 OK", b"00  a-1.0.1.tar.gz\n");
        assert_eq!(load(&server).unwrap_err(), "the release lacks a checksum for its package");
    }

    #[test]
    fn only_allowed_addresses_are_followed() {
        let mut server = Server::start();
        server.release("a", "1.0.0", "1");
        let path = "/a-v1.0.0/a-1.0.0.tar.gz";
        server.answer("/there", "200 OK", &plugin("a", "1.0.0").1);
        server.answer(path, &format!("302 Found\r\nlocation: {}/there", server.address), b"");
        assert!(load(&server).is_ok());
        server.answer(path, "302 Found\r\nlocation: http://localhost:1/there", b"");
        assert_eq!(
            load(&server).unwrap_err(),
            "the download URL points to localhost, which is not GitHub"
        );
        server.answer(path, &format!("302 Found\r\nlocation: {}{path}", server.address), b"");
        assert_eq!(load(&server).unwrap_err(), "GitHub sent too many redirects");
    }

    #[test]
    fn only_servers_of_github_are_github() {
        let allows = |address: &str| is_github(&address.parse().unwrap());
        assert!(allows(RELEASES) && allows("https://github.com/a"));
        assert!(allows("https://release-assets.githubusercontent.com/a?b=c"));
        for address in [
            "http://github.com/a",
            "https://github.com.example.com/a",
            "https://github.com@example.com/a",
            "https://examplegithubusercontent.com/a",
            "/a",
        ] {
            assert!(!allows(address), "{address}");
        }
    }

    #[test]
    fn a_question_has_no_personal_data() {
        let server = Server::start();
        newest(&server);
        let mut heard = server.heard.lock().unwrap().clone();
        heard.retain(|line| !line.starts_with("host: 127.0.0.1:"));
        heard.sort();
        let expected = [
            format!("GET /?per_page={PAGE}&page=1 HTTP/1.1"),
            "accept: */*".into(),
            "user-agent: text-editor".into(),
        ];
        assert_eq!(heard, expected);
    }

    #[test]
    fn a_failure_is_explained() {
        let server = Server::start();
        let list = || Visit::new(server.source()).list().unwrap_err();
        let path = format!("/?per_page={PAGE}&page=1");
        for (answer, is_limit) in [
            ("403 Forbidden", false),
            ("403 Forbidden\r\nx-ratelimit-remaining: 59", false),
            ("403 Forbidden\r\nx-ratelimit-remaining: 0", true),
            ("429 Too Many Requests", true),
            ("404 Not Found\r\nx-ratelimit-remaining: 0", false),
        ] {
            server.answer(&path, answer, b"");
            let expected = if is_limit {
                "the rate limit of GitHub is reached, so try again in an hour".to_owned()
            } else {
                format!("GitHub returned HTTP error {}", &answer[..3])
            };
            assert_eq!(list(), expected, "{answer}");
        }
        server.answer(&path, "500 Error", b"");
        assert_eq!(list(), "GitHub returned HTTP error 500");
        server.answer(&path, "200 OK", b"{}");
        assert_eq!(list(), "the release list from GitHub is not valid");
        server.answer(&path, "200 OK", &vec![b' '; LONGEST_LIST + 1]);
        assert_eq!(list(), "the response from GitHub is too large");
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let releases = format!("http://{nobody}");
        let source = Source { releases: &releases, allows: |_| true };
        assert_eq!(Visit::new(source).list().unwrap_err(), "there is no connection to GitHub");
    }
}
