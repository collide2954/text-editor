//! Tests of the player with a made-up Spotify and a scripted editor. The time is made up too.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use shared::server::Fault;
use shared::window::{LIST, NOW, SETUP, Window, with, with_account};
use text_editor_interface::Answer;

/// Opens the player and waits for everything in it.
async fn open(window: &mut Window) {
    window.press("spotify").await;
    window.pass(500).await;
    assert_eq!(window.shown, Some(NOW), "{:?}", window.said);
}

fn count(requests: &[String], start: &str) -> usize {
    requests.iter().filter(|request| request.starts_with(start)).count()
}

#[tokio::test(start_paused = true)]
async fn the_player_shows_the_state_of_the_account() {
    with_account(async |window| {
        window.server.saved.insert("spotify:track:t1".into());
        open(window).await;
        for text in [
            "Track 1",
            "Ann",
            "First Album",
            "0:50",
            "3:20",
            "Playing on Kitchen",
            "Volume 50%  Shuffle off  Repeat off  Saved yes",
            "Track 2",
            "Track 3",
            "Long",
            "120",
        ] {
            assert!(window.has(text), "{text}: {:#?}", window.lines());
        }
        assert_eq!((window.views[&NOW].status.as_str(), window.pictures), ("playing", 1));
        // The cursor is at the track.
        assert!(window.lines()[window.line as usize].contains("Track 1"));
        // The old key is replaced, and is nowhere else.
        assert_eq!(window.keyring["refresh-token"], "refresh-1");
        assert!(window.files.keys().eq(["client-id"]));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_cursor_goes_to_the_track_even_if_the_playlists_load_first() {
    with_account(async |window| {
        window.server.faults.push(Fault::new("GET /v1/me/player?", 0, ""));
        open(window).await;
        assert!(window.has("Long") && window.has("Loading"), "{:#?}", window.lines());
        assert_eq!(window.line, 0);
        window.server.faults.clear();
        window.respond();
        window.pass(60_000).await;
        assert!(window.lines()[window.line as usize].contains("Track 1"), "{:#?}", window.lines());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_progress_runs_without_requests() {
    with_account(async |window| {
        open(window).await;
        window.requests();
        window.pass(5000).await;
        assert!(window.has("0:55"), "{:#?}", window.lines());
        assert_eq!(window.requests(), [""; 0]);
        // One request in ten seconds, and nothing else as long as the track is the same.
        window.pass(30_000).await;
        let requests = window.requests();
        assert_eq!(requests.len(), 3, "{requests:?}");
        assert_eq!(count(&requests, "GET /v1/me/player?"), 3);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn nothing_is_requested_while_nobody_looks_or_nothing_plays() {
    with_account(async |window| {
        open(window).await;
        window.hide();
        window.requests();
        window.pass(600_000).await;
        assert_eq!(window.requests(), [""; 0]);
        // The state is old when the view comes back.
        window.show(NOW);
        window.pass(100).await;
        assert!(window.requests()[0].starts_with("GET /v1/me/player?"));
        window.server.is_playing = false;
        window.press("spotify-refresh").await;
        assert!(window.has("Paused on Kitchen"));
        window.requests();
        window.pass(600_000).await;
        assert_eq!(window.requests(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_next_track_appears_at_the_end_of_the_present_one() {
    with_account(async |window| {
        window.server.position = 197_000;
        open(window).await;
        window.server.track = 2;
        window.server.queue = vec![3];
        window.server.position = 0;
        window.pass(4500).await;
        assert!(window.has("0:0") && window.lines().iter().any(|line| line.contains("Track 2")));
        assert!(!window.lines().iter().any(|line| line.contains("Track 1 ")));
        assert_eq!(window.pictures, 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_command_shows_its_result_before_spotify_does() {
    with_account(async |window| {
        open(window).await;
        window.server.lag = 2;
        window.requests();
        window.press("spotify-view-toggle").await;
        assert!(window.has("Paused on Kitchen"));
        assert_eq!(window.requests(), ["PUT /v1/me/player/pause"]);
        // The first two answers have the old state, which the view does not show.
        for _ in 0..40 {
            window.pass(100).await;
            assert!(window.has("Paused on Kitchen"));
        }
        assert_eq!(count(&window.requests(), "GET /v1/me/player"), 4);
        assert!(!window.server.is_playing);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn each_key_changes_the_player() {
    with_account(async |window| {
        open(window).await;
        for (command, request, text) in [
            ("spotify-louder", "PUT /v1/me/player/volume?volume_percent=55", "Volume 55%"),
            ("spotify-quieter", "PUT /v1/me/player/volume?volume_percent=50", "Volume 50%"),
            ("spotify-shuffle", "PUT /v1/me/player/shuffle?state=true", "Shuffle on"),
            ("spotify-repeat", "PUT /v1/me/player/repeat?state=context", "Repeat all"),
            ("spotify-repeat", "PUT /v1/me/player/repeat?state=track", "Repeat track"),
            ("spotify-repeat", "PUT /v1/me/player/repeat?state=off", "Repeat off"),
            ("spotify-view-next", "POST /v1/me/player/next", "Track 2"),
            ("spotify-view-previous", "POST /v1/me/player/previous", "Track 1"),
        ] {
            window.requests();
            window.press(command).await;
            assert_eq!(window.requests()[0], request);
            window.pass(5000).await;
            assert!(window.has(text), "{command}: {:#?}", window.lines());
        }
        window.press("spotify-forward").await;
        let request = window.requests().pop().unwrap();
        let position = request.strip_prefix("PUT /v1/me/player/seek?position_ms=").unwrap();
        assert!(position.parse::<u64>().unwrap() > 60_000, "{position}");
        window.press("spotify-seek").await;
        window.choose("1:30").await;
        assert_eq!(window.requests(), ["PUT /v1/me/player/seek?position_ms=90000"]);
        window.press("spotify-seek").await;
        window.choose("4:00").await;
        assert_eq!(window.last_said(), "The track ends at 3:20");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn quick_changes_of_a_value_are_one_request() {
    with_account(async |window| {
        open(window).await;
        window.is_silent = true;
        for _ in 0..6 {
            window.press("spotify-louder").await;
        }
        assert!(window.has("Volume 80%"));
        window.is_silent = false;
        window.requests();
        window.respond();
        window.pass(3000).await;
        let requests = window.requests();
        let volumes: Vec<_> =
            requests.iter().filter(|own| own.contains("volume_percent")).collect();
        assert_eq!(volumes.len(), 2, "{volumes:?}");
        assert!(volumes[1].ends_with("=80") && window.has("Volume 80%"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn commands_work_from_a_file_without_the_view() {
    with_account(async |window| {
        window.press("spotify-toggle").await;
        window.pass(1000).await;
        assert_eq!(window.last_said(), "Paused Track 1, Ann on Spotify");
        window.press("spotify-next").await;
        window.pass(1000).await;
        assert_eq!(window.server.track, 2);
        assert_eq!(window.last_said(), "Paused Track 2, Ann on Spotify");
        window.press("spotify-previous").await;
        window.press("spotify-toggle").await;
        window.pass(3000).await;
        assert_eq!(window.last_said(), "Playing Track 1, Ann on Spotify");
        assert!(window.views.is_empty());
        window.requests();
        window.pass(600_000).await;
        assert_eq!(window.requests(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_command_without_a_device_offers_the_devices() {
    with_account(async |window| {
        window.server.active = None;
        window.server.is_playing = false;
        window.press("spotify-toggle").await;
        window.pass(500).await;
        let (label, rows) = window.question();
        assert_eq!(label, "No device is active. Play on: ");
        assert_eq!(rows, ["Kitchen | Speaker", "Phone | Smartphone"]);
        window.choose("Phone").await;
        window.pass(1000).await;
        assert_eq!((window.server.active, window.server.is_playing), (Some(1), true));
        assert_eq!(window.last_said(), "Playing Track 1, Ann on Spotify");
        (window.server.active, window.server.devices) = (None, Vec::new());
        window.press("spotify-next").await;
        let text = "Spotify does not run on any of your devices. Start it, and try again";
        assert_eq!(window.last_said(), text);
        open(window).await;
        assert!(window.has("No device is active. SPC or a playlist starts one of yours"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_music_continues_on_another_device() {
    with_account(async |window| {
        open(window).await;
        window.press("spotify-device").await;
        assert_eq!(window.question().1, ["Kitchen | Speaker | active", "Phone | Smartphone"]);
        window.choose("Phone").await;
        window.pass(1000).await;
        assert!(window.has("Playing on Phone"), "{:#?}", window.lines());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_track_is_saved_and_removed_after_a_question() {
    with_account(async |window| {
        open(window).await;
        window.press("spotify-save").await;
        assert_eq!(window.last_said(), "Saved Track 1, Ann on Spotify");
        assert!(window.has("Saved yes") && window.server.saved.contains("spotify:track:t1"));
        window.press("spotify-save").await;
        assert_eq!(
            window.question().0,
            "Track 1, Ann is saved on Spotify. Remove it from your library?"
        );
        window.answer(Some(Answer::Confirmed(false)));
        window.pass(100).await;
        assert!(window.has("Saved yes"));
        window.press("spotify-save").await;
        window.answer(Some(Answer::Confirmed(true)));
        window.pass(100).await;
        assert!(window.has("Saved no") && window.server.saved.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn each_problem_has_its_own_text() {
    for (fault, text) in [
        (
            Fault::new("PUT /v1/me/player", 403, "PREMIUM_REQUIRED"),
            "Spotify accepts commands only from an account with Premium",
        ),
        (
            Fault { headers: "Retry-After: 90\r\n", ..Fault::new("PUT /v1/me/player", 429, "") },
            "Too many requests. Spotify accepts the next one in 90 seconds",
        ),
        (
            Fault {
                headers: "Retry-After: 7200\r\n",
                ..Fault::new("PUT /v1/me/player", 429, "QUOTA_EXCEEDED")
            },
            "The quota of your app is used up. Spotify accepts the next one in 2 hours",
        ),
        (
            Fault::new("PUT /v1/me/player", 503, ""),
            "Spotify does not work at the moment (error 503)",
        ),
    ] {
        with_account(async |window| {
            open(window).await;
            window.server.faults.push(fault);
            window.press("spotify-view-toggle").await;
            assert_eq!(window.last_said(), text);
            // The view shows the real state again.
            window.pass(500).await;
            assert!(window.has("Playing on Kitchen") || text.starts_with("Too many"));
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn too_many_requests_stop_all_others_for_a_while() {
    with_account(async |window| {
        open(window).await;
        let headers = "Retry-After: 60\r\n";
        window.server.faults.push(Fault { headers, ..Fault::new("GET /v1/me/player", 429, "") });
        window.pass(10_000).await;
        assert!(window.has("Too many requests."), "{:#?}", window.lines());
        window.server.faults.clear();
        window.requests();
        window.press("spotify-view-next").await;
        window.pass(40_000).await;
        assert_eq!(window.requests(), [""; 0]);
        window.pass(30_000).await;
        assert!(!window.requests().is_empty() && !window.has("Too many requests."));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_view_without_a_connection_tries_again_more_and_more_slowly() {
    with_account(async |window| {
        open(window).await;
        window.offline = Some("The network is unreachable".into());
        window.pass(10_000).await;
        assert!(window.has("No connection to Spotify. The network is unreachable"));
        assert_eq!(window.views[&NOW].status, "not up to date");
        window.offline = None;
        window.requests();
        window.pass(11_000).await;
        assert!(!window.has("No connection") && window.has("Track 1"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_revoked_sign_in_leads_to_the_steps() {
    with_account(async |window| {
        window.server.refresh = Some("another".into());
        window.press("spotify-next").await;
        let text = "The sign-in to Spotify has ended. M-x spotify signs you in again";
        assert_eq!(window.last_said(), text);
        assert!(window.keyring.is_empty());
        window.press("spotify").await;
        assert_eq!(window.shown, Some(SETUP));
        assert!(window.has("The last sign-in has ended."), "{:#?}", window.lines());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_token_that_ends_early_is_replaced_once() {
    with_account(async |window| {
        open(window).await;
        window.server.access = Some("another".into());
        window.requests();
        window.press("spotify-view-next").await;
        let requests = window.requests();
        assert_eq!(
            requests,
            ["POST /v1/me/player/next", "POST /api/token", "POST /v1/me/player/next"]
        );
        // After an hour, a new token comes before the request.
        window.pass(3_600_000).await;
        assert!(window.has("Track 2") && !window.has("error"), "{:#?}", window.lines());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_sign_out_deletes_the_key_and_everything_else() {
    with_account(async |window| {
        open(window).await;
        window.press("spotify-sign-out").await;
        assert!(window.keyring.is_empty() && window.views.is_empty());
        assert_eq!(window.pictures, 0);
        window.requests();
        window.press("spotify-toggle").await;
        window.pass(60_000).await;
        assert_eq!(window.requests(), [""; 0]);
        assert_eq!(window.last_said(), "Sign in to Spotify first with M-x spotify");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_for_an_account_that_is_signed_out_is_not_used() {
    with_account(async |window| {
        window.press("spotify-next").await;
        window.is_silent = true;
        window.press("spotify").await;
        window.press("spotify-sign-out").await;
        window.is_silent = false;
        window.respond();
        window.pass(20_000).await;
        // The next account starts with nothing.
        window.keyring.insert("refresh-token".into(), window.server.signed_in());
        window.is_silent = true;
        window.press("spotify").await;
        assert_eq!(window.shown, Some(SETUP));
        assert!(window.views.keys().eq([&SETUP]) && window.pictures == 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_window_gets_the_view_and_the_picture_again() {
    with_account(async |window| {
        open(window).await;
        window.views.clear();
        (window.pictures, window.has_logo) = (0, false);
        window.shown = None;
        window.tell(text_editor_interface::ToPlugin::Attached { zone: "UTC".into(), width: 60 });
        window.pass(100).await;
        assert!(window.views.contains_key(&NOW) && !window.views.contains_key(&LIST));
        window.show(NOW);
        window.pass(100).await;
        assert!(window.has("Playing on Kitchen"));
        assert_eq!((window.pictures, window.has_logo), (1, true));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_answer_stops_no_command() {
    with_account(async |window| {
        open(window).await;
        window.is_silent = true;
        window.press("spotify-device").await;
        window.press("spotify-browse").await;
        assert_eq!(window.pages, ["https://open.spotify.com/track/t1"]);
        window.press("spotify-seek").await;
        assert!(window.question().0.starts_with("Go to"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_command_does_not_wait_for_an_old_answer() {
    with_account(async |window| {
        open(window).await;
        window.server.faults.push(Fault::new("GET /v1/me/player?", 0, ""));
        window.pass(10_000).await;
        window.server.faults.clear();
        window.press("spotify-view-next").await;
        window.pass(1000).await;
        assert!(window.has("Track 2") && !window.has("Track 1"), "{:#?}", window.lines());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn nothing_works_without_a_sign_in_but_everything_says_so() {
    with(async |window| {
        window.press("spotify-next").await;
        assert_eq!(window.last_said(), "Sign in to Spotify first with M-x spotify");
        window.press("spotify").await;
        assert_eq!(window.shown, Some(SETUP));
        assert_eq!(window.requests(), [""; 0]);
    })
    .await;
}
