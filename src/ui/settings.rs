//! Settings dialog (upstream `DesktopSettingsSection`s).
use super::*;

/// Consistent desktop control styling scoped to the Settings modal.
fn apply_settings_control_style(ui: &mut egui::Ui, is_glass: bool) {
    let s = ui.style_mut();
    s.spacing.button_padding = Vec2::new(12.0, 6.0);
    s.text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(13.5));
    let v = &mut s.visuals;
    v.widgets.noninteractive.corner_radius = egui::CornerRadius::same(8);
    let (inactive, hovered, active, open) = if is_glass {
        (
            (Color32::from_rgb(41, 45, 53), Color32::from_rgb(60, 65, 75)),
            (Color32::from_rgb(51, 56, 66), Color32::from_rgb(78, 84, 96)),
            (
                Color32::from_rgb(60, 66, 78),
                Color32::from_rgb(92, 99, 112),
            ),
            (Color32::from_rgb(48, 53, 63), Color32::from_rgb(76, 82, 94)),
        )
    } else {
        (
            (Color32::from_rgb(40, 42, 38), Color32::from_rgb(58, 61, 56)),
            (Color32::from_rgb(50, 53, 48), Color32::from_rgb(74, 78, 72)),
            (Color32::from_rgb(58, 62, 56), Color32::from_rgb(88, 92, 85)),
            (Color32::from_rgb(47, 50, 45), Color32::from_rgb(72, 76, 70)),
        )
    };
    for (state, (fill, rim)) in [
        (&mut v.widgets.inactive, inactive),
        (&mut v.widgets.hovered, hovered),
        (&mut v.widgets.active, active),
        (&mut v.widgets.open, open),
    ] {
        state.weak_bg_fill = fill;
        state.bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, rim);
        state.corner_radius = egui::CornerRadius::same(8);
    }
}

impl YTDugem {
    /// Settings modal: grouped navigation and a scrollable content pane.
    pub(super) fn settings_view(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let is_glass = self.library.theme == store::Theme::LiquidGlass;
        let outer_radius: u8 = if is_glass { 16 } else { 14 };
        let (modal_fill, modal_rim, sidebar_fill, hairline) = if is_glass {
            (
                Color32::from_rgba_unmultiplied(21, 23, 28, 246),
                Color32::from_rgb(50, 54, 64),
                Color32::from_rgba_unmultiplied(15, 17, 21, 252),
                Color32::from_rgb(38, 41, 49),
            )
        } else {
            (
                Color32::from_rgb(22, 23, 21),
                Color32::from_rgb(48, 51, 46),
                Color32::from_rgb(17, 18, 16),
                Color32::from_rgb(38, 40, 36),
            )
        };
        let frame = egui::Frame::new()
            .fill(modal_fill)
            .stroke(Stroke::new(1.0, modal_rim))
            .corner_radius(egui::CornerRadius::same(outer_radius))
            .shadow(egui::epaint::Shadow {
                offset: [0, 16],
                blur: 44,
                spread: 0,
                color: Color32::from_black_alpha(155),
            })
            .inner_margin(0.0);

        let viewport = ctx.content_rect().size();
        let total_w = (viewport.x - 48.0).clamp(640.0, 940.0);
        let total_h = (viewport.y - 48.0).clamp(460.0, 640.0);
        let sidebar_w = 228.0_f32.min(total_w * 0.34);
        let content_w = (total_w - sidebar_w - 1.0).max(360.0);

        let modal = egui::Modal::new(egui::Id::unique("settings-dialog"))
            .backdrop_color(Color32::from_black_alpha(180))
            .frame(frame)
            .show(ctx, |ui| {
                apply_settings_control_style(ui, is_glass);
                let size = Vec2::new(total_w, total_h);
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // Left navigation rail on a slightly deeper surface.
                    let sidebar_frame = egui::Frame::new()
                        .fill(sidebar_fill)
                        .corner_radius(egui::CornerRadius {
                            nw: outer_radius,
                            sw: outer_radius,
                            ne: 0,
                            se: 0,
                        })
                        .inner_margin(egui::Margin::symmetric(14, 16));
                    ui.allocate_ui_with_layout(
                        Vec2::new(sidebar_w, total_h),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_min_size(Vec2::new(sidebar_w, total_h));
                            ui.set_max_size(Vec2::new(sidebar_w, total_h));
                            sidebar_frame.show(ui, |ui| {
                                ui.set_min_height(total_h - 32.0);
                                ui.set_width(sidebar_w - 28.0);
                                ui.spacing_mut().item_spacing.y = 2.0;

                                // Search box with focus rim, `/` keycap hint, and clear button.
                                let search_focused =
                                    ui.ctx().memory(|m| m.has_focus(settings_search_id()));
                                let search_fill = if is_glass {
                                    Color32::from_rgb(25, 28, 34)
                                } else {
                                    Color32::from_rgb(26, 28, 25)
                                };
                                let search_rim = if search_focused {
                                    Color32::from_rgba_unmultiplied(
                                        ACCENT.r(),
                                        ACCENT.g(),
                                        ACCENT.b(),
                                        150,
                                    )
                                } else {
                                    hairline
                                };
                                egui::Frame::new()
                                    .fill(search_fill)
                                    .stroke(Stroke::new(1.0, search_rim))
                                    .corner_radius(8.0)
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 7.0;
                                            let (r, _) = ui.allocate_exact_size(
                                                Vec2::splat(14.0),
                                                egui::Sense::hover(),
                                            );
                                            widgets::paint(
                                                ui.painter(),
                                                Icon::Search,
                                                r,
                                                if search_focused { WHITE } else { MUTED },
                                            );
                                            let input_w = (ui.available_width() - 24.0).max(60.0);
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.settings_query,
                                                )
                                                .id(settings_search_id())
                                                .hint_text(
                                                    RichText::new("Search settings")
                                                        .size(13.5)
                                                        .color(MUTED),
                                                )
                                                .font(FontId::proportional(13.5))
                                                .frame(bare_text_frame())
                                                .desired_width(input_w),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if !self.settings_query.is_empty() {
                                                        let (cr, resp) = ui.allocate_exact_size(
                                                            Vec2::splat(18.0),
                                                            egui::Sense::click(),
                                                        );
                                                        if resp.hovered() {
                                                            ui.ctx().set_cursor_icon(
                                                                egui::CursorIcon::PointingHand,
                                                            );
                                                            ui.painter().rect_filled(
                                                                cr,
                                                                4.0,
                                                                widgets::white_alpha(18),
                                                            );
                                                        }
                                                        widgets::paint(
                                                            ui.painter(),
                                                            Icon::Close,
                                                            cr.shrink(3.5),
                                                            MUTED,
                                                        );
                                                        resp.widget_info(|| {
                                                            egui::WidgetInfo::labeled(
                                                                egui::Role::Button,
                                                                true,
                                                                "Clear search",
                                                            )
                                                        });
                                                        if resp.clicked() {
                                                            self.settings_query.clear();
                                                        }
                                                    } else {
                                                        let (kr, _) = ui.allocate_exact_size(
                                                            Vec2::splat(18.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().rect(
                                                            kr,
                                                            4.0,
                                                            Color32::from_rgb(34, 37, 44),
                                                            Stroke::new(
                                                                1.0,
                                                                Color32::from_rgb(52, 56, 64),
                                                            ),
                                                            egui::StrokeKind::Inside,
                                                        );
                                                        ui.painter().text(
                                                            kr.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            "/",
                                                            FontId::proportional(11.0),
                                                            MUTED,
                                                        );
                                                    }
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
                                                .size(10.5)
                                                .strong()
                                                .color(Color32::from_white_alpha(95)),
                                        );
                                    });
                                    ui.add_space(5.0);
                                    for (section, label, icon) in matching {
                                        let selected = self.settings_section == *section;
                                        let (rect, response) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 32.0),
                                            egui::Sense::click(),
                                        );
                                        if response.hovered() {
                                            ui.ctx()
                                                .set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if selected {
                                            let accent_fill = Color32::from_rgba_unmultiplied(
                                                ACCENT.r(),
                                                ACCENT.g(),
                                                ACCENT.b(),
                                                22,
                                            );
                                            let accent_rim = Color32::from_rgba_unmultiplied(
                                                ACCENT.r(),
                                                ACCENT.g(),
                                                ACCENT.b(),
                                                46,
                                            );
                                            ui.painter().rect(
                                                rect,
                                                8.0,
                                                accent_fill,
                                                Stroke::new(1.0, accent_rim),
                                                egui::StrokeKind::Inside,
                                            );
                                            let pill = Rect::from_center_size(
                                                Pos2::new(rect.left() + 3.0, rect.center().y),
                                                Vec2::new(3.0, 14.0),
                                            );
                                            ui.painter().rect_filled(pill, 1.5, ACCENT);
                                        } else if response.hovered() {
                                            ui.painter().rect_filled(
                                                rect,
                                                8.0,
                                                widgets::white_alpha(10),
                                            );
                                        }
                                        widgets::paint(
                                            ui.painter(),
                                            *icon,
                                            Rect::from_center_size(
                                                Pos2::new(rect.left() + 19.0, rect.center().y),
                                                Vec2::splat(15.0),
                                            ),
                                            if selected {
                                                ACCENT
                                            } else if response.hovered() {
                                                Color32::from_gray(220)
                                            } else {
                                                MUTED
                                            },
                                        );
                                        ui.painter().text(
                                            Pos2::new(rect.left() + 36.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            *label,
                                            if selected {
                                                bold(13.5)
                                            } else {
                                                FontId::proportional(13.5)
                                            },
                                            if selected || response.hovered() {
                                                WHITE
                                            } else {
                                                Color32::from_gray(200)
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

                    // Crisp 1px vertical hairline between rail and content.
                    let (vline, _) =
                        ui.allocate_exact_size(Vec2::new(1.0, total_h), egui::Sense::hover());
                    ui.painter().vline(
                        vline.center().x,
                        vline.y_range(),
                        Stroke::new(1.0, hairline),
                    );

                    // Right content pane.
                    ui.allocate_ui_with_layout(
                        Vec2::new(content_w, total_h),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(content_w);
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let searching = !self.settings_query.trim().is_empty();
                            let (header_title, header_sub) = if searching {
                                ("Search results", "Matching settings across all sections")
                            } else {
                                (
                                    self.settings_section.label(),
                                    self.settings_section.description(),
                                )
                            };
                            egui::Frame::NONE
                                .inner_margin(egui::Margin {
                                    left: 26,
                                    right: 20,
                                    top: 16,
                                    bottom: 14,
                                })
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.label(
                                                RichText::new(header_title)
                                                    .font(bold(18.0))
                                                    .color(WHITE),
                                            );
                                            ui.label(
                                                RichText::new(header_sub).size(12.5).color(MUTED),
                                            );
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let close = widgets::button(
                                                    ui,
                                                    Icon::Close,
                                                    28.0,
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
                            let (hline, _) = ui.allocate_exact_size(
                                Vec2::new(content_w, 1.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().hline(
                                hline.x_range(),
                                hline.center().y,
                                Stroke::new(1.0, hairline),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("settings-content")
                                .auto_shrink([false, false])
                                .max_height(ui.available_height())
                                .show(ui, |ui| {
                                    egui::Frame::NONE
                                        .inner_margin(egui::Margin {
                                            left: 26,
                                            right: 16,
                                            top: 20,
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
                                .width(190.0)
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
                                .width(220.0)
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
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("No settings match your search")
                        .size(14.5)
                        .color(MUTED),
                );
            });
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
        let is_glass = glass(ui);
        let (list_fill, list_rim, row_divider) = if is_glass {
            (
                Color32::from_rgb(22, 24, 29),
                Color32::from_rgb(42, 46, 54),
                Color32::from_rgb(35, 38, 46),
            )
        } else {
            (
                Color32::from_rgb(23, 25, 22),
                Color32::from_rgb(41, 44, 39),
                Color32::from_rgb(35, 37, 33),
            )
        };
        let mut moved = None;
        egui::Frame::new()
            .fill(list_fill)
            .stroke(Stroke::new(1.0, list_rim))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(0, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, provider) in ordered.iter().enumerate() {
                    if index > 0 {
                        let r = ui.max_rect();
                        let y = ui.cursor().top();
                        ui.painter().hline(
                            (r.left() + 12.0)..=(r.right() - 12.0),
                            y,
                            Stroke::new(1.0, row_divider),
                        );
                    }
                    let mut enabled = self
                        .library
                        .lyrics_sources
                        .iter()
                        .any(|id| id == provider.id);
                    let mut toggled = false;
                    egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 12,
                            right: 8,
                            top: 5,
                            bottom: 5,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.set_min_height(28.0);
                                ui.spacing_mut().item_spacing.x = 10.0;

                                // Fixed-width right-aligned rank number so 1..9 and 10+ align.
                                let (rank_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(20.0, 28.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().text(
                                    Pos2::new(rank_rect.right(), rank_rect.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    format!("{}", index + 1),
                                    FontId::proportional(11.5),
                                    Color32::from_rgb(116, 120, 128),
                                );

                                // Custom accent checkbox.
                                let (cb_rect, cb_resp) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
                                if cb_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                cb_resp.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::CheckBox,
                                        true,
                                        enabled,
                                        provider.label,
                                    )
                                });
                                if cb_resp.clicked() {
                                    enabled = !enabled;
                                    toggled = true;
                                }
                                if enabled {
                                    let fill = if cb_resp.hovered() {
                                        Color32::from_rgb(192, 222, 172)
                                    } else {
                                        ACCENT
                                    };
                                    ui.painter().rect_filled(cb_rect, 4.0, fill);
                                    let check = Stroke::new(1.8, Color32::from_rgb(18, 22, 16));
                                    let p1 = cb_rect.min + Vec2::new(3.8, 8.2);
                                    let p2 = cb_rect.min + Vec2::new(6.8, 11.2);
                                    let p3 = cb_rect.min + Vec2::new(12.2, 5.2);
                                    ui.painter().line_segment([p1, p2], check);
                                    ui.painter().line_segment([p2, p3], check);
                                } else {
                                    ui.painter().rect(
                                        cb_rect,
                                        4.0,
                                        Color32::from_rgb(33, 36, 43),
                                        Stroke::new(
                                            1.0,
                                            if cb_resp.hovered() {
                                                Color32::from_rgb(104, 110, 122)
                                            } else {
                                                Color32::from_rgb(68, 73, 84)
                                            },
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                }

                                // Fixed-width provider name column (also toggles on click).
                                let name_color = if enabled {
                                    WHITE
                                } else {
                                    Color32::from_rgb(132, 136, 142)
                                };
                                let detail_color = if enabled {
                                    Color32::from_rgb(148, 152, 158)
                                } else {
                                    Color32::from_rgb(98, 102, 108)
                                };
                                let name_w = 160.0;
                                let (name_rect, name_resp) = ui.allocate_exact_size(
                                    Vec2::new(name_w, 28.0),
                                    egui::Sense::click(),
                                );
                                if name_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if name_resp.clicked() {
                                    enabled = !enabled;
                                    toggled = true;
                                }
                                ui.painter().text(
                                    Pos2::new(name_rect.left(), name_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    provider.label,
                                    FontId::proportional(13.5),
                                    name_color,
                                );

                                // Flexible description column, left-aligned, leaving space for reorder buttons.
                                let desc_w = (ui.available_width() - 68.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(desc_w, 28.0),
                                    egui::Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_max_width(desc_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(provider.detail)
                                                    .size(12.5)
                                                    .color(detail_color),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );

                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    let down = index + 1 < ordered.len();
                                    if ui
                                        .add_enabled_ui(down, |u| {
                                            widgets::button(
                                                u,
                                                Icon::Collapse,
                                                26.0,
                                                false,
                                                "Move down",
                                            )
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
                        });
                    if toggled {
                        if enabled {
                            self.library.lyrics_sources.push(provider.id.into());
                        } else {
                            self.library.lyrics_sources.retain(|id| id != provider.id);
                        }
                        self.save();
                        self.lyrics_settings_changed(true);
                    }
                }
            });
        if let Some((a, b)) = moved {
            let mut ids: Vec<_> = ordered.iter().map(|p| p.id.to_owned()).collect();
            ids.swap(a, b);
            self.library.lyrics_order = ids;
            self.save();
            self.lyrics_settings_changed(true);
        }
        ui.add_space(12.0);
    }
}
