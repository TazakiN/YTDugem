//! First start (and after an update that pins another tool version): the app cannot play until
//! its tools are downloaded from their own projects (`crate::tools`), so a modal shows the
//! download and, when it fails, why and a Retry.
use super::*;

pub(super) enum ToolEvent {
    Progress(f32),
    Done(Result<(), String>),
}

#[derive(Default)]
pub(super) struct ToolSetup {
    /// The tools still to download; the modal shows while any are.
    pub(super) missing: Vec<String>,
    /// 0 to 1 while downloading.
    pub(super) progress: Option<f32>,
    pub(super) error: Option<String>,
}

impl YTDugem {
    pub fn with_tool_setup(mut self, missing: Vec<String>) -> Self {
        if missing.is_empty() {
            self.preload_audio_devices();
        } else {
            self.tool_setup.missing = missing;
            self.start_tool_setup();
        }
        self
    }

    fn start_tool_setup(&mut self) {
        self.tool_setup.progress = Some(0.0);
        self.tool_setup.error = None;
        let missing = self.tool_setup.missing.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let progress = |f| {
                let _ = tx.send(Event::Tools(ToolEvent::Progress(f)));
            };
            let result = crate::tools::install(&missing, progress).map_err(err);
            let _ = tx.send(Event::Tools(ToolEvent::Done(result)));
        });
    }

    pub(super) fn tool_event(&mut self, event: ToolEvent) {
        match event {
            ToolEvent::Progress(f) => {
                if self.tool_setup.progress.is_some() {
                    self.tool_setup.progress = Some(f);
                }
            }
            ToolEvent::Done(result) => {
                self.tool_setup.progress = None;
                match result {
                    Ok(()) => {
                        self.tool_setup.missing.clear();
                        crate::player::start_spare();
                        self.preload_audio_devices();
                    }
                    Err(e) => self.tool_setup.error = Some(e),
                }
            }
        }
    }

    pub(super) fn tool_setup_dialog(&mut self, ctx: &egui::Context) {
        if self.tool_setup.missing.is_empty() {
            return;
        }
        let mut retry = false;
        egui::Modal::new(egui::Id::unique("tool-setup"))
            .frame(widgets::dialog_card())
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading("Getting the audio tools");
                ui.add_space(6.0);
                muted(
                    ui,
                    &format!(
                        "YTDugem plays and saves music with {}. They are downloaded once, \
                         straight from each project's GitHub releases.",
                        self.tool_setup.missing.join(", ")
                    ),
                );
                ui.add_space(10.0);
                if let Some(f) = self.tool_setup.progress {
                    ui.add(
                        egui::ProgressBar::new(f)
                            .desired_width(400.0)
                            .text(format!("Downloading… {:.0}%", f * 100.0)),
                    );
                } else if let Some(e) = &self.tool_setup.error {
                    ui.label(RichText::new(format!("Download failed: {e}")).color(ERROR));
                    ui.add_space(8.0);
                    retry = widgets::action(ui, widgets::Action::Primary, "Retry").clicked();
                }
            });
        if retry {
            self.start_tool_setup();
        }
    }
}
