//! Settings dialog (upstream `DesktopSettingsSection`s).
use super::*;

impl YTDugem {
    /// Settings modal: grouped navigation and a scrollable content pane.
    pub(super) fn settings_view(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let frame = if self.library.theme == store::Theme::LiquidGlass {
            egui::Frame::window(&ctx.global_style()).inner_margin(0.0)
        } else {
            egui::Frame::new()
                .fill(Color32::from_rgb(30, 32, 28))
                .stroke(Stroke::new(1.0, Color32::from_gray(58)))
                .corner_radius(14.0)
                .inner_margin(0.0)
        };
        let modal = egui::Modal::new(egui::Id::unique("settings-dialog"))
            .backdrop_color(Color32::from_black_alpha(160))
            .frame(frame)
            .show(ctx, |ui| {
                let size = Vec2::new(1000.0, 680.0);
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.allocate_ui_with_layout(
                        Vec2::new(236.0, 680.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(236.0);
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(14, 14))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    egui::Frame::new()
                                        .fill(if self.library.theme == store::Theme::LiquidGlass {
                                            widgets::white_alpha(12)
                                        } else {
                                            Color32::from_rgb(40, 42, 38)
                                        })
                                        .corner_radius(8.0)
                                        .inner_margin(egui::Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                let (r, _) = ui.allocate_exact_size(
                                                    Vec2::splat(15.0),
                                                    egui::Sense::hover(),
                                                );
                                                widgets::paint(
                                                    ui.painter(),
                                                    Icon::Search,
                                                    r,
                                                    MUTED,
                                                );
                                                let input_w =
                                                    (ui.available_width() - 18.0).max(60.0);
                                                ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.settings_query,
                                                    )
                                                    .id(settings_search_id())
                                                    .hint_text(
                                                        RichText::new("Search settings")
                                                            .color(MUTED),
                                                    )
                                                    .frame(bare_text_frame())
                                                    .desired_width(input_w),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new("/")
                                                                .size(11.0)
                                                                .color(MUTED),
                                                        );
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(16.0);
                                    let q = self.settings_query.trim().to_lowercase();
                                    let mut first_group = true;
                                    for (group, entries) in SETTINGS_GROUPS {
                                        let matching: Vec<_> = entries
                                            .iter()
                                            .filter(|(_, label, _)| {
                                                q.is_empty() || label.to_lowercase().contains(&q)
                                            })
                                            .collect();
                                        if matching.is_empty() {
                                            continue;
                                        }
                                        if !first_group {
                                            ui.add_space(14.0);
                                        }
                                        first_group = false;
                                        ui.horizontal(|ui| {
                                            ui.add_space(10.0);
                                            ui.label(
                                                RichText::new(group.to_uppercase())
                                                    .size(11.0)
                                                    .strong()
                                                    .color(MUTED),
                                            );
                                        });
                                        ui.add_space(4.0);
                                        for (section, label, icon) in matching {
                                            let selected = self.settings_section == *section;
                                            let (rect, response) = ui.allocate_exact_size(
                                                Vec2::new(ui.available_width(), 34.0),
                                                egui::Sense::click(),
                                            );
                                            if selected || response.hovered() {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    8.0,
                                                    if selected {
                                                        widgets::white_alpha(22)
                                                    } else {
                                                        widgets::white_alpha(12)
                                                    },
                                                );
                                            }
                                            widgets::paint(
                                                ui.painter(),
                                                *icon,
                                                Rect::from_min_size(
                                                    rect.min + Vec2::new(10.0, 9.0),
                                                    Vec2::splat(16.0),
                                                ),
                                                if selected { ACCENT } else { MUTED },
                                            );
                                            ui.painter().text(
                                                Pos2::new(rect.left() + 36.0, rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                *label,
                                                FontId::proportional(14.0),
                                                if selected {
                                                    WHITE
                                                } else {
                                                    Color32::from_gray(205)
                                                },
                                            );
                                            response.widget_info(|| {
                                                egui::WidgetInfo::labeled(
                                                    egui::Role::Button,
                                                    true,
                                                    *label,
                                                )
                                            });
                                            if response.clicked() {
                                                self.settings_section = *section;
                                            }
                                        }
                                    }
                                });
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        Vec2::new(763.0, 680.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(763.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(24, 12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.set_min_height(32.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "Settings / {}",
                                                if self.settings_query.trim().is_empty() {
                                                    self.settings_section.label()
                                                } else {
                                                    "Search"
                                                }
                                            ))
                                            .size(16.0)
                                            .strong()
                                            .color(WHITE),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let close = widgets::button(
                                                    ui,
                                                    Icon::Close,
                                                    30.0,
                                                    false,
                                                    "Close settings",
                                                );
                                                if close.clicked() {
                                                    self.settings_open = false;
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.separator();
                            egui::ScrollArea::vertical()
                                .id_salt("settings-content")
                                .auto_shrink([false, false])
                                .max_height(ui.available_height())
                                .show(ui, |ui| {
                                    egui::Frame::NONE
                                        .inner_margin(egui::Margin {
                                            left: 24,
                                            right: 24,
                                            top: 18,
                                            bottom: 24,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            self.settings_body(ui);
                                        });
                                });
                        },
                    );
                });
            });
        if modal.should_close() {
            self.settings_open = false;
        }
    }

    /// The Discord card's wording, after upstream's Integrations dialog. `rows[1..=6]` are
    /// lead-with-song, activity, name, the two buttons and the preview.
    fn discord_card_rows(&mut self, ui: &mut egui::Ui, q: &str, rows: &[&str]) {
        use crate::discord::{Activity, APP_NAME, DEFAULT_BUTTONS};
        let mut changed = false;
        let card = &mut self.library.discord;
        if hit(q, rows[1]) {
            changed |= toggle_row(
                ui,
                rows[1],
                "Puts the title on the bold line instead of the artist",
                &mut card.lead_with_song,
            );
        }
        if hit(q, rows[2]) {
            setting_row(ui, rows[2], "The verb shown above the card", |ui| {
                let before = card.activity;
                egui::ComboBox::from_id_salt("discord-activity")
                    .width(240.0)
                    .selected_text(card.activity.label())
                    .show_ui(ui, |ui| {
                        for activity in Activity::ALL {
                            ui.selectable_value(&mut card.activity, activity, activity.label());
                        }
                    });
                changed |= card.activity != before;
            });
        }
        if hit(q, rows[3]) {
            let subtitle = format!("What follows the verb. Leave it empty to use {APP_NAME}.");
            setting_row(ui, rows[3], &subtitle, |ui| {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut card.name)
                            .hint_text(APP_NAME)
                            .char_limit(128)
                            .margin(TEXT_MARGIN)
                            .desired_width(240.0),
                    )
                    .changed();
            });
        }
        for i in 0..2 {
            if !hit(q, rows[4 + i]) {
                continue;
            }
            let subtitle = if i == 0 {
                "Opens the song on YouTube Music. {song_name}, {artist_name} and {album_name} are filled in."
            } else {
                "Opens this project. {song_name}, {artist_name} and {album_name} are filled in."
            };
            setting_row(ui, rows[4 + i], subtitle, |ui| {
                changed |= toggle_switch(ui, &mut card.buttons[i], rows[4 + i]).changed();
                ui.add_space(8.0);
                changed |= ui
                    .add_enabled(
                        card.buttons[i],
                        egui::TextEdit::singleline(&mut card.button_text[i])
                            .hint_text(DEFAULT_BUTTONS[i])
                            .margin(TEXT_MARGIN)
                            .desired_width(240.0),
                    )
                    .changed();
            });
        }
        if hit(q, rows[6]) {
            setting_row(
                ui,
                rows[6],
                "Your profile card, and the line under your name in member lists",
                |_| {},
            );
            let sample = crate::model::Track {
                title: "Song title".into(),
                artist: "Artist".into(),
                duration: 209.0,
                source: "https://music.youtube.com/".into(),
                ..Default::default()
            };
            let (track, position, duration) = match &self.current {
                Some(t) => (
                    t,
                    self.status.position,
                    self.status.duration.max(t.duration),
                ),
                None => (&sample, 90.0, sample.duration),
            };
            let cover = self.current.as_ref().and(self.cover.as_ref());
            discord_preview(ui, card, track, position, duration, cover);
            ui.add_space(14.0);
        }
        if changed {
            self.save();
        }
    }

    pub(super) fn settings_body(&mut self, ui: &mut egui::Ui) {
        self.load_audio_devices();
        let query = self.settings_query.trim().to_lowercase();
        let mut shown = false;

        // Appearance
        let rows = ["Theme"];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Appearance,
            "Appearance",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Appearance", |ui| {
                if hit(&q, rows[0]) {
                    setting_row(
                        ui,
                        rows[0],
                        "Classic flat surfaces, or Liquid Glass: translucent, rounded panels over the artwork",
                        |ui| {
                            use store::Theme;
                            let label = |theme| match theme {
                                Theme::Classic => "Classic",
                                Theme::LiquidGlass => "Liquid Glass",
                            };
                            let mut chosen = self.library.theme;
                            egui::ComboBox::from_id_salt("theme")
                                .width(280.0)
                                .selected_text(label(chosen))
                                .show_ui(ui, |ui| {
                                    for theme in [Theme::Classic, Theme::LiquidGlass] {
                                        ui.selectable_value(&mut chosen, theme, label(theme));
                                    }
                                });
                            if chosen != self.library.theme {
                                self.library.theme = chosen;
                                apply_theme(ui.ctx(), chosen);
                                self.save();
                            }
                        },
                    );
                }
            });
        }

        // Playback
        let rows = [
            "Autoplay similar music",
            "Crossfade",
            "Playback speed",
            "Keep playing in the tray",
            "Skip non-music sections (SponsorBlock)",
            "YouTube Premium audio",
            "Prefer music-only version",
        ];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Playback,
            "Playback",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Playback", |ui| {
                if hit(&q, rows[0]) {
                    let mut on = self.library.autoplay;
                    if toggle_row(
                        ui,
                        rows[0],
                        "When the queue ends, keep playing songs like the last one",
                        &mut on,
                    ) {
                        self.library.autoplay = on;
                        self.maybe_fetch_autoplay();
                        self.save();
                    }
                }
                if hit(&q, rows[4]) {
                    let mut on = self.library.skip_non_music;
                    if toggle_row(
                        ui,
                        rows[4],
                        "Skip intros, outros and talking in music videos, as marked by SponsorBlock users. Sends a short hash of each YouTube video id to sponsor.ajay.app; local files are never looked up.",
                        &mut on,
                    ) {
                        self.library.skip_non_music = on;
                        self.skipper.clear();
                        if let Some(t) = self.current.clone() {
                            self.request_segments(&t);
                        }
                        self.save();
                    }
                }
                if hit(&q, rows[5]) {
                    let mut on = self.library.youtube_premium_audio;
                    if toggle_row(
                        ui,
                        rows[5],
                        "Stream higher-bitrate (~256 kbps) audio when signed in with a YouTube Premium account",
                        &mut on,
                    ) {
                        self.library.youtube_premium_audio = on;
                        self.invalidate_streams();
                        self.save();
                    }
                }
                if hit(&q, rows[6]) {
                    let mut on = self.library.prefer_music_only;
                    if toggle_row(
                        ui,
                        rows[6],
                        "Play the official audio track instead of the music video when YouTube Music offers one",
                        &mut on,
                    ) {
                        self.library.prefer_music_only = on;
                        self.invalidate_streams();
                        self.save();
                    }
                }
                if hit(&q, rows[1]) {
                    setting_row(
                        ui,
                        rows[1],
                        "Blend the end of a song into the next. The next song is prepared while this one plays.",
                        |ui| {
                            let seconds = self.library.crossfade_seconds;
                            ui.label(
                                RichText::new(if seconds == 0 {
                                    "Off".to_owned()
                                } else {
                                    format!("{seconds} s")
                                })
                                .color(MUTED),
                            );
                            let mut value = seconds;
                            if ui
                                .add(egui::Slider::new(&mut value, 0..=12).show_value(false))
                                .changed()
                            {
                                self.library.crossfade_seconds = value;
                                self.save();
                            }
                        },
                    );
                }
                if hit(&q, rows[2]) {
                    setting_row(
                        ui,
                        rows[2],
                        "Applies to the song that is playing now",
                        |ui| {
                            if (self.library.speed - 1.0).abs() > 0.001
                                && icon_action(ui, true, Icon::Reset, "Reset to default").clicked()
                            {
                                self.library.speed = 1.0;
                                let _ = self.player.speed(1.0);
                                self.save();
                            }
                            ui.label(
                                RichText::new(format!("{:.2}×", self.library.speed)).color(MUTED),
                            );
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.library.speed, 0.5..=2.0)
                                        .step_by(0.05)
                                        .show_value(false),
                                )
                                .changed()
                            {
                                let _ = self.player.speed(self.library.speed);
                                self.save();
                            }
                        },
                    );
                }
                #[cfg(windows)]
                if self.tray.is_some() && hit(&q, rows[3]) {
                    let mut on = self.library.close_to_tray;
                    if toggle_row(
                        ui,
                        "Keep playing in the tray",
                        "Closing the window leaves YTDugem playing in the notification area",
                        &mut on,
                    ) {
                        self.library.close_to_tray = on;
                        self.save();
                    }
                }
            });
        }

        // Audio output
        let rows = ["Output device", "WASAPI exclusive mode"];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::AudioOutput,
            "Audio output",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Audio output", |ui| {
                if hit(&q, rows[0]) {
                    let subtitle = if self.audio_devices_loading {
                        "Reading devices from mpv…"
                    } else {
                        "Applies when the next song starts"
                    };
                    setting_row(ui, rows[0], subtitle, |ui| {
                        if icon_action(
                            ui,
                            !self.audio_devices_loading,
                            Icon::Refresh,
                            "Refresh devices",
                        )
                        .clicked()
                        {
                            self.audio_devices_loaded = false;
                            self.load_audio_devices();
                        }
                        let selected = self.library.audio.output_device.clone();
                        egui::ComboBox::from_id_salt("audio-output-device")
                            .width(240.0)
                            .selected_text(if selected.is_empty() {
                                "System default".to_owned()
                            } else {
                                self.audio_devices
                                    .iter()
                                    .find(|(id, _)| *id == selected)
                                    .map_or("Unavailable device".to_owned(), |(_, n)| n.clone())
                            })
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(selected.is_empty(), "System default")
                                    .clicked()
                                {
                                    self.library.audio.output_device.clear();
                                    self.save();
                                }
                                for (id, name) in self.audio_devices.clone() {
                                    if ui.selectable_label(selected == id, name).clicked() {
                                        self.library.audio.output_device = id;
                                        self.save();
                                    }
                                }
                            });
                    });
                }
                #[cfg(windows)]
                if hit(&q, rows[1]) {
                    let mut on = self.library.audio.wasapi_exclusive;
                    if toggle_row(
                        ui,
                        rows[1],
                        "Bypass the Windows mixer on a wasapi/ device; applies to the next song",
                        &mut on,
                    ) {
                        self.library.audio.wasapi_exclusive = on;
                        self.save();
                    }
                }
            });
        }

        // Equalizer
        let rows = [
            "Equalizer",
            "Preset",
            "Stereo balance",
            "Loudness normalization",
            "Skip silence",
        ];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Equalizer,
            "Equalizer",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Equalizer", |ui| {
                if hit(&q, rows[0]) {
                    let mut on = self.library.audio.equalizer_enabled;
                    if toggle_row(
                        ui,
                        rows[0],
                        "Seven bands and balance, applied to the song that is playing",
                        &mut on,
                    ) {
                        self.library.audio.equalizer_enabled = on;
                        self.library.audio.sanitize();
                        self.save();
                        self.apply_audio_settings();
                    }
                }
                if hit(&q, rows[1]) {
                    setting_row(ui, rows[1], "", |ui| {
                        if icon_action(ui, true, Icon::Reset, "Reset to default").clicked() {
                            self.library.audio.equalizer_enabled = false;
                            self.library.audio.equalizer_bands = vec![0.0; 7];
                            self.library.audio.stereo_balance = 0.0;
                            self.save();
                            self.apply_audio_settings();
                        }
                        let current = store::audio_presets()
                            .iter()
                            .find(|(_, b)| self.library.audio.equalizer_bands.as_slice() == *b)
                            .map_or("Custom", |(name, _)| *name);
                        egui::ComboBox::from_id_salt("equalizer-preset")
                            .width(180.0)
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for (name, bands) in store::audio_presets() {
                                    if ui.selectable_label(current == *name, *name).clicked() {
                                        self.library.audio.equalizer_bands = bands.to_vec();
                                        self.library.audio.equalizer_enabled = true;
                                        self.save();
                                        self.apply_audio_settings();
                                    }
                                }
                            });
                    });
                    self.equalizer_bands(ui);
                }
                if hit(&q, rows[2]) {
                    setting_row(ui, rows[2], "", |ui| {
                        let b = self.library.audio.stereo_balance;
                        ui.label(
                            RichText::new(if b.abs() < 0.01 {
                                "Centre".to_owned()
                            } else if b < 0.0 {
                                format!("L {:.0}%", -b * 100.0)
                            } else {
                                format!("R {:.0}%", b * 100.0)
                            })
                            .color(MUTED),
                        );
                        if ui
                            .add(
                                egui::Slider::new(
                                    &mut self.library.audio.stereo_balance,
                                    -1.0..=1.0,
                                )
                                .show_value(false),
                            )
                            .changed()
                        {
                            self.library.audio.sanitize();
                            self.save();
                            self.apply_audio_settings();
                        }
                    });
                }
                if hit(&q, rows[3]) {
                    let mut on = self.library.audio.loudness_normalization;
                    if toggle_row(ui, rows[3], "Even out the volume between songs", &mut on) {
                        self.library.audio.loudness_normalization = on;
                        self.save();
                        self.apply_audio_settings();
                    }
                }
                if hit(&q, rows[4]) {
                    let mut on = self.library.audio.skip_silence;
                    if toggle_row(
                        ui,
                        rows[4],
                        "Trim silence at the start and gaps longer than 2 seconds",
                        &mut on,
                    ) {
                        self.library.audio.skip_silence = on;
                        self.save();
                        self.apply_audio_settings();
                    }
                }
            });
        }

        // Lyrics
        let rows = ["Lyrics lookup", "Translation language", "Providers"];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Lyrics,
            "Lyrics",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Lyrics", |ui| {
                if hit(&q, rows[0]) {
                    let mut on = self.library.lyrics_enabled;
                    if toggle_row(
                        ui,
                        rows[0],
                        "Find timed lyrics for each song from the providers below",
                        &mut on,
                    ) {
                        self.library.lyrics_enabled = on;
                        self.save();
                        self.lyrics_settings_changed(true);
                    }
                }
                if hit(&q, rows[1]) {
                    setting_row(
                        ui,
                        rows[1],
                        "Used by the Translate button in the player",
                        |ui| {
                            let system = translate::system_language();
                            let name = |tag: &str| {
                                translate::LANGUAGES
                                    .iter()
                                    .find(|(t, _)| *t == tag)
                                    .map_or(tag.to_owned(), |(_, n)| (*n).to_owned())
                            };
                            let current = self.library.translation_language.clone();
                            let follows = format!("{} · follows Windows", name(&system));
                            let mut chosen = current.clone();
                            egui::ComboBox::from_id_salt("translation-language")
                                .width(240.0)
                                .selected_text(if current.is_empty() {
                                    follows.clone()
                                } else {
                                    name(&current)
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut chosen, String::new(), follows);
                                    for (tag, label) in translate::LANGUAGES {
                                        ui.selectable_value(&mut chosen, tag.to_owned(), label);
                                    }
                                });
                            if chosen != current {
                                self.set_translation_language(chosen);
                            }
                        },
                    );
                }
                if hit(&q, rows[2]) {
                    setting_row(
                        ui,
                        rows[2],
                        "Tried from the top; untick one to skip it",
                        |ui| {
                            if icon_action(ui, true, Icon::Reset, "Reset to default").clicked() {
                                self.library.lyrics_order = store::lyrics_order_default();
                                self.library.lyrics_sources = store::lyrics_order_default();
                                self.library.lyrics_enabled = true;
                                self.save();
                                self.lyrics_settings_changed(true);
                            }
                        },
                    );
                    self.lyrics_provider_list(ui);
                }
            });
        }

        // Downloads
        let rows = ["Download format", "Download folder"];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Downloads,
            "Downloads",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Downloads", |ui| {
                if hit(&q, rows[0]) {
                    setting_row(
                        ui,
                        rows[0],
                        "Original keeps YouTube's audio as it is",
                        |ui| {
                            let current = services::DOWNLOAD_FORMATS
                                .iter()
                                .find(|(id, _)| *id == self.library.download_format)
                                .unwrap_or(&services::DOWNLOAD_FORMATS[0]);
                            let mut chosen = current.0.to_owned();
                            egui::ComboBox::from_id_salt("download-format")
                                .width(280.0)
                                .selected_text(current.1)
                                .show_ui(ui, |ui| {
                                    for (id, label) in services::DOWNLOAD_FORMATS {
                                        ui.selectable_value(&mut chosen, id.to_owned(), label);
                                    }
                                });
                            if chosen != self.library.download_format {
                                self.library.download_format = chosen;
                                self.save();
                            }
                        },
                    );
                }
                if hit(&q, rows[1]) {
                    let saved = self.library.download_dir.to_string_lossy() == self.download_path;
                    setting_row(
                        ui,
                        rows[1],
                        if saved { "" } else { "Not saved yet" },
                        |ui| {
                            if ui.add_enabled(!saved, egui::Button::new("Save")).clicked() {
                                self.library.download_dir = PathBuf::from(&self.download_path);
                                self.save();
                            }
                            ui.add(
                                egui::TextEdit::singleline(&mut self.download_path)
                                    .margin(TEXT_MARGIN)
                                    .desired_width(300.0),
                            );
                        },
                    );
                }
            });
        }

        // Integrations
        let rows = [
            "Discord Rich Presence",
            "Lead with the song",
            "Activity",
            "Name",
            "First button",
            "Second button",
            "Preview",
            "System media controls",
        ];
        if let Some(q) = settings_group_query(
            &query,
            self.settings_section,
            SettingsSection::Integrations,
            "Integrations",
            &rows,
        ) {
            shown = true;
            settings_group(ui, "Integrations", |ui| {
                if hit(&q, rows[0]) {
                    let status = if !self.library.discord_enabled {
                        "Show what you are listening to on your Discord profile".to_owned()
                    } else {
                        match self.discord.status() {
                            crate::discord::Status::Idle => {
                                "On · shown while a song plays".to_owned()
                            }
                            crate::discord::Status::Waiting => {
                                "On · waiting for Discord".to_owned()
                            }
                            crate::discord::Status::Connected => "On · connected".to_owned(),
                            crate::discord::Status::Error(e) => format!("On · {e}"),
                        }
                    };
                    let mut on = self.library.discord_enabled;
                    if toggle_row(ui, rows[0], &status, &mut on) {
                        self.library.discord_enabled = on;
                        self.save();
                        if !on {
                            self.discord.clear();
                        }
                    }
                }
                if self.library.discord_enabled {
                    self.discord_card_rows(ui, &q, &rows);
                }
                if hit(&q, rows[7]) {
                    setting_row(
                        ui,
                        rows[7],
                        "Media keys and the Windows volume flyout",
                        |ui| {
                            ui.label(
                                RichText::new(if self.integrations.available() {
                                    "Available"
                                } else {
                                    "Unavailable"
                                })
                                .color(MUTED),
                            );
                        },
                    );
                }
            });
        }

        if !query.is_empty() || self.settings_section == SettingsSection::Appearance {
            shown |= self.privacy_settings(ui, &query);
            shown |= self.about_settings(ui, &query);
        }

        if !shown {
            ui.add_space(30.0);
            ui.label(RichText::new("No settings match your search").color(MUTED));
        }
    }
    /// The seven equalizer bands as a graphic equalizer: vertical sliders side by side.
    fn equalizer_bands(&mut self, ui: &mut egui::Ui) {
        const BANDS: [&str; 7] = ["60", "150", "400", "1k", "2.5k", "6k", "14k"];
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 120.0;
            let column = ((ui.available_width() - 20.0) / 7.0).clamp(48.0, 96.0);
            for (index, label) in BANDS.iter().enumerate() {
                ui.allocate_ui_with_layout(
                    Vec2::new(column, 170.0),
                    egui::Layout::top_down(Align::Center),
                    |ui| {
                        let mut gain = self.library.audio.equalizer_bands[index];
                        ui.label(RichText::new(format!("{gain:+.0}")).size(12.0).color(MUTED));
                        if ui
                            .add(
                                egui::Slider::new(&mut gain, -12.0..=12.0)
                                    .vertical()
                                    .show_value(false),
                            )
                            .on_hover_text(format!("{label} Hz · {gain:+.1} dB"))
                            .changed()
                        {
                            self.library.audio.equalizer_bands[index] = gain;
                            self.library.audio.equalizer_enabled = true;
                            self.save();
                            self.apply_audio_settings();
                        }
                        ui.label(RichText::new(*label).size(12.0).color(MUTED));
                    },
                );
            }
        });
        ui.add_space(6.0);
    }
    fn lyrics_provider_list(&mut self, ui: &mut egui::Ui) {
        let ordered = services::lyrics::ordered(&self.library.lyrics_order);
        let mut moved = None;
        egui::Frame::new()
            .fill(Color32::from_black_alpha(40))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                for (index, provider) in ordered.iter().enumerate() {
                    let mut enabled = self
                        .library
                        .lyrics_sources
                        .iter()
                        .any(|id| id == provider.id);
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        ui.label(
                            RichText::new(format!("{}", index + 1))
                                .size(12.0)
                                .color(MUTED),
                        );
                        if ui.checkbox(&mut enabled, provider.label).changed() {
                            if enabled {
                                self.library.lyrics_sources.push(provider.id.into());
                            } else {
                                self.library.lyrics_sources.retain(|id| id != provider.id);
                            }
                            self.save();
                            self.lyrics_settings_changed(true);
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(provider.detail).size(12.5).color(MUTED),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let down = index + 1 < ordered.len();
                            if ui
                                .add_enabled_ui(down, |u| {
                                    widgets::button(u, Icon::Collapse, 26.0, false, "Move down")
                                })
                                .inner
                                .clicked()
                            {
                                moved = Some((index, index + 1));
                            }
                            if ui
                                .add_enabled_ui(index > 0, |u| {
                                    widgets::button(u, Icon::Raise, 26.0, false, "Move up")
                                })
                                .inner
                                .clicked()
                            {
                                moved = Some((index, index - 1));
                            }
                        });
                    });
                }
            });
        if let Some((a, b)) = moved {
            let mut ids: Vec<_> = ordered.iter().map(|p| p.id.to_owned()).collect();
            ids.swap(a, b);
            self.library.lyrics_order = ids;
            self.save();
            self.lyrics_settings_changed(true);
        }
        ui.add_space(6.0);
    }
}
