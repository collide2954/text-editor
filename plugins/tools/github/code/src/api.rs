//! The requests to the REST API of GitHub.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use text_editor_interface::clock::Clock;
use text_editor_interface::http::{Limits, Request, Response, Url, send};
use text_editor_interface::text::plain_name;
use text_editor_interface::{Call, Calls, Outcome, Secret};

const SERVER: &str = "https://api.github.com";
const VERSION: &str = "2022-11-28";
const JSON: &str = "application/vnd.github+json";
/// The name of the token in the keyring.
const ENTRY: &str = "token";
/// The logs of a job can be large.
const LIMITS: Limits = Limits { time: Duration::from_secs(60), body: 64 * 1024 * 1024 };
/// The number of pages that one list can have. A discussion with more comments is rare.
const MOST_PAGES: usize = 20;
const LONGEST_TOKEN: usize = 1024;

/// The requests with the token of the user. Without a token, GitHub allows 60 requests in an hour, and
/// only for public repositories.
#[derive(Debug)]
pub struct Api {
    pub calls: Calls,
    clock: Rc<Clock>,
    token: RefCell<Token>,
    /// The number of requests that remain, as of the last response.
    remaining: Cell<Option<u32>>,
}

#[derive(Debug, Default)]
enum Token {
    /// The keyring was not read yet.
    #[default]
    Unknown,
    Missing,
    Known(Secret),
}

/// A part of a list, and the address of the next one.
#[derive(Debug)]
pub struct Page<T> {
    pub content: T,
    pub next: Option<Url>,
}

#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    message: String,
    #[serde(default)]
    errors: Vec<Value>,
}

impl Api {
    pub fn new(calls: Calls, clock: Rc<Clock>) -> Self {
        Self { calls, clock, token: RefCell::default(), remaining: Cell::new(None) }
    }

    /// Returns the address of a path of the API. The values of the query can have any character.
    pub fn url(path: &str, query: &[(&str, &str)]) -> Result<Url, String> {
        let mut url = Url::parse(SERVER).map_err(|error| error.to_string())?;
        url.set_path(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, String> {
        Ok(self.page(Self::url(path, query)?).await?.content)
    }

    /// Returns one part of a list.
    pub async fn page<T: DeserializeOwned>(&self, url: Url) -> Result<Page<T>, String> {
        let response = self.send(Request::new("GET", url), JSON).await?;
        Ok(Page { content: read(&response)?, next: next(&response) })
    }

    /// Returns a list with all of its parts.
    pub async fn all<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, String> {
        let mut url = Some(Self::url(path, &[("per_page", "100")])?);
        let mut items = Vec::new();
        for _ in 0..MOST_PAGES {
            let Some(own) = url.take() else { break };
            let mut page: Page<Vec<T>> = self.page(own).await?;
            items.append(&mut page.content);
            url = page.next;
        }
        Ok(items)
    }

    /// Sends a change, and returns the new state.
    pub async fn change<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Result<T, String> {
        read(&self.write(method, path, body).await?)
    }

    /// Sends a change whose response is empty.
    pub async fn order(&self, path: &str) -> Result<(), String> {
        self.write("POST", path, &Value::Object(serde_json::Map::new())).await.map(drop)
    }

    async fn write(&self, method: &str, path: &str, body: &Value) -> Result<Response, String> {
        if !self.is_signed_in().await {
            return Err("GitHub needs a token for this. M-x github-sign-in adds one".into());
        }
        let request = Request::new(method, Self::url(path, &[])?)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        // Without a response, the change can still be on GitHub, so a second try can repeat it.
        let response = self
            .exchange(request, JSON)
            .await
            .map_err(|reason| format!("{reason}. Look on GitHub whether the change has arrived"))?;
        self.check(response)
    }

    /// Returns a document in the format `accept`, also if GitHub stores it on another server.
    pub async fn text(&self, path: &str, accept: &str) -> Result<String, String> {
        let request = Request::new("GET", Self::url(path, &[])?);
        let response = self.exchange(request, accept).await?;
        let response = match response.header("Location") {
            // The address is already signed, and the other server must not get the token.
            Some(location) if (300..400).contains(&response.code) => {
                let url = Url::parse(location).ok().filter(|url| url.scheme() == "https");
                let url = url.ok_or("GitHub returned an invalid address")?;
                let response = send(&self.calls, &Request::new("GET", url), LIMITS).await?;
                if !response.is_success() {
                    return Err(format!("The server with the text responded {}", response.code));
                }
                response
            }
            _ => self.check(response)?,
        };
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }

    async fn send(&self, request: Request, accept: &str) -> Result<Response, String> {
        let response = self.exchange(request, accept).await?;
        self.check(response)
    }

    async fn exchange(&self, request: Request, accept: &str) -> Result<Response, String> {
        let token = self.token().await;
        let request = sign(request.header("Accept", accept), token.as_ref());
        let response = send(&self.calls, &request, LIMITS).await?;
        let remaining = response.header("x-ratelimit-remaining");
        if let Some(remaining) = remaining.and_then(|text| text.parse().ok()) {
            self.remaining.set(Some(remaining));
        }
        Ok(response)
    }

    /// Returns the response, or the reason for the user if GitHub refuses the request.
    fn check(&self, response: Response) -> Result<Response, String> {
        if response.is_success() {
            return Ok(response);
        }
        let is_signed_in = matches!(*self.token.borrow(), Token::Known(_));
        Err(refusal(&response, is_signed_in, self.clock.now()))
    }

    /// Returns the token, which the first call reads from the keyring.
    async fn token(&self) -> Option<Secret> {
        if matches!(*self.token.borrow(), Token::Unknown) {
            let loaded = self.calls.call(Call::LoadSecret { name: ENTRY.into() }).await;
            let token = match loaded {
                Ok(Outcome::Secret(Some(value))) => String::from_utf8(value).ok(),
                _ => None,
            };
            // A computer without a keyring can still read public repositories.
            let token = token.map_or(Token::Missing, |token| Token::Known(Secret(token)));
            self.token.replace(token);
        }
        match &*self.token.borrow() {
            Token::Known(token) => Some(token.clone()),
            _ => None,
        }
    }

    pub async fn is_signed_in(&self) -> bool {
        self.token().await.is_some()
    }

    /// Checks a token, stores it in the keyring, and returns the name of its user. The second value
    /// is the reason if the keyring did not store it.
    pub async fn sign_in(&self, token: &str) -> Result<(String, Option<String>), String> {
        let token = token.trim();
        let is_valid = token.bytes().all(|byte| byte.is_ascii_graphic());
        if token.is_empty() || token.len() > LONGEST_TOKEN || !is_valid {
            return Err("This is not a token of GitHub".into());
        }
        let secret = Secret(token.to_owned());
        let request = Request::new("GET", Self::url("/user", &[])?).header("Accept", JSON);
        let response = send(&self.calls, &sign(request, Some(&secret)), LIMITS).await?;
        if !response.is_success() {
            return Err(refusal(&response, true, self.clock.now()));
        }
        let user: crate::model::User = read(&response)?;
        let store = Call::SaveSecret { name: ENTRY.into(), value: token.into() };
        let stored = self.calls.call(store).await;
        self.token.replace(Token::Known(secret));
        self.remaining.set(None);
        Ok((user.login, stored.err()))
    }

    pub async fn sign_out(&self) -> Result<(), String> {
        self.calls.call(Call::DeleteSecret { name: ENTRY.into() }).await?;
        self.token.replace(Token::Missing);
        self.remaining.set(None);
        Ok(())
    }

    /// Returns the time between two requests for the state of a CI run. Without a token, more of them
    /// would use up the requests of the hour.
    pub fn pause(&self) -> Duration {
        let is_signed_in = matches!(*self.token.borrow(), Token::Known(_));
        let is_scarce = self.remaining.get().is_some_and(|remaining| remaining < 200);
        Duration::from_secs(if is_signed_in && !is_scarce { 15 } else { 120 })
    }
}

/// Adds the headers that GitHub needs.
fn sign(request: Request, token: Option<&Secret>) -> Request {
    let request = request.header("X-GitHub-Api-Version", VERSION);
    match token {
        Some(Secret(token)) => request.header("Authorization", format!("Bearer {token}")),
        None => request,
    }
}

fn read<T: DeserializeOwned>(response: &Response) -> Result<T, String> {
    let wrong = |_| "GitHub returned something that this version cannot read".to_owned();
    serde_json::from_slice(&response.body).map_err(wrong)
}

/// Returns the address of the next part of a list, from a header such as `<https://...>; rel="next"`.
fn next(response: &Response) -> Option<Url> {
    let mut links = response.header("Link")?.split(',');
    let link = links.find(|link| link.contains("rel=\"next\""))?;
    let address = link.split_once('<')?.1.split_once('>')?.0;
    // The token must not reach another server.
    Url::parse(address).ok().filter(|url| url.as_str().starts_with(&format!("{SERVER}/")))
}

/// Returns the reason why GitHub refuses a request. `now` is the time in seconds since 1970.
fn refusal(response: &Response, is_signed_in: bool, now: i64) -> String {
    let Refusal { message, errors } = serde_json::from_slice(&response.body)
        .unwrap_or(Refusal { message: response.reason.clone(), errors: Vec::new() });
    let header = |name| response.header(name).and_then(|text| text.parse::<i64>().ok());
    let is_limited = matches!(response.code, 403 | 429);
    if is_limited && header("x-ratelimit-remaining") == Some(0) {
        let more = if is_signed_in { "" } else { ". M-x github-sign-in allows more" };
        let minutes = header("x-ratelimit-reset").map(|end| (end - now).max(0).div_euclid(60) + 1);
        let when = minutes.map_or("later".into(), |minutes| format!("in {minutes} minutes"));
        return format!("GitHub accepts more requests {when}{more}");
    }
    if is_limited && let Some(seconds) = header("retry-after") {
        return format!("GitHub accepts more requests in {seconds} seconds");
    }
    match response.code {
        401 => "GitHub does not accept the token. M-x github-sign-in replaces it".into(),
        404 if !is_signed_in => {
            "GitHub does not have this, or needs a token for it. M-x github-sign-in adds one".into()
        }
        404 => "GitHub does not have this, or the token does not allow it".into(),
        406 => "This is too large for GitHub to show".into(),
        _ => {
            let detail = errors.iter().find_map(|error| {
                error.as_str().or_else(|| error.get("message").and_then(Value::as_str))
            });
            let detail = detail.map_or_else(String::new, |detail| format!(": {detail}"));
            plain_name(&format!("GitHub refused this ({}): {message}{detail}", response.code))
        }
    }
}
