//! Tests of the sign-in with a made-up Spotify. The test is the browser, and sends real requests to the
//! plugin on this computer.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use shared::server::CLIENT;
use shared::window::{NOW, SETUP, Window, with};
use text_editor_interface::http::Url;
use text_editor_interface::{Answer, Form};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

/// Runs one test after the other, because the plugin prefers the same port in each of them.
async fn alone(test: impl AsyncFnOnce(&mut Window)) {
    static PORT: Mutex<()> = Mutex::const_new(());
    let _guard = PORT.lock().await;
    with(test).await;
}

/// Enters the client ID and starts the sign-in. Returns the page for the browser.
async fn start(window: &mut Window) -> String {
    window.press("spotify").await;
    assert_eq!(window.shown, Some(SETUP));
    window.press("spotify-client-id").await;
    window.choose(CLIENT).await;
    assert!(window.has(CLIENT), "{:?}", window.said);
    window.run("spotify-sign-in");
    window.until("in the browser", |window| !window.pages.is_empty()).await;
    window.until("waiting", |window| window.has("Waiting for the browser")).await;
    window.pages.remove(0)
}

/// Opens an address like a browser, and returns the answer.
async fn browse(window: &mut Window, address: &str) -> String {
    let url = Url::parse(address).unwrap();
    let port = url.port().unwrap();
    let target = format!("{}?{}", url.path(), url.query().unwrap_or_default());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let read = stream.read_to_string(&mut answer);
    let mut read = std::pin::pin!(read);
    loop {
        tokio::select! {
            result = &mut read => {
                result.unwrap();
                break;
            }
            () = window.pass(50) => {}
        }
    }
    answer
}

#[tokio::test]
async fn the_browser_returns_to_the_plugin() {
    alone(async |window| {
        let page = start(window).await;
        let back = window.server.agree(&page);
        // Another program on this computer cannot end or change the sign-in.
        for stranger in ["/callback?code=evil&state=evil", "/", "/callback?error=access_denied"] {
            let address = Url::parse(&back).unwrap().join(stranger).unwrap();
            let answer = browse(window, address.as_str()).await;
            assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        }
        assert!(window.keyring.is_empty());
        let answer = browse(window, &back).await;
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(answer.ends_with("You can close this page and return to text-editor."));
        window.until("signed in", |window| window.has("Track 1")).await;
        assert_eq!(window.shown, Some(NOW));
        assert!(!window.views.contains_key(&SETUP));
        assert!(window.keyring["refresh-token"].starts_with("refresh-"));
        assert!(window.files.keys().eq(["client-id"]));
        // The address does not answer any more.
        let port = Url::parse(&back).unwrap().port().unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
        let requests = window.requests();
        assert_eq!(requests.iter().filter(|request| request.contains("token")).count(), 1);
    })
    .await;
}

#[tokio::test]
async fn the_user_can_paste_the_address() {
    alone(async |window| {
        let page = start(window).await;
        let back = window.server.agree(&page);
        for wrong in ["", "https://open.spotify.com", &back.replace("state=", "state=a")] {
            window.press("spotify-paste-address").await;
            assert!(matches!(window.questions[0].2, Form::Hidden));
            window.answer(Some(Answer::Hidden(wrong.into())));
            window.pass(100).await;
            assert!(window.last_said().starts_with("This is not the address of this sign-in"));
        }
        window.press("spotify-paste-address").await;
        window.answer(Some(Answer::Hidden(format!(" {back}\n"))));
        window.until("signed in", |window| window.has("Track 1")).await;
        assert!(window.keyring.contains_key("refresh-token"));
        assert!(!window.said.iter().any(|text| text.contains("code-")));
    })
    .await;
}

#[tokio::test]
async fn a_refusal_in_the_browser_is_in_the_view() {
    alone(async |window| {
        let page = start(window).await;
        let back = window.server.agree(&page);
        let state = back.split("state=").nth(1).unwrap();
        let address =
            format!("{}?error=access_denied&state={state}", back.split('?').next().unwrap());
        let answer = browse(window, &address).await;
        assert!(answer.contains("text-editor is not signed in"), "{answer}");
        window.until("refused", |window| !window.has("Waiting for the browser")).await;
        assert!(window.has("did not allow"), "{:#?}", window.lines());
        assert!(window.keyring.is_empty() && window.requests().is_empty());
        // The next attempt has another state.
        window.press("spotify-sign-in").await;
        assert!(!window.pages[0].contains(state));
    })
    .await;
}

#[tokio::test]
async fn a_client_id_of_another_app_ends_the_old_sign_in() {
    alone(async |window| {
        window.files.insert("client-id".into(), CLIENT.into());
        window.keyring.insert("refresh-token".into(), "old".into());
        window.press("spotify").await;
        window.press("spotify-sign-out").await;
        assert!(window.keyring.is_empty());
        window.press("spotify").await;
        assert_eq!(window.shown, Some(SETUP));
        window.press("spotify-client-id").await;
        window.choose("short").await;
        assert_eq!(window.last_said(), "A client ID has 32 letters and digits");
        window.press("spotify-dashboard").await;
        assert_eq!(window.pages, ["https://developer.spotify.com/dashboard"]);
    })
    .await;
}

#[tokio::test]
async fn a_sign_in_without_the_keyring_fails() {
    alone(async |window| {
        window.is_locked = true;
        let page = start(window).await;
        let back = window.server.agree(&page);
        window.press("spotify-paste-address").await;
        window.answer(Some(Answer::Hidden(back)));
        window.until("failed", |window| window.has("The keyring is locked")).await;
        assert_eq!(window.shown, Some(SETUP));
        window.press("spotify-next").await;
        assert_eq!(window.last_said(), "Sign in to Spotify first with M-x spotify");
    })
    .await;
}

#[tokio::test]
async fn another_command_does_not_stop_the_end_of_the_sign_in() {
    alone(async |window| {
        let page = start(window).await;
        let back = window.server.agree(&page);
        window.is_silent = true;
        window.press("spotify-paste-address").await;
        window.answer(Some(Answer::Hidden(back)));
        window.until("checked", |window| window.has("Checking the code")).await;
        window.press("spotify-client-id").await;
        window.answer(None);
        window.is_silent = false;
        window.respond();
        window.until("signed in", |window| window.has("Track 1")).await;
        // A sign-out during the exchange takes precedence over it.
        window.press("spotify-sign-out").await;
        window.press("spotify").await;
        window.press("spotify-sign-in").await;
        let back = window.server.agree(&window.pages.pop().unwrap());
        window.is_silent = true;
        window.press("spotify-paste-address").await;
        window.answer(Some(Answer::Hidden(back)));
        window.until("checked", |window| window.has("Checking the code")).await;
        window.press("spotify-sign-out").await;
        window.is_silent = false;
        window.respond();
        window.pass(300).await;
        assert!(window.keyring.is_empty() && window.shown == Some(SETUP), "{:?}", window.keyring);
    })
    .await;
}
