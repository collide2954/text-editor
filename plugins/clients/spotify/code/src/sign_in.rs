//! The sign-in in the browser, with the Authorization Code flow and PKCE. The browser returns to an
//! address of this computer with a code. Only the program that has started the sign-in can use the code.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use text_editor_interface::Secret;
use text_editor_interface::http::Url;

/// The port in the address that the user enters for the app. Spotify accepts another port on this
/// computer if a program already uses this one.
pub const PORT: u16 = 43_821;
const PATH: &str = "/callback";
/// The rights for the account. None of them can change a playlist or read the profile.
const SCOPES: &str = "user-read-playback-state user-modify-playback-state playlist-read-private \
                      user-library-read user-library-modify";
/// The number of random bytes of a secret.
const RANDOM: usize = 48;

/// Returns the address that the browser returns to.
pub fn redirect(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PATH}")
}

/// A sign-in that waits for the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    /// The secret whose hash Spotify gets first. It proves that the same program uses the code.
    verifier: Secret,
    /// The text that comes back with the code, so that no other page can end this sign-in.
    state: Secret,
    redirect: String,
}

/// The reason why an address does not have a code.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The address does not belong to this sign-in.
    Stranger,
    /// The user or Spotify has refused the permission.
    Denied(String),
}

fn random() -> Result<Secret, String> {
    let mut bytes = [0; RANDOM];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(Secret(URL_SAFE_NO_PAD.encode(bytes)))
}

impl Attempt {
    pub fn new(port: u16) -> Result<Self, String> {
        Ok(Self { verifier: random()?, state: random()?, redirect: redirect(port) })
    }

    pub fn redirect(&self) -> &str {
        &self.redirect
    }

    pub fn verifier(&self) -> &str {
        &self.verifier.0
    }

    /// Returns the page where the user accepts the rights.
    pub fn page(&self, accounts: &Url, client: &str) -> String {
        let mut page = accounts.clone();
        page.set_path("authorize");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier.0));
        page.query_pairs_mut().extend_pairs([
            ("client_id", client),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect),
            ("state", &self.state.0),
            ("scope", SCOPES),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        page.into()
    }

    /// Returns the code in the address of the page that the browser shows at the end.
    pub fn read(&self, address: &str) -> Result<Secret, Refusal> {
        let address = Url::parse(address.trim()).map_err(|_| Refusal::Stranger)?;
        let is_own = Url::parse(&self.redirect)
            .is_ok_and(|own| (own.origin(), own.path()) == (address.origin(), address.path()));
        self.read_answer(address.path(), address.query())
            .and_then(|code| if is_own { Ok(code) } else { Err(Refusal::Stranger) })
    }

    /// Returns the code in the path and the query of a request from the browser.
    pub fn read_answer(&self, path: &str, query: Option<&str>) -> Result<Secret, Refusal> {
        let (mut code, mut state, mut error) = (None, None, None);
        for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            let place = match &*name {
                "code" => &mut code,
                "state" => &mut state,
                "error" => &mut error,
                _ => continue,
            };
            // Two values could mean something else for another reader.
            if place.replace(value.into_owned()).is_some() {
                return Err(Refusal::Stranger);
            }
        }
        if path != PATH || state.as_deref() != Some(&*self.state.0) {
            return Err(Refusal::Stranger);
        }
        match (code, error) {
            (_, Some(error)) => Err(Refusal::Denied(match error.as_str() {
                "access_denied" => "You did not allow the access to your account".into(),
                _ => "Spotify refused the sign-in".into(),
            })),
            (Some(code), None) if !code.is_empty() => Ok(Secret(code)),
            _ => Err(Refusal::Stranger),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn attempt() -> Attempt {
        // The verifier is the example in RFC 7636.
        Attempt {
            verifier: Secret("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into()),
            state: Secret("st-1".into()),
            redirect: redirect(PORT),
        }
    }

    #[test]
    fn the_page_has_only_the_hash_of_the_secret() {
        let page = attempt().page(&Url::parse("https://accounts.example").unwrap(), "client");
        let page = Url::parse(&page).unwrap();
        assert_eq!((page.host_str(), page.path()), (Some("accounts.example"), "/authorize"));
        let value = |name: &str| {
            let found = page.query_pairs().find(|(own, _)| own == name);
            found.map_or_default(|(_, value)| value.into_owned())
        };
        assert_eq!(value("code_challenge"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(value("code_challenge_method"), "S256");
        assert_eq!(value("redirect_uri"), "http://127.0.0.1:43821/callback");
        assert_eq!((value("client_id").as_str(), value("state").as_str()), ("client", "st-1"));
        assert_eq!(value("scope").split(' ').count(), 5);
        assert!(!page.as_str().contains("dBjftJeZ4CVP"));
    }

    #[test]
    fn each_sign_in_has_its_own_secrets() {
        let [one, other] = [(); 2].map(|()| Attempt::new(PORT).unwrap());
        assert_ne!((&one.verifier, &one.state), (&other.verifier, &other.state));
        assert_eq!(one.verifier().len(), 64);
        assert!(!format!("{one:?}").contains(one.verifier()));
    }

    #[test]
    fn only_the_address_of_this_sign_in_has_a_code() {
        let own = "http://127.0.0.1:43821/callback";
        let read = |query: &str| attempt().read(&format!("{own}?{query}"));
        assert_eq!(read("code=abc&state=st-1"), Ok(Secret("abc".into())));
        assert_eq!(read("state=st-1&code=a%2Bb#_=_"), Ok(Secret("a+b".into())));
        for wrong in ["", "code=abc", "code=abc&state=st-2", "state=st-1", "code=&state=st-1"] {
            assert_eq!(read(wrong), Err(Refusal::Stranger), "{wrong}");
        }
        assert_eq!(read("code=a&code=b&state=st-1"), Err(Refusal::Stranger));
        assert!(matches!(read("error=access_denied&state=st-1"), Err(Refusal::Denied(_))));
        assert_eq!(read("error=access_denied&state=st-2"), Err(Refusal::Stranger));
        for wrong in [
            "code=abc&state=st-1",
            "http://127.0.0.1:43821/other?code=abc&state=st-1",
            "http://127.0.0.1:1/callback?code=abc&state=st-1",
            "https://example.org/callback?code=abc&state=st-1",
        ] {
            assert_eq!(attempt().read(wrong), Err(Refusal::Stranger), "{wrong}");
        }
    }

    proptest! {
        #[test]
        fn no_address_is_a_panic(text: String) {
            prop_assert_eq!(attempt().read(&text), Err(Refusal::Stranger));
            let address = format!("http://127.0.0.1:43821/callback?{text}");
            prop_assert_eq!(attempt().read(&address), Err(Refusal::Stranger));
        }
    }
}
