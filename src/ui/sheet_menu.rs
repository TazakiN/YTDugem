//! The player sheet's three-dot menu (upstream `DesktopSongMenuUi` on the player), and the
//! look every other song menu shares with it.
use super::*;

const MENU_WIDTH: f32 = 370.0;
const ROW_HEIGHT: f32 = 40.0;

/// The card every song menu is drawn on.
fn menu_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgb(28, 28, 30))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(6, 6))
        .stroke(Stroke::new(1.0, widgets::white_alpha(20)))
}

/// What a menu row asks for; applied after the popup closes over `self`.
enum MenuAction {
    Rate(LikeStatus),
    AddToPlaylist,
    Download,
    Radio,
    PlayNext,
    AddToQueue,
    OpenAlbum(String),
    OpenArtist(String),
    SongInfoStats,
    SleepIn(u64),
    SleepAfterSong,
    SleepOff,
    Share,
    SleepMenu,
}

/// "12 min left" for the Sleep timer row; whole minutes, rounded up.
fn sleep_remaining(left: Duration) -> String {
    format!("{} min left", left.as_secs().div_ceil(60).max(1))
}

/// One menu row: icon, label, optional trailing text. Returns true when clicked.
pub(super) fn menu_row(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    trailing: Option<&str>,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, widgets::white_alpha(18));
    }
    let color = if enabled {
        WHITE
    } else {
        widgets::white_alpha(90)
    };
    widgets::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            Vec2::splat(18.0),
        ),
        color,
    );
    ui.painter().text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(16.0),
        color,
    );
    if let Some(text) = trailing {
        ui.painter().text(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            text,
            FontId::proportional(14.0),
            MUTED,
        );
    }
    enabled && response.clicked()
}

pub(super) fn separator(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, widgets::white_alpha(24));
    ui.add_space(3.0);
}

impl YTDugem {
    /// A song's menu, from a right-click (`egui::Popup::context_menu`) or a "···" button
    /// (`egui::Popup::menu`), drawn like the player's menu.
    pub(super) fn track_popup(&mut self, popup: egui::Popup<'_>, track: &Track) {
        popup
            .frame(menu_frame())
            .layout(egui::Layout::top_down_justified(Align::LEFT))
            .show(|ui| {
                ui.set_width(MENU_WIDTH - 12.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                self.track_menu(ui, track);
            });
    }

    /// Hangs the menu off the sheet's "more" button.
    pub(super) fn more_menu(&mut self, ui: &mut egui::Ui, button: &egui::Response) {
        let Some(track) = self.current.clone() else {
            return;
        };
        let popup = ui.make_persistent_id("sheet-more-menu");
        let sleep_page = popup.with("sleep");
        let custom_sleep_input = popup.with("sleep-custom");
        if button.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup);
            ui.data_mut(|d| {
                d.insert_temp(sleep_page, false);
                d.remove::<String>(custom_sleep_input);
            });
        }
        if !egui::Popup::is_id_open(ui.ctx(), popup) {
            return;
        }
        let youtube = is_youtube_track(&track);
        let can_rate = youtube && self.account.is_some();
        let like = self.like_status().unwrap_or_default();
        let info = self
            .song_info
            .as_ref()
            .filter(|(k, _)| k == track.key())
            .map(|(_, i)| i.clone());
        let album = info.as_ref().and_then(|i| i.album_browse_id.clone());
        let artist = info.as_ref().and_then(|i| i.artist_browse_id.clone());
        let timer_text = match self.sleep_timer {
            SleepTimer::Off => None,
            SleepTimer::EndOfTrack => Some("End of song".to_owned()),
            SleepTimer::Countdown { deadline, .. } => Some(sleep_remaining(
                deadline.saturating_duration_since(Instant::now()),
            )),
        };
        let quality_text = self.status.telemetry.quality_badge();
        let on_sleep_page = ui.data(|d| d.get_temp::<bool>(sleep_page)).unwrap_or(false);

        let mut action = None;
        egui::Popup::from_response(button)
            .id(popup)
            .open_memory(None)
            .align(egui::RectAlign::BOTTOM_END)
            .align_alternatives(&[])
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .layout(egui::Layout::top_down_justified(Align::LEFT))
            .frame(menu_frame())
            .show(|ui| {
                ui.set_width(MENU_WIDTH - 12.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if on_sleep_page {
                    if menu_row(ui, Icon::Back, "Sleep timer", None, true) {
                        ui.data_mut(|d| d.insert_temp(sleep_page, false));
                    }
                    separator(ui);
                    for minutes in [15, 30, 45, 60] {
                        if menu_row(ui, Icon::Moon, &format!("{minutes} minutes"), None, true) {
                            action = Some(MenuAction::SleepIn(minutes));
                        }
                    }
                    if menu_row(ui, Icon::Moon, "End of song", None, true) {
                        action = Some(MenuAction::SleepAfterSong);
                    }
                    if let Some(minutes) = sleep_custom_row(ui, custom_sleep_input) {
                        action = Some(MenuAction::SleepIn(minutes));
                    }
                    if timer_text.is_some() {
                        separator(ui);
                        if menu_row(ui, Icon::Reset, "Turn off timer", None, true) {
                            action = Some(MenuAction::SleepOff);
                        }
                    }
                    return;
                }
                let (heart, like_label) = if like == LikeStatus::Like {
                    (Icon::HeartFill, "Remove from liked")
                } else {
                    (Icon::Heart, "Like")
                };
                if menu_row(ui, heart, like_label, None, can_rate) {
                    action = Some(MenuAction::Rate(if like == LikeStatus::Like {
                        LikeStatus::Indifferent
                    } else {
                        LikeStatus::Like
                    }));
                }
                let dislike_label = if like == LikeStatus::Dislike {
                    "Remove dislike"
                } else {
                    "Dislike"
                };
                if menu_row(ui, Icon::Dislike, dislike_label, None, can_rate) {
                    action = Some(MenuAction::Rate(if like == LikeStatus::Dislike {
                        LikeStatus::Indifferent
                    } else {
                        LikeStatus::Dislike
                    }));
                }
                if menu_row(ui, Icon::Playlist, "Add to playlist", None, true) {
                    action = Some(MenuAction::AddToPlaylist);
                }
                separator(ui);
                if menu_row(ui, Icon::Download, "Download", None, true) {
                    action = Some(MenuAction::Download);
                }
                if menu_row(ui, Icon::Radio, "Start radio", None, youtube) {
                    action = Some(MenuAction::Radio);
                }
                if menu_row(ui, Icon::PlayNext, "Play next", None, true) {
                    action = Some(MenuAction::PlayNext);
                }
                if menu_row(ui, Icon::AddToQueue, "Add to queue", None, true) {
                    action = Some(MenuAction::AddToQueue);
                }
                separator(ui);
                if menu_row(ui, Icon::Disc, "Open album", None, album.is_some()) {
                    action = album.clone().map(MenuAction::OpenAlbum);
                }
                if menu_row(ui, Icon::Person, "Open artist", None, artist.is_some()) {
                    action = artist.clone().map(MenuAction::OpenArtist);
                }
                separator(ui);
                if menu_row(
                    ui,
                    Icon::Waveform,
                    "Stats for nerds",
                    quality_text.as_deref(),
                    true,
                ) {
                    action = Some(MenuAction::SongInfoStats);
                }
                if menu_row(ui, Icon::Moon, "Sleep timer", timer_text.as_deref(), true) {
                    action = Some(MenuAction::SleepMenu);
                }
                if menu_row(ui, Icon::Share, "Share", None, youtube) {
                    action = Some(MenuAction::Share);
                }
            });
        let Some(action) = action else {
            return;
        };
        if matches!(action, MenuAction::SleepMenu) {
            ui.data_mut(|d| {
                d.insert_temp(sleep_page, true);
                d.remove::<String>(custom_sleep_input);
            });
            return;
        }
        egui::Popup::close_all(ui.ctx());
        match action {
            MenuAction::SleepMenu => {}
            MenuAction::Rate(status) => self.rate(status),
            MenuAction::AddToPlaylist => {
                self.open_playlist_dialog(PlaylistDialog::AddTo { track });
            }
            MenuAction::Download => self.download(track),
            MenuAction::Radio => self.start_radio(track),
            MenuAction::PlayNext => self.play_next(track),
            MenuAction::AddToQueue => self.add_to_queue(track),
            MenuAction::OpenAlbum(id) => self.open_album(id, &track.album),
            MenuAction::OpenArtist(id) => self.open_artist(id),
            MenuAction::SongInfoStats => self.open_song_details(),
            MenuAction::SleepIn(minutes) => {
                self.set_sleep_timer(SleepTimer::Countdown {
                    deadline: Instant::now() + Duration::from_secs(minutes * 60),
                    fading_from: None,
                });
                self.toast_info(format!("Playback will stop in {minutes} minutes"));
            }
            MenuAction::SleepAfterSong => {
                self.set_sleep_timer(SleepTimer::EndOfTrack);
                self.toast_info("Playback will stop after this song");
            }
            MenuAction::SleepOff => {
                self.set_sleep_timer(SleepTimer::Off);
                self.toast_info("Sleep timer off");
            }
            MenuAction::Share => {
                ui.ctx()
                    .copy_text(format!("https://music.youtube.com/watch?v={}", track.id));
                self.toast_success("Link copied");
            }
        }
    }

    /// Queues a song to play after the current one.
    pub(super) fn play_next(&mut self, track: Track) {
        self.library.queue.insert(0, track);
        self.save();
        self.toast_info("Plays next");
    }

    pub(super) fn add_to_queue(&mut self, track: Track) {
        self.library.queue.push(track);
        self.save();
        self.toast_info("Added to queue");
    }

    /// Replaces the queue with the song's radio, playing the song first if it is not playing.
    pub(super) fn start_radio(&mut self, track: Track) {
        let origin = format!("{} Radio", track.title);
        if self.current.as_ref().map(Track::key) == Some(track.key()) {
            self.library.queue.clear();
            self.radio_pending = false;
        } else {
            self.start_tracks(vec![track], 0, &origin);
        }
        self.now_origin = origin;
        self.fetch_radio();
        self.save();
    }

    pub(super) fn open_album(&mut self, browse_id: String, name: &str) {
        let title = if name.is_empty() { "Album" } else { name };
        self.open_item(ShelfItem {
            browse_id: Some(browse_id),
            title: title.to_owned(),
            ..Default::default()
        });
    }

    /// Opens a song's album: already known for the playing song, else asked of YouTube.
    pub(super) fn open_track_album(&mut self, track: &Track) {
        let known = self
            .song_info
            .as_ref()
            .filter(|(k, _)| k == track.key())
            .and_then(|(_, i)| i.album_browse_id.clone());
        if let Some(id) = known {
            self.open_album(id, &track.album);
            return;
        }
        self.album_lookup_request += 1;
        let (request, tx, song) = (self.album_lookup_request, self.tx.clone(), track.clone());
        std::thread::spawn(move || {
            let result = services::song_info(&song.id).map_err(err);
            let _ = tx.send(Event::AlbumLookup(request, song, result));
        });
    }

    pub(super) fn album_found(
        &mut self,
        request: u64,
        track: Track,
        result: Result<services::SongInfo, String>,
    ) {
        if request != self.album_lookup_request {
            return;
        }
        match result.map(|info| info.album_browse_id) {
            Ok(Some(id)) => self.open_album(id, &track.album),
            Ok(None) => self.toast_info(format!("No album page found for {}", track.title)),
            Err(e) => self.toast_error(e),
        }
    }
}

/// Compact custom sleep duration row ("5–720 min" input + "Set" button; also submits on Enter).
fn sleep_custom_row(ui: &mut egui::Ui, input_id: egui::Id) -> Option<u64> {
    let mut custom_text = ui
        .data(|d| d.get_temp::<String>(input_id))
        .unwrap_or_default();
    let parsed = parse_custom_sleep_minutes(&custom_text);
    let (row_rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), ROW_HEIGHT + 4.0),
        egui::Sense::hover(),
    );
    widgets::paint(
        ui.painter(),
        Icon::Moon,
        Rect::from_center_size(
            Pos2::new(row_rect.left() + 22.0, row_rect.center().y),
            Vec2::splat(18.0),
        ),
        WHITE,
    );
    let input_rect = Rect::from_min_max(
        Pos2::new(row_rect.left() + 44.0, row_rect.top()),
        Pos2::new(row_rect.right() - 10.0, row_rect.bottom()),
    );
    let mut submitted = false;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(input_rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    let set_width = 52.0;
    let edit = child.add(
        egui::TextEdit::singleline(&mut custom_text)
            .id(input_id.with("edit"))
            .hint_text("5–720 min")
            .margin(TEXT_MARGIN)
            .desired_width((child.available_width() - set_width - 8.0).max(100.0)),
    );
    let enter = edit.lost_focus() && child.input(|i| i.key_pressed(egui::Key::Enter));
    let clicked = child
        .add_enabled(
            parsed.is_some(),
            egui::Button::new("Set").min_size(Vec2::new(set_width, 28.0)),
        )
        .clicked();
    if enter && parsed.is_none() {
        edit.request_focus();
    }
    if enter || clicked {
        submitted = true;
    }
    ui.data_mut(|d| d.insert_temp(input_id, custom_text));
    submitted.then_some(parsed).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT as _, Queryable},
        Harness,
    };

    fn test_app() -> YTDugem {
        let path = std::env::temp_dir()
            .join("ytdugem-sheet-menu-tests-no-data")
            .join("library.json");
        let stats = stats_page::Stats::load(&path);
        let mut app = YTDugem::with_parts(
            Library::default(),
            path,
            true,
            String::new(),
            None,
            stats,
            Integrations::new(),
        );
        app.current = Some(Track {
            id: "video01".into(),
            title: "Kangen".into(),
            artist: "Dewa 19".into(),
            album: "Fixture Album".into(),
            duration: 240.0,
            source: "https://music.youtube.com/watch?v=video01".into(),
            ..Default::default()
        });
        app
    }

    fn menu_harness(app: YTDugem) -> Harness<'static, YTDugem> {
        Harness::builder()
            .with_size(Vec2::new(900.0, 700.0))
            .with_pixels_per_point(1.0)
            .with_context_setup(|ctx| configure_style(ctx, store::Theme::Classic))
            .build_ui_state(
                |ui, app: &mut YTDugem| {
                    let button = ui.button("More");
                    app.more_menu(ui, &button);
                },
                app,
            )
    }

    fn custom_input(n: &egui_kittest::kittest::AccessKitNode<'_>) -> bool {
        n.placeholder() == Some("5–720 min")
    }

    fn open_sleep_submenu(h: &mut Harness<'_, YTDugem>) {
        h.get_by_label("More").click();
        h.run_steps(2);
        h.get_by_label("Sleep timer").click();
        h.run_steps(2);
    }

    #[test]
    fn sleep_remaining_rounds_up_to_whole_minutes() {
        assert_eq!(sleep_remaining(Duration::from_secs(1)), "1 min left");
        assert_eq!(sleep_remaining(Duration::from_secs(60)), "1 min left");
        assert_eq!(sleep_remaining(Duration::from_secs(61)), "2 min left");
        assert_eq!(sleep_remaining(Duration::from_secs(15 * 60)), "15 min left");
        assert_eq!(sleep_remaining(Duration::ZERO), "1 min left");
    }

    #[test]
    fn custom_sleep_input_keeps_popup_open_and_sets_countdown_on_click() {
        let mut h = menu_harness(test_app());
        open_sleep_submenu(&mut h);

        h.get_by(custom_input).click();
        h.run_steps(2);
        assert!(
            egui::Popup::is_any_open(&h.ctx),
            "clicking inside the custom TextEdit must not close the popup"
        );
        assert!(h.get_by_label("Set").accesskit_node().is_disabled());

        h.get_by(custom_input).type_text("4");
        h.run_steps(2);
        assert!(h.get_by_label("Set").accesskit_node().is_disabled());
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert!(
            egui::Popup::is_any_open(&h.ctx),
            "pressing Enter with out-of-range input must keep the popup open"
        );
        assert_eq!(h.state().sleep_timer, SleepTimer::Off);

        h.get_by_role(egui::Role::TextInput).type_text("5");
        h.run_steps(2);
        assert!(!h.get_by_label("Set").accesskit_node().is_disabled());

        h.get_by_label("Set").click();
        h.run_steps(2);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert!(matches!(
            h.state().sleep_timer,
            SleepTimer::Countdown { deadline, fading_from: None }
                if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(44 * 60)
        ));
    }

    #[test]
    fn custom_sleep_input_submits_on_enter_and_turn_off_clears_timer() {
        let mut h = menu_harness(test_app());
        open_sleep_submenu(&mut h);

        h.get_by(custom_input).click();
        h.run_steps(2);
        h.get_by(custom_input).type_text("720");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);

        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert!(matches!(
            h.state().sleep_timer,
            SleepTimer::Countdown { deadline, fading_from: None }
                if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(719 * 60)
        ));

        open_sleep_submenu(&mut h);
        h.get_by_label("Turn off timer").click();
        h.run_steps(2);
        assert_eq!(h.state().sleep_timer, SleepTimer::Off);
    }

    #[test]
    fn song_info_and_stats_menu_entry_opens_modal() {
        let mut h = menu_harness(test_app());
        h.get_by_label("More").click();
        h.run_steps(2);

        h.get_by_label("Stats for nerds").click();
        h.run_steps(2);

        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert!(h.state().song_details.open);
    }
}
