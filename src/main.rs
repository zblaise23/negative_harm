#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use eframe::egui;
use negative_harm::{
    detect_key, harmonize, harmony::NOTE_NAMES, parse, Key, Register, Reharm, Song, Transform,
};

const EXTENSIONS: [&str; 4] = ["gp5", "gp4", "gp3", "gtp"];

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the bundled icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_inner_size([480.0, 440.0])
            .with_min_inner_size([420.0, 380.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Negative Harmony for Guitar Pro",
        options,
        Box::new(|_| {
            let mut app = App::default();
            // Supports "Open with" and dropping a file onto the program icon.
            if let Some(path) = std::env::args_os().nth(1) {
                app.open(PathBuf::from(path));
            }
            Ok(Box::new(app))
        }),
    )
}

struct Loaded {
    path: PathBuf,
    data: Vec<u8>,
    song: Song,
    detected: Key,
}

struct App {
    file: Option<Loaded>,
    tonic: u8,
    /// The neo-Riemannian transformation, or `None` for negative harmony.
    transform: Option<Transform>,
    register: Register,
    /// Result of the last action, and whether it is an error.
    message: Option<(String, bool)>,
}

impl Default for App {
    fn default() -> Self {
        App { file: None, tonic: 0, transform: None, register: Register::Follow, message: None }
    }
}

impl App {
    fn open(&mut self, path: PathBuf) {
        let loaded = std::fs::read(&path)
            .map_err(|e| format!("Could not read the file: {e}"))
            .and_then(|data| {
                let song = parse(&data).map_err(|e| e.to_string())?;
                Ok((data, song))
            });
        match loaded {
            Ok((data, song)) => {
                let detected = detect_key(&song);
                self.tonic = detected.tonic;
                self.file = Some(Loaded { path, data, song, detected });
                self.message = None;
            }
            Err(e) => {
                self.file = None;
                self.message = Some((format!("{}: {e}", file_name(&path)), true));
            }
        }
    }

    fn pick_file(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Open a Guitar Pro file")
            .add_filter("Guitar Pro 1-5", &EXTENSIONS)
            .pick_file();
        if let Some(path) = picked {
            self.open(path);
        }
    }

    fn save(&mut self) {
        let Some(file) = &self.file else { return };
        // The format can't change, so neither should the extension.
        let ext = file.path.extension().unwrap_or_default().to_string_lossy().into_owned();
        let stem = file.path.file_stem().unwrap_or_default().to_string_lossy();
        let (reharm, suffix) = match self.transform {
            None => (Reharm::Negative { tonic: self.tonic }, "negative".to_string()),
            Some(t) => (Reharm::NeoRiemannian(t), format!("neo-Riemannian {}", t.letter())),
        };
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save the harmonized file")
            .add_filter("Guitar Pro", &[&ext])
            .set_file_name(format!("{stem} ({suffix}).{ext}"));
        if let Some(dir) = file.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = dialog.save_file() else { return };
        let out = harmonize(&file.data, &file.song, reharm, self.register);
        self.message = Some(match std::fs::write(&target, out) {
            Ok(()) => (format!("Saved {}", target.display()), false),
            Err(e) => (format!("Could not save the file: {e}"), true),
        });
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.open(path);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
            ui.heading("Negative Harmony for Guitar Pro");

            if ui.button("Open Guitar Pro file...").clicked() {
                self.pick_file();
            }

            if let Some(file) = &self.file {
                ui.separator();
                ui.strong(file_name(&file.path));
                let song = &file.song;
                if !song.title.is_empty() || !song.artist.is_empty() {
                    let parts = [song.artist.as_str(), song.title.as_str()];
                    let parts: Vec<_> = parts.into_iter().filter(|s| !s.is_empty()).collect();
                    ui.label(parts.join(" - "));
                }
                let drums: Vec<_> =
                    song.tracks.iter().filter(|t| t.percussion).map(|t| t.name.trim()).collect();
                let mut tracks = format!("{} tracks", song.tracks.len());
                if !drums.is_empty() {
                    tracks += &format!(". Percussion, left unchanged: {}", drums.join(", "));
                }
                ui.label(tracks);

                egui::Grid::new("options").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Style");
                    let name = |t: Option<Transform>| {
                        t.map_or("Negative harmony", Transform::description)
                    };
                    egui::ComboBox::from_id_salt("style")
                        .width(260.0)
                        .selected_text(name(self.transform))
                        .show_ui(ui, |ui| {
                            for t in std::iter::once(None).chain(Transform::ALL.map(Some)) {
                                ui.selectable_value(&mut self.transform, t, name(t));
                            }
                        });
                    ui.end_row();

                    // The other styles follow the chords, whatever the key.
                    let uses_key = self.transform.is_none();
                    ui.add_enabled(uses_key, egui::Label::new("Key center"));
                    ui.horizontal(|ui| {
                        if !uses_key {
                            ui.disable();
                        }
                        egui::ComboBox::from_id_salt("tonic")
                            .selected_text(NOTE_NAMES[self.tonic as usize])
                            .show_ui(ui, |ui| {
                                for (i, name) in NOTE_NAMES.iter().enumerate() {
                                    ui.selectable_value(&mut self.tonic, i as u8, *name);
                                }
                            });
                        ui.weak(format!("Detected: {}", file.detected));
                    });
                    ui.end_row();

                    ui.label("Register");
                    ui.vertical(|ui| {
                        ui.radio_value(
                            &mut self.register,
                            Register::Follow,
                            "Stay close to the original octave",
                        );
                        ui.radio_value(
                            &mut self.register,
                            Register::Strict,
                            if uses_key {
                                "Strict mirror (one fixed axis per track)"
                            } else {
                                "Strict mirror (one fixed axis per chord)"
                            },
                        );
                    });
                    ui.end_row();
                });

                if ui.button("Harmonize and save as...").clicked() {
                    self.save();
                }
            } else {
                ui.weak("Or drop a .gp5, .gp4, .gp3 or .gtp file here.");
            }

            if let Some((text, is_error)) = &self.message {
                ui.separator();
                let color = if *is_error {
                    ui.visuals().error_fg_color
                } else {
                    ui.visuals().text_color()
                };
                ui.colored_label(color, text);
            }
        });
    }
}
