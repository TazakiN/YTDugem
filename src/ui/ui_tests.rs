//! Headless screens: the app drawn from fixture data (no network, mpv or data folder) and
//! compared with the reference images in `tests/snapshots`, which git ignores.
//!
//! The references come from this project's Windows development machine. Another GPU or a
//! software renderer anti-aliases differently, so CI (`CI` set) draws every screen, which still
//! catches panics and missing glyphs, but skips the image comparison.
//! `UPDATE_SNAPSHOTS=1 cargo test ui_tests` rewrites the references.
use super::*;
use egui_kittest::Harness;

fn track(i: usize) -> Track {
    const SONGS: [(&str, &str); 6] = [
        ("Kangen", "Dewa 19"),
        ("Separuh Nafas", "Dewa 19"),
        ("Pupus", "Dewa 19"),
        ("Rain on the Window", "Lofi Collective"),
        ("Evening Drive", "Night Tapes"),
        ("Cerita Cinta", "Kahitna"),
    ];
    let (title, artist) = SONGS[i % SONGS.len()];
    Track {
        id: format!("video{i:02}"),
        title: if i < SONGS.len() {
            title.to_owned()
        } else {
            format!("{title} (Live {i})")
        },
        artist: artist.to_owned(),
        album: "Fixture Album".into(),
        duration: 180.0 + 7.0 * i as f64,
        source: format!("https://music.youtube.com/watch?v=video{i:02}"),
        ..Default::default()
    }
}

fn item(title: &str, subtitle: &str, i: usize) -> ShelfItem {
    ShelfItem {
        title: format!("{title} {}", i + 1),
        subtitle: subtitle.into(),
        browse_id: Some(format!("MPREb_fixture{i}")),
        ..Default::default()
    }
}

fn shelves() -> Vec<HomeShelf> {
    vec![
        HomeShelf {
            title: "Listen again".into(),
            subtitle: String::new(),
            items: (0..10)
                .map(|i| item("Album", "Album • Dewa 19", i))
                .collect(),
        },
        HomeShelf {
            title: "Music videos for you".into(),
            subtitle: String::new(),
            items: (0..8)
                .map(|i| ShelfItem {
                    video_id: Some(format!("mv{i}")),
                    wide: true,
                    ..item("Video", "Night Tapes • 1.2M views", i)
                })
                .collect(),
        },
        HomeShelf {
            title: "Mixed for you".into(),
            subtitle: "Playlists picked from your listening".into(),
            items: (0..9)
                .map(|i| item("Mix", "Playlist • YouTube Music", i))
                .collect(),
        },
    ]
}

/// The app with a fixture library and feed, read-only so nothing is saved.
fn app() -> YTDugem {
    let dir = std::env::temp_dir().join("ytdugem-ui-tests-no-data");
    let path = dir.join("library.json");
    let library = Library {
        history: (0..14).map(track).collect(),
        recent_searches: vec!["dewa 19".into(), "lofi rain".into(), "kahitna".into()],
        ..Default::default()
    };
    let stats = stats_page::Stats::load(&path);
    let mut app = YTDugem::with_parts(
        library,
        path,
        true,
        String::new(),
        None,
        stats,
        Integrations::new(),
    );
    app.home = shelves();
    app.recents = (0..14).map(track).collect();
    app
}

fn search_app() -> YTDugem {
    let mut app = app();
    app.query = "dewa 19".into();
    app.submitted_query = "dewa 19".into();
    app.results = (0..12).map(track).collect();
    app.artists.results = [
        ("Dewa 19", "4.1M"),
        ("Dewa Budjana", "310K"),
        ("Dewata", "12K"),
    ]
    .into_iter()
    .map(|(name, subscribers)| ShelfItem {
        title: name.into(),
        subtitle: format!("Artist • {subscribers} subscribers"),
        browse_id: Some(format!("UC{name}")),
        page_type: Some("MUSIC_PAGE_TYPE_ARTIST".into()),
        ..Default::default()
    })
    .collect();
    app.artists.playlists = (0..6)
        .map(|i| item("Dewa 19 Hits", "Playlist • Fans", i))
        .collect();
    app.page = Page::Search("dewa 19".into());
    app
}

fn album(n: usize) -> (CollectionKey, Collection) {
    let key = CollectionKey {
        browse_id: format!("MPREb_album{n}"),
        params: None,
    };
    let collection = Collection {
        title: format!("Album {n}"),
        tracks: vec![track(n)],
        is_album: true,
        ..Default::default()
    };
    (key, collection)
}

/// Opens album `n` as if its page had loaded, without fetching it.
fn show_album(app: &mut YTDugem, n: usize) {
    let (key, collection) = album(n);
    app.navigate(Page::Collection(key.clone()));
    app.collection_key = Some(key);
    app.collection = Some(collection);
}

fn harness(app: YTDugem, width: f32, height: f32) -> Harness<'static, YTDugem> {
    let mut harness = Harness::builder()
        .with_size(Vec2::new(width, height))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
        .build_ui_state(
            |ui, app: &mut YTDugem| {
                // The harness frames its ui with an 8 px margin; the window has none.
                let screen = ui.ctx().content_rect();
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                ui.set_clip_rect(screen);
                app.draw(&mut ui);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

fn snapshot<S>(harness: &mut Harness<'_, S>, name: &str) {
    if std::env::var_os("CI").is_some() {
        eprintln!("CI: drew {name} but skipped the image comparison");
        return;
    }
    harness.snapshot(name);
}

#[test]
fn home_wide() {
    let mut h = harness(app(), 1440.0, 900.0);
    // Hover a recents row: its highlight must frame the cover, not start at the cover's edge.
    h.hover_at(egui::Pos2::new(700.0, 186.0));
    h.run();
    snapshot(&mut h, "home_1440x900");
}

#[test]
fn home_narrow() {
    let mut h = harness(app(), 1000.0, 800.0);
    snapshot(&mut h, "home_1000x800");
}

#[test]
fn search_results() {
    let mut h = harness(search_app(), 1440.0, 900.0);
    snapshot(&mut h, "search_results_1440x900");
}

#[test]
fn search_results_narrow() {
    let mut h = harness(search_app(), 900.0, 700.0);
    snapshot(&mut h, "search_results_900x700");
}

#[test]
fn search_dropdown() {
    let mut app = app();
    app.query = "dewa".into();
    let songs: Vec<Track> = (0..6).map(track).collect();
    let artist = search_app().artists.results[0].clone();
    app.search_box_fixture(
        "dewa",
        &["dewa 19 kangen", "dewa 19 pupus", "dewa budjana"],
        &[artist],
        &songs,
    );
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::F);
    h.run_steps(3);
    snapshot(&mut h, "search_dropdown_1440x900");
}

#[test]
fn emoji_in_headings() {
    if !font_definitions().font_data.contains_key("emoji") {
        eprintln!("no emoji font installed; skipping");
        return;
    }
    // The harness panics on any character no font can draw, so drawing it checks coverage.
    // U+FE0F (emoji presentation) follows the cloud, as in YouTube's own titles.
    let mut h = Harness::builder()
        .with_size(Vec2::new(420.0, 60.0))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
        .build_ui(|ui| {
            ui.label(heading(
                "Rain + Feels \u{2614} \u{1F327}\u{FE0F} \u{1F3B5}",
                24.0,
            ));
        });
    h.run();
    snapshot(&mut h, "emoji_heading");
}

#[test]
fn library_owns_its_sub_pages_and_other_pages_light_no_tab() {
    for (page, _, _) in TABS {
        assert_eq!(owning_tab(&page), Some(page.clone()));
    }
    for page in [
        Page::History,
        Page::Downloads,
        Page::Local,
        Page::Playlist(3),
        Page::Stats,
    ] {
        assert_eq!(owning_tab(&page), Some(Page::Library), "{page:?}");
    }
    assert_eq!(
        owning_tab(&Page::Explore(explore::View::Charts)),
        Some(Page::Explore(explore::View::Main))
    );
    for page in [
        Page::Search("x".into()),
        Page::Collection(album(1).0),
        Page::Artist("UC".into()),
    ] {
        assert_eq!(owning_tab(&page), None, "{page:?}");
    }
}

#[test]
fn tabs_and_library_entries_navigate() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness(app(), 1440.0, 900.0);
    h.get_by_label("Library").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Library);
    h.get_by_label("History").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::History);
    h.get_by_label("Back").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Library);
    h.get_by_label("Settings").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Library);
    assert!(h.state().settings_open);
}

#[test]
fn load_failure_shows_retry_on_the_collection_page() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.page = Page::Collection(album(1).0);
    app.collection = None;
    app.collection_error = Some("offline".into());
    let h = harness(app, 1440.0, 900.0);
    h.get_by_label("Retry");
    assert!(h.query_by_label("Loading collection…").is_none());
}

#[test]
fn failed_search_shows_the_error_and_retry_not_empty_results() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.submitted_query = "dewa 19".into();
    app.page = Page::Search("dewa 19".into());
    app.request = 1;
    app.tx
        .send(Event::Results(1, Err("offline".into())))
        .unwrap();
    app.events(&egui::Context::default());
    let h = harness(app, 1440.0, 900.0);
    h.get_by_label("Retry");
    h.get_by_label("offline");
    assert!(h.query_by_label("No music here yet").is_none());
}

#[test]
fn a_loading_collection_does_not_show_loading_on_the_search_page() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.submitted_query = "no such song".into();
    app.page = Page::Search("no such song".into());
    app.collection_busy = true;
    let h = harness(app, 1440.0, 900.0);
    h.get_by_label("No music here yet");
    assert!(h.query_by_label("Loading music…").is_none());
}

#[test]
fn back_returns_to_the_album_it_came_from() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    show_album(&mut app, 1);
    show_album(&mut app, 2);
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_label("Back").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Collection(album(1).0));
    assert!(h.query_all_by_label("Album 1").next().is_some());
    assert!(h.query_all_by_label("Album 2").next().is_none());
    h.get_by_label("Back").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Home);
}

#[test]
fn back_returns_to_the_search_it_came_from() {
    use egui_kittest::kittest::Queryable;
    let mut app = search_app();
    show_album(&mut app, 1);
    // A second search, answered.
    app.navigate(Page::Search("kahitna".into()));
    app.query = "kahitna".into();
    app.submitted_query = "kahitna".into();
    app.results = vec![track(5)];
    app.artists.results.clear();
    app.artists.playlists.clear();
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_label("Back").click();
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Collection(album(1).0));
    h.get_by_label("Back").click();
    h.run_steps(2);
    let app = h.state();
    assert_eq!(app.page, Page::Search("dewa 19".into()));
    assert_eq!(app.submitted_query, "dewa 19");
    assert_eq!(app.query, "dewa 19");
    assert_eq!(app.results.len(), 12);
    assert_eq!(app.artists.results.len(), 3);
    assert_eq!(app.artists.playlists.len(), 6);
}

#[test]
fn back_walks_explore_sub_pages() {
    let mut app = app();
    app.navigate(Page::Explore(explore::View::Main));
    app.navigate(Page::Explore(explore::View::Charts));
    show_album(&mut app, 1);
    for page in [
        Page::Explore(explore::View::Charts),
        Page::Explore(explore::View::Main),
        Page::Home,
    ] {
        app.go_back();
        assert_eq!(app.page, page);
    }
}

#[test]
fn back_drops_the_answer_for_the_album_left_loading() {
    let mut app = app();
    show_album(&mut app, 1);
    let (key, late) = album(2);
    app.navigate(Page::Collection(key.clone()));
    app.collection_request += 1;
    app.collection_key = Some(key);
    app.collection = None;
    app.collection_busy = true;
    let stale = app.collection_request;
    app.go_back();
    assert!(
        !app.collection_busy,
        "Load more must not wait on the abandoned album"
    );
    app.tx.send(Event::Collection(stale, Ok(late))).unwrap();
    app.events(&egui::Context::default());
    assert_eq!(app.collection.as_ref().unwrap().title, "Album 1");
}

#[test]
fn ctrl_comma_opens_settings_and_slash_focuses_its_search() {
    let mut h = harness(app(), 1440.0, 900.0);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Comma);
    h.run_steps(2);
    assert!(h.state().settings_open);
    assert_eq!(h.state().page, Page::Home);
    h.key_press(egui::Key::Slash);
    h.event(egui::Event::Text("/".into()));
    h.run_steps(2);
    assert!(h.ctx.memory(|m| m.has_focus(settings_search_id())));
    assert_eq!(h.state().settings_query, "", "the `/` must not be typed");
    // Once focused, `/` is ordinary text.
    h.key_press(egui::Key::Slash);
    h.event(egui::Event::Text("a/".into()));
    h.run_steps(2);
    assert_eq!(h.state().settings_query, "a/");
}

#[test]
fn shortcut_f11_ignores_key_repeat() {
    let mut h = harness(app(), 1440.0, 900.0);
    h.key_down(egui::Key::F11);
    h.run_steps(2);
    // Still held: egui marks this second press as an OS repeat.
    h.key_down(egui::Key::F11);
    h.run_steps(2);
    assert!(h.state().expanded, "held F11 toggles once");
    h.event(egui::Event::Key {
        key: egui::Key::F11,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.key_press(egui::Key::F11);
    h.run_steps(30);
    assert!(!h.state().expanded, "a fresh press toggles again");
}

#[test]
fn shortcut_ctrl_f_closes_the_expanded_player() {
    let mut app = app();
    app.expanded = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::F);
    h.run_steps(30);
    assert!(!h.state().expanded);
    assert!(h.ctx.memory(|m| m.has_focus(search_box::input_id())));
}

#[test]
fn shortcut_ctrl_l_goes_through_history() {
    let mut h = harness(app(), 1440.0, 900.0);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::L);
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Local);
    assert_eq!(h.state().nav.last(), Some(&Page::Home));
}

#[test]
fn shortcut_ctrl_enter_waits_for_dialogs() {
    let mut app = search_app();
    app.stats.confirm_clear = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().current.is_none());
}

#[test]
fn escape_closes_the_playlist_dialog() {
    let mut app = app();
    app.playlist_dialog = Some(PlaylistDialog::Create {
        name: String::new(),
        privacy: "PRIVATE".into(),
        seed: None,
    });
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().playlist_dialog.is_none());
}

#[test]
fn escape_closes_the_delete_download_dialog() {
    let mut app = app();
    app.library.local = vec![track(0)];
    app.delete_download = Some(track(0));
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().delete_download.is_none());
    assert_eq!(
        h.state().library.local,
        vec![track(0)],
        "nothing is deleted"
    );
}

#[test]
fn escape_closes_the_clear_stats_dialog() {
    let mut app = app();
    app.stats.confirm_clear = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().stats.confirm_clear);
}

#[test]
fn escape_closes_the_switch_account_dialog() {
    let mut app = app();
    app.account = Some(Account::default());
    // Already loaded, so drawing starts no network fetch.
    app.account_playlists = Some(vec![]);
    app.switch_account = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().switch_account);
}

#[test]
fn escape_closes_a_dialog_before_the_player_sheet() {
    let mut app = app();
    app.expanded = true;
    app.stats.confirm_clear = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().stats.confirm_clear);
    assert!(h.state().expanded, "the sheet behind the dialog stays open");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().expanded);
}

#[test]
fn escape_still_closes_the_player_sheet() {
    let mut app = app();
    app.expanded = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().expanded);
}

#[test]
fn recents_take_one_column_per_320_points_up_to_three() {
    assert_eq!(recent_columns(200.0), 1);
    assert_eq!(recent_columns(639.0), 1);
    assert_eq!(recent_columns(640.0), 2);
    assert_eq!(recent_columns(944.0), 2);
    assert_eq!(recent_columns(960.0), 3);
    assert_eq!(recent_columns(1240.0), 3);
}

#[test]
fn shelf_arrows_page_the_row() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness(app(), 1440.0, 900.0);
    assert!(h.query_by_label("Scroll left").is_none());
    h.get_all_by_label("Scroll right").next().unwrap().click();
    h.run_steps(3);
    assert!(h.query_by_label("Scroll left").is_some());
}

fn snapshot_discord_preview(name: &str, card: crate::discord::Card) {
    let song = Track {
        title: "Museum Duka".into(),
        artist: "Revenge, YB & Tepe".into(),
        duration: 209.0,
        source: "https://music.youtube.com/watch?v=video00".into(),
        ..Default::default()
    };
    let mut h = Harness::builder()
        .with_size(Vec2::new(380.0, 300.0))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
        .build_ui(|ui| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, SIDE);
            discord_preview(ui, &card, &song, 90.0, 209.0, None);
        });
    h.run_steps(2);
    snapshot(&mut h, name);
}

#[test]
fn discord_preview_default() {
    snapshot_discord_preview("discord_preview_default", crate::discord::Card::default());
}

#[test]
fn discord_preview_customized() {
    let card = crate::discord::Card {
        activity: crate::discord::Activity::Playing,
        name: "my radio".into(),
        lead_with_song: true,
        button_text: ["Listen to {song_name}".into(), String::new()],
        ..Default::default()
    };
    snapshot_discord_preview("discord_preview_custom", card);
}

/// Rows scrolled out of view draw nothing: of 2,000 search results only the rows on screen
/// lay out their "···" menu button.
#[test]
fn hidden_song_rows_are_not_laid_out() {
    use egui_kittest::kittest::Queryable;
    let mut app = search_app();
    app.results = (0..2000).map(track).collect();
    let h = harness(app, 1440.0, 900.0);
    let shown = h.query_all_by_label("···").count();
    assert!(shown > 0, "the visible rows still draw their menu button");
    assert!(
        shown < 50,
        "{shown} rows laid out; hidden rows should be skipped"
    );
}

mod slider_throttle {
    use super::*;

    #[test]
    fn audio_filter_step_sends_once_for_many_changes() {
        let mut app = app();
        assert!(!app.player.is_active());
        app.apply_audio_settings();
        app.apply_audio_settings();
        assert!(app.audio_filter_pending);
        app.audio_filter_step();
        assert!(!app.audio_filter_pending);
        assert!(app.audio_filter_sent.is_some());
    }

    #[test]
    fn audio_filter_step_waits_after_a_send() {
        let mut app = app();
        app.apply_audio_settings();
        app.audio_filter_step();
        let sent = app.audio_filter_sent;
        app.audio_filter_pending = true;
        app.audio_filter_step();
        assert!(
            app.audio_filter_pending,
            "a change right after a send waits"
        );
        assert_eq!(app.audio_filter_sent, sent);
    }
}

fn click_at(h: &mut Harness<'static, YTDugem>, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(2);
}

#[test]
fn sign_in_backdrop_click_keeps_a_running_sign_in() {
    let mut app = app();
    app.sign_in.open = true;
    app.sign_in.busy = true;
    app.sign_in.in_window = true;
    let mut h = harness(app, 1440.0, 900.0);
    click_at(&mut h, egui::pos2(40.0, 450.0));
    assert!(h.state().sign_in.open);
    assert!(h.state().sign_in.busy);
}

#[test]
fn sign_in_backdrop_click_closes_an_idle_dialog() {
    let mut app = app();
    app.sign_in.open = true;
    let mut h = harness(app, 1440.0, 900.0);
    click_at(&mut h, egui::pos2(40.0, 450.0));
    assert!(!h.state().sign_in.open);
}

/// A long error once ran off the window's left edge with no cross, so it never went away.
#[test]
fn a_long_error_toast_closes_from_its_cross() {
    // egui-notify draws the cross as "❌", which Windows has in Segoe UI Emoji; the harness
    // panics on a glyph no font has, so a system without an emoji font cannot draw this.
    if !font_definitions().font_data.contains_key("emoji") {
        eprintln!("no emoji font installed; skipping");
        return;
    }
    let mut app = app();
    app.toast_error(
        "request failed (https://music.youtube.com/youtubei/v1/browse?prettyPrint=false): \
         connection error: peer closed connection without sending TLS close_notify: \
         https://docs.rs/rustls/latest/rustls/manual/_03_howto/index.html#unexpected-eof",
    );
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    assert_eq!(h.state().toasts.len(), 1);
    // The cross sits at the wrapped toast's right edge, below the top bar.
    let cross = egui::Pos2::new(1400.0, 170.0);
    h.hover_at(cross);
    h.event(egui::Event::PointerButton {
        pos: cross,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(60);
    assert!(h.state().toasts.is_empty());
}

fn queue_pane(queue: Vec<Track>) -> Harness<'static, YTDugem> {
    let mut app = app();
    app.library.queue = queue;
    app.expanded = true;
    app.tab = PlayerPane::Queue;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    h
}

#[test]
fn a_cleared_queue_comes_back_with_undo() {
    use egui_kittest::kittest::Queryable;
    let queue: Vec<Track> = (0..3).map(track).collect();
    let mut h = queue_pane(queue.clone());
    h.get_by_label("Clear queue").click();
    h.run_steps(2);
    assert!(h.state().library.queue.is_empty());
    h.get_by_label("Put back the 3 cleared songs").click();
    h.run_steps(2);
    assert_eq!(h.state().library.queue, queue);
    assert!(h.query_by_label("Put back the 3 cleared songs").is_none());
}

#[test]
fn queueing_a_song_forgets_the_cleared_queue() {
    use egui_kittest::kittest::Queryable;
    let mut h = queue_pane((0..3).map(track).collect());
    h.get_by_label("Clear queue").click();
    h.run_steps(2);
    h.state_mut().library.queue.push(track(4));
    h.run_steps(2);
    h.state_mut().library.queue.clear();
    h.run_steps(2);
    assert!(h.query_by_label("Put back the 3 cleared songs").is_none());
}

#[test]
fn play_and_ctrl_enter_see_the_list_as_filtered() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.library.local = (0..3).map(track).collect();
    app.page = Page::Local;
    let mut h = harness(app, 1440.0, 900.0);
    fn filter(n: &egui_kittest::kittest::AccessKitNode<'_>) -> bool {
        n.placeholder() == Some("Filter by title, artist or album")
    }
    h.get_by(filter).focus();
    h.run();
    h.get_by(filter).type_text("pupus");
    h.run_steps(2);
    let local = h.state().library.local.clone();
    let shown = library_view::as_shown(&h.ctx, &local, "Local music");
    assert_eq!(
        shown.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["Pupus"]
    );
}

#[test]
fn a_playlist_filter_with_no_match_leaves_nothing_to_play() {
    use egui_kittest::kittest::{NodeT as _, Queryable};
    fn filter(n: &egui_kittest::kittest::AccessKitNode<'_>) -> bool {
        n.placeholder() == Some("Filter by title, artist or album")
    }
    let mut app = app();
    app.library.playlists = vec![store::Playlist {
        id: "p".into(),
        name: "Mix".into(),
        tracks: (0..3).map(track).collect(),
        youtube_id: None,
    }];
    app.page = Page::Playlist(0);
    let mut h = harness(app, 1440.0, 900.0);
    assert!(!h.get_by_label("Play").accesskit_node().is_disabled());
    h.get_by(filter).focus();
    h.run();
    h.get_by(filter).type_text("nothing like this");
    h.run_steps(3);
    assert!(h.get_by_label("Play").accesskit_node().is_disabled());
}

#[test]
fn settings_show_the_data_folder() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    let folder = app.path.parent().unwrap().display().to_string();
    app.settings_open = true;
    app.settings_query = "data folder".into();
    let h = harness(app, 1440.0, 900.0);
    h.get_by_label("Data folder");
    h.get_by_label(&folder);
    h.get_by_label("Open");
}

fn library_with_account_playlists(loading: bool) -> Harness<'static, YTDugem> {
    let mut app = app();
    app.account = Some(Account::default());
    app.account_playlists = Some(vec![]);
    app.account_playlists_loading = loading;
    app.page = Page::Library;
    harness(app, 1440.0, 900.0)
}

#[test]
fn reloading_account_playlists_does_not_claim_there_are_none() {
    use egui_kittest::kittest::Queryable;
    let h = library_with_account_playlists(true);
    assert!(h
        .query_by_label("No playlists in your library yet")
        .is_none());
    let h = library_with_account_playlists(false);
    h.get_by_label("No playlists in your library yet");
}

#[test]
fn add_to_playlist_waits_for_a_reload_of_account_playlists() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.account = Some(Account::default());
    app.account_playlists = Some(vec![]);
    app.account_playlists_loading = true;
    app.playlist_dialog = Some(PlaylistDialog::AddTo {
        track: Track {
            id: "a".into(),
            source: "https://music.youtube.com/watch?v=a".into(),
            ..Default::default()
        },
    });
    let h = harness(app, 1440.0, 900.0);
    assert!(h
        .query_by_label("No playlists yet. Make one and this song goes straight into it.")
        .is_none());
}

fn wheel(h: &mut Harness<'_, YTDugem>, notches: f32) {
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::Vec2::new(0.0, notches),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
}

fn mouse_back(h: &mut Harness<'_, YTDugem>) {
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: egui::Pos2::new(700.0, 400.0),
            button: egui::PointerButton::Extra1,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(2);
}

#[test]
fn the_wheel_over_the_volume_button_changes_the_volume() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.library.volume = 40.0;
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_label("Volume 40").hover();
    h.run();
    wheel(&mut h, 2.0);
    assert_eq!(h.state().library.volume, 50.0);
    wheel(&mut h, -20.0);
    assert_eq!(h.state().library.volume, 0.0, "stops at silence");
}

#[test]
fn the_wheel_elsewhere_leaves_the_volume() {
    let mut app = app();
    app.library.volume = 40.0;
    let mut h = harness(app, 1440.0, 900.0);
    h.hover_at(egui::Pos2::new(700.0, 400.0));
    h.run();
    wheel(&mut h, 2.0);
    assert_eq!(h.state().library.volume, 40.0);
}

#[test]
fn m_mutes_and_unmutes() {
    let mut app = app();
    app.library.volume = 70.0;
    let mut h = harness(app, 1440.0, 900.0);
    h.key_press(egui::Key::M);
    h.run_steps(2);
    assert_eq!(h.state().library.volume, 0.0);
    h.key_press(egui::Key::M);
    h.run_steps(2);
    assert_eq!(h.state().library.volume, 70.0);
}

#[test]
fn the_volume_popup_has_a_mute_button() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.library.volume = 70.0;
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_label("Volume 70").click();
    h.run_steps(2);
    h.get_by_label("Mute (M)").click();
    h.run_steps(2);
    assert_eq!(h.state().library.volume, 0.0);
    h.get_by_label("Unmute (M)").click();
    h.run_steps(2);
    assert_eq!(h.state().library.volume, 70.0);
}

#[test]
fn mouse_back_returns_to_the_previous_page() {
    let mut app = app();
    let home = app.page.clone();
    app.navigate(Page::Local);
    let mut h = harness(app, 1440.0, 900.0);
    mouse_back(&mut h);
    assert_eq!(h.state().page, home);
    assert!(h.state().nav.is_empty());
}

#[test]
fn mouse_back_closes_the_player_sheet_before_leaving_the_page() {
    let mut app = app();
    app.navigate(Page::Local);
    app.expanded = true;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    mouse_back(&mut h);
    assert!(!h.state().expanded);
    assert_eq!(h.state().page, Page::Local, "the page stays");
}

#[test]
fn mouse_back_leaves_a_dialog_alone() {
    let mut app = app();
    app.navigate(Page::Local);
    app.stats.confirm_clear = true;
    let mut h = harness(app, 1440.0, 900.0);
    mouse_back(&mut h);
    assert_eq!(h.state().page, Page::Local);
}

fn signed_in() -> Harness<'static, YTDugem> {
    let mut app = app();
    app.account = Some(Account {
        name: "Sunny".into(),
        ..Default::default()
    });
    // Already loaded, so drawing starts no network fetch.
    app.account_playlists = Some(vec![]);
    harness(app, 1440.0, 900.0)
}

#[test]
fn sign_out_asks_first_and_cancel_keeps_the_account() {
    use egui_kittest::kittest::Queryable;
    let mut h = signed_in();
    h.state_mut().confirm_sign_out = true;
    h.run_steps(2);
    assert!(h.state().account.is_some(), "nothing is deleted yet");
    h.get_by_label_contains("Sign out of Sunny?");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(!h.state().confirm_sign_out);
    assert!(h.state().account.is_some());
}

#[test]
fn escape_closes_the_sign_out_question() {
    let mut h = signed_in();
    h.state_mut().confirm_sign_out = true;
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().confirm_sign_out);
    assert!(h.state().account.is_some());
}

fn lyrics_pane() -> Harness<'static, YTDugem> {
    let mut app = app();
    app.current = Some(track(0));
    app.lyrics = (0..40)
        .map(|i| LyricLine {
            time: 5.0 * i as f64 + 1.0,
            text: format!("Line {i}"),
            words: vec![],
            background: None,
        })
        .collect();
    app.status.position = 100.0;
    app.expanded = true;
    app.tab = PlayerPane::Lyrics;
    let mut h = harness(app, 1440.0, 900.0);
    h.run_steps(30);
    h
}

#[test]
fn scrolling_the_lyrics_pauses_following_the_song() {
    let mut h = lyrics_pane();
    assert!(h.state().lyrics_scrolled_at.is_none());
    h.hover_at(egui::Pos2::new(1000.0, 400.0));
    h.run();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::Vec2::new(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    assert!(h.state().lyrics_scrolled_at.is_some());
    // Five seconds later the song is followed again, from the line being sung.
    h.state_mut().lyrics_scrolled_at = Some(Instant::now() - Duration::from_secs(6));
    h.hover_at(egui::Pos2::new(10.0, 10.0));
    h.run_steps(2);
    assert!(h.state().lyrics_scrolled_at.is_none());
    assert!(h.state().active_lyric.is_some());
}

fn opening_song() -> Harness<'static, YTDugem> {
    let mut app = app();
    app.current = Some(track(0));
    app.loading = true;
    harness(app, 1440.0, 900.0)
}

#[test]
fn space_while_a_song_opens_chooses_to_start_paused() {
    let mut h = opening_song();
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    assert!(h.state().pause_when_ready);
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    assert!(!h.state().pause_when_ready);
}

#[test]
fn the_spinner_is_a_play_pause_button_while_a_song_opens() {
    use egui_kittest::kittest::Queryable;
    let mut h = opening_song();
    h.get_by_label("Opening · Space to start paused").click();
    h.run_steps(2);
    assert!(h.state().pause_when_ready);
    h.get_by_label("Starts paused · Space to play").click();
    h.run_steps(2);
    assert!(!h.state().pause_when_ready);
}

/// The song menu's entries that only the player's menu used to have.
fn assert_full_song_menu(h: &Harness<'static, YTDugem>) {
    use egui_kittest::kittest::{NodeT as _, Queryable};
    for label in ["Play next", "Add to queue", "Add to playlist", "Download"] {
        h.get_by_label(label);
    }
    for label in ["Start radio", "Open album", "Open artist"] {
        assert!(
            !h.get_by_label(label).accesskit_node().is_disabled(),
            "{label} is offered"
        );
    }
}

#[test]
fn a_song_rows_menu_offers_radio_album_and_artist() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.page = Page::History;
    let mut h = harness(app, 1440.0, 900.0);
    h.query_all_by_label("···").next().unwrap().click();
    h.run_steps(2);
    assert_full_song_menu(&h);
}

#[test]
fn a_right_clicked_song_card_opens_the_song_menu() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness(app(), 1440.0, 2000.0);
    h.get_by_label("Video 1").click_secondary();
    h.run_steps(2);
    assert_full_song_menu(&h);
}

#[test]
fn a_right_clicked_album_card_has_no_song_menu() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness(app(), 1440.0, 2000.0);
    h.get_by_label("Album 1").click_secondary();
    h.run_steps(2);
    assert!(h.query_by_label("Start radio").is_none());
}

#[test]
fn a_right_clicked_song_top_result_opens_the_song_menu() {
    use egui_kittest::kittest::Queryable;
    let mut app = search_app();
    app.artists.results.clear();
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_label("Kangen").click_secondary();
    h.run_steps(2);
    assert_full_song_menu(&h);
}

#[test]
fn a_right_clicked_top_song_in_stats_opens_the_song_menu() {
    use egui_kittest::kittest::{NodeT as _, Queryable};
    let mut app = app();
    app.stats.log.events = vec![crate::stats::PlayEvent {
        track: track(0),
        at: crate::stats::now(),
        listened: 120.0,
    }];
    app.page = Page::Stats;
    let mut h = harness(app, 1440.0, 2000.0);
    // The Wrapped card names the song too; the Top songs row is the button.
    h.query_all_by_label("Kangen")
        .find(|n| n.accesskit_node().role() == egui::accesskit::Role::Button)
        .unwrap()
        .click_secondary();
    h.run_steps(2);
    assert_full_song_menu(&h);
}

#[test]
fn queueing_from_a_song_menu_says_so() {
    use egui_kittest::kittest::Queryable;
    // The toast this draws has egui-notify's emoji icon; the harness panics on a glyph no font
    // has, so without an emoji font (the Ubuntu CI runner) it cannot draw it. Windows runs it.
    if !font_definitions().font_data.contains_key("emoji") {
        eprintln!("no emoji font installed; skipping");
        return;
    }
    let mut h = harness(app(), 1440.0, 2000.0);
    h.get_by_label("Video 1").click_secondary();
    h.run_steps(2);
    h.get_by_label("Add to queue").click();
    h.run_steps(2);
    assert_eq!(h.state().library.queue.len(), 1);
    assert_eq!(h.state().toasts.len(), 1);
}

#[test]
fn accessible_settings_switch_toggles_by_its_name() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.settings_open = true;
    app.settings_query = "Record listening".into();
    let before = app.library.record_stats;
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::CheckBox, "Record listening stats")
        .click();
    h.run_steps(2);
    assert_eq!(h.state().library.record_stats, !before);
}

#[test]
fn settings_dialog_switches_sections_and_escape_closes_it() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.settings_open = true;
    let mut h = Harness::builder()
        .with_size(Vec2::new(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
        .with_accessibility_check(false)
        .build_ui_state(
            |ui, app: &mut YTDugem| {
                let screen = ui.ctx().content_rect();
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                ui.set_clip_rect(screen);
                app.draw(&mut ui);
            },
            app,
        );
    h.run_steps(3);
    h.get_by_label("Playback").click();
    h.run_steps(2);
    assert_eq!(h.state().settings_section, SettingsSection::Playback);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().settings_open);
}

#[test]
fn settings_dialog_snapshot() {
    let mut app = app();
    app.library.theme = store::Theme::LiquidGlass;
    app.settings_open = true;
    let mut h = Harness::builder()
        .with_size(Vec2::new(1120.0, 720.0))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::LiquidGlass))
        .with_accessibility_check(false)
        .build_ui_state(
            |ui, app: &mut YTDugem| {
                let screen = ui.ctx().content_rect();
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                ui.set_clip_rect(screen);
                app.draw(&mut ui);
            },
            app,
        );
    h.run_steps(3);
    snapshot(&mut h, "settings_dialog");
}

#[test]
fn settings_lyrics_snapshot() {
    let mut app = app();
    app.library.theme = store::Theme::LiquidGlass;
    app.settings_open = true;
    app.settings_section = SettingsSection::Lyrics;
    let mut h = Harness::builder()
        .with_size(Vec2::new(1120.0, 820.0))
        .with_pixels_per_point(1.0)
        .with_context_setup(|ctx| configure_style(ctx, store::Theme::LiquidGlass))
        .with_accessibility_check(false)
        .build_ui_state(
            |ui, app: &mut YTDugem| {
                let screen = ui.ctx().content_rect();
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                ui.set_clip_rect(screen);
                app.draw(&mut ui);
            },
            app,
        );
    h.run_steps(3);
    snapshot(&mut h, "settings_lyrics");
}

#[test]
fn settings_search_finds_settings_outside_the_selected_section() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.settings_open = true;
    app.settings_query = "Record listening".into();
    let h = harness(app, 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::CheckBox, "Record listening stats");
}

#[test]
fn accessible_account_menu_signs_out_by_name() {
    use egui_kittest::kittest::Queryable;
    let mut h = signed_in();
    h.get_by_role_and_label(egui::Role::Button, "Account")
        .click();
    h.run_steps(2);
    h.get_by_label("Sign out").click();
    h.run_steps(2);
    assert!(h.state().confirm_sign_out);
    assert!(
        h.state().account.is_some(),
        "only asked, nothing signed out"
    );
}

#[test]
fn accessible_account_menu_offers_sign_in_when_signed_out() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness(app(), 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::Button, "Account")
        .click();
    h.run_steps(2);
    h.get_by_label("Sign in");
}

#[test]
fn accessible_switch_account_rows_have_names() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.account = Some(Account {
        name: "Sunny".into(),
        ..Default::default()
    });
    app.account_playlists = Some(vec![]);
    app.channels = vec![
        auth::Channel {
            name: "Sunny".into(),
            email: "sunny@example.com".into(),
            ..Default::default()
        },
        auth::Channel {
            name: "Sunny Covers".into(),
            handle: "@sunnycovers".into(),
            account_index: 1,
            ..Default::default()
        },
    ];
    app.switch_account = true;
    let h = harness(app, 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::Button, "Sunny sunny@example.com");
    h.get_by_role_and_label(egui::Role::Button, "Sunny Covers @sunnycovers");
}

#[test]
fn accessible_palette_rows_have_names() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.palette_open = true;
    app.palette_query = "dewa".into();
    app.palette_suggestions = vec!["dewa 19".into(), "dewa 19 kangen".into()];
    let h = harness(app, 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::ListItem, "dewa 19");
    h.get_by_role_and_label(egui::Role::ListItem, "dewa 19 kangen");
}

#[test]
fn accessible_player_bar_controls_have_names() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.current = Some(track(0));
    let mut h = harness(app, 1440.0, 900.0);
    h.get_by_role_and_label(egui::Role::Slider, "Seek playback position");
    h.get_by_role_and_label(egui::Role::Button, "Open Now Playing")
        .click();
    h.run_steps(2);
    assert!(h.state().expanded);
}

#[test]
fn accessible_queue_rows_have_names() {
    use egui_kittest::kittest::Queryable;
    let h = queue_pane((0..3).map(track).collect());
    assert_eq!(h.query_all_by_label("Reorder").count(), 3);
    assert_eq!(h.query_all_by_label("Remove from queue").count(), 3);
}

#[test]
fn missing_tools_block_the_app_until_downloaded() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    app.tool_setup.missing = vec!["mpv".into(), "yt-dlp".into()];
    app.tool_setup.progress = Some(0.25);
    let mut h = harness(app, 1440.0, 900.0);
    assert!(h.state().dialog_open());
    h.get_by_label("Getting the audio tools");
    assert!(h.query_by_label("Retry").is_none());
    h.state_mut()
        .tool_event(tool_setup::ToolEvent::Done(Err("offline".into())));
    h.run();
    assert!(h.state().dialog_open());
    h.get_by_label("Download failed: offline");
    h.get_by_label("Retry");
    h.state_mut().tool_setup.missing.clear();
    h.run();
    assert!(!h.state().dialog_open());
    assert!(h.query_by_label("Getting the audio tools").is_none());
}

#[test]
fn clicking_a_recent_song_plays_it_alone_and_starts_autoplay_radio() {
    use egui_kittest::kittest::Queryable;
    let mut app = app();
    let expected_key = app.recents[0].key().to_owned();
    app.library.autoplay = true;
    let mut h = harness(app, 1440.0, 900.0);
    let recents_heading = h.get_by_label("Recents").rect();
    click_at(
        &mut h,
        egui::pos2(
            recents_heading.left() + 80.0,
            recents_heading.bottom() + 40.0,
        ),
    );
    h.run_steps(2);
    assert_eq!(
        h.state().current.as_ref().map(Track::key),
        Some(expected_key.as_str())
    );
    assert!(
        h.state().library.queue.is_empty(),
        "clicking a single Recents row must not queue the rest of Recents"
    );
    assert!(
        h.state().radio_pending,
        "AutoPlay must fetch relevant radio recommendations for the clicked song"
    );
}
