//! Tests of the playlists, the albums and the search with a made-up Spotify and a scripted editor.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use shared::server::{Fault, LONG};
use shared::window::{LIST, NOW, Window, with_account};

/// Opens the player and then the thing in a line of it.
async fn open(window: &mut Window, line: &str) {
    window.press("spotify").await;
    window.pass(500).await;
    window.go(line);
    window.press("spotify-open").await;
    window.pass(500).await;
}

#[tokio::test(start_paused = true)]
async fn a_long_playlist_loads_while_the_user_moves() {
    with_account(async |window| {
        open(window, "Long").await;
        assert_eq!((window.shown, window.views[&LIST].status.as_str()), (Some(LIST), "Long"));
        let loads = |requests: Vec<String>| {
            requests.into_iter().filter(|own| own.contains("/items")).count()
        };
        // The second part loads before the user comes to it.
        assert_eq!(loads(window.requests()), 2);
        assert!(window.has(" 1  Track 0 ") && window.has("Loading"), "{:#?}", window.lines());
        window.pass(5000).await;
        assert_eq!(loads(window.requests()), 0);
        window.go("Track 99");
        window.pass(500).await;
        assert_eq!(loads(window.requests()), 1);
        assert!(window.has(&format!("{LONG}  Track {}", LONG - 1)) && !window.has("Loading"));
        // The track that plays has a mark.
        assert_eq!(window.lines().iter().filter(|line| line.starts_with('>')).count(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn return_plays_from_the_track_at_the_cursor() {
    with_account(async |window| {
        open(window, "Long").await;
        window.go("Track 7 ");
        window.press("spotify-open").await;
        assert!(window.requests().contains(&"PUT /v1/me/player/play".into()));
        window.pass(1000).await;
        assert_eq!(window.server.track, 7);
        let lines = window.lines();
        assert!(lines.iter().any(|line| line.starts_with("> ") && line.contains("Track 7 ")));
        // The line with the name plays the list from its start.
        window.go("Ada");
        window.press("spotify-open").await;
        assert_eq!(window.server.track, 0);
        window.go("Track 5 ");
        window.press("spotify-add").await;
        assert_eq!(window.last_said(), "Track 5, Ann is in the queue on Spotify");
        assert_eq!(window.server.queue.last(), Some(&5));
        window.press("spotify-browse").await;
        assert_eq!(window.pages, ["https://open.spotify.com/track/t5"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_playlist_that_is_not_shared_can_still_play() {
    with_account(async |window| {
        open(window, "Theirs").await;
        let text = "Spotify does not share this with other programs. RET plays it";
        assert!(window.has(text), "{:#?}", window.lines());
        window.go("Theirs");
        window.server.track = 5;
        window.press("spotify-open").await;
        assert_eq!(window.server.track, 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_track_that_plays_opens_its_album_at_its_line() {
    with_account(async |window| {
        window.press("spotify").await;
        window.pass(500).await;
        window.press("spotify-open").await;
        window.pass(500).await;
        assert_eq!(window.views[&LIST].status, "First Album");
        assert!(window.lines()[window.line as usize].contains("Track 1"), "{}", window.line);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_search_waits_until_the_word_is_complete() {
    with_account(async |window| {
        window.press("spotify").await;
        window.pass(500).await;
        window.requests();
        window.press("spotify-search").await;
        for text in ["b", "bl", "blu", "blue"] {
            window.write(text);
            window.pass(150).await;
        }
        window.pass(1000).await;
        let requests = window.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].contains("q=blue&"), "{requests:?}");
        assert_eq!(window.found(), ["blue song | Ann | track", "First Album | Ann | album"]);
        // The same text comes from memory.
        window.write("bluer");
        window.pass(1000).await;
        window.write("blue");
        window.pass(1000).await;
        assert_eq!(window.requests().len(), 1);
        window.write("nothing");
        window.pass(1000).await;
        assert_eq!((window.found.len(), window.problem.as_str()), (0, "Nothing was found"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_result_plays_or_opens() {
    with_account(async |window| {
        window.press("spotify").await;
        window.press("spotify-search").await;
        window.write("blue");
        window.pass(1000).await;
        window.choose("blue song").await;
        let rows = ["play", "add to the queue", "open the album", "save"];
        assert_eq!(
            window.question(),
            ("blue song, Ann on Spotify: ", rows.map(str::to_owned).to_vec())
        );
        window.choose("play").await;
        assert_eq!(window.server.track, 9);
        window.press("spotify-search").await;
        window.write("blue");
        window.pass(1000).await;
        window.choose("First Album").await;
        assert_eq!((window.shown, window.has("Track 3")), (Some(LIST), true));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_list_loads_again_with_g() {
    with_account(async |window| {
        window.server.faults.push(Fault::new("GET /v1/me/playlists", 500, ""));
        window.press("spotify").await;
        window.pass(500).await;
        assert!(window.has("Spotify does not work at the moment (error 500)"));
        window.server.faults.clear();
        window.pass(5000).await;
        assert!(!window.has("Long"));
        window.press("spotify-refresh").await;
        window.pass(500).await;
        assert!(window.has("Long") && !window.has("error"));
        assert_eq!(window.shown, Some(NOW));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn damaged_answers_do_not_end_the_plugin() {
    for body in
        ["", "null", "[]", "{", "{\"items\": 7, \"item\": 3}", "{\"device\": null}", "\u{0}"]
    {
        with_account(async |window| {
            for request in ["GET /v1/me", "GET /v1/playlists", "GET /v1/search"] {
                let fault = Fault { code: 200, body: body.into(), ..Fault::new(request, 200, "") };
                window.server.faults.push(fault);
            }
            window.press("spotify").await;
            window.pass(5000).await;
            window.press("spotify-view-next").await;
            window.press("spotify-search").await;
            window.write("a");
            window.pass(1000).await;
            assert_eq!(window.shown, Some(NOW));
        })
        .await;
    }
}
