#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use eframe::egui;
use negative_harm::{
    detect_key, harmonize, harmony::NOTE_NAMES, parse, song::Version, to_gp5, Key, Register,
    Reharm, Song, Transform, EXTENSIONS,
};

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
            .set_title("Open a tab")
            .add_filter("Guitar Pro 1-5, Power Tab, TabIt", &EXTENSIONS)
            .pick_file();
        if let Some(path) = picked {
            self.open(path);
        }
    }

    fn save(&mut self) {
        let Some(file) = &self.file else { return };
        let ext = file.path.extension().unwrap_or_default().to_string_lossy().into_owned();
        let stem = file.path.file_stem().unwrap_or_default().to_string_lossy();
        let (reharm, suffix) = match self.transform {
            None => (Reharm::Negative { tonic: self.tonic }, "negative".to_string()),
            Some(t) => (Reharm::NeoRiemannian(t), format!("neo-Riemannian {}", t.letter())),
        };
        // The file's own format comes first, so it is the default.
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save the harmonized file")
            .add_filter(format!(".{ext} file"), &[&ext])
            .set_file_name(format!("{stem} ({suffix}).{ext}"));
        // Power Tab and TabIt files can also be converted to Guitar Pro 5.
        let convertible = matches!(file.song.version, Version::PowerTab | Version::TabIt(_));
        if convertible {
            dialog = dialog.add_filter("Guitar Pro 5 (.gp5)", &["gp5"]);
        }
        if let Some(dir) = file.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = dialog.save_file() else { return };
        // rfd does not report the chosen filter; the dialog puts its extension on the name.
        let as_gp5 = convertible
            && target.extension().is_some_and(|e| e.eq_ignore_ascii_case("gp5"));
        let mut out = harmonize(&file.data, &file.song, reharm, self.register);
        if as_gp5 {
            // Read the harmonized file back, and write that as Guitar Pro.
            match parse(&out) {
                Ok(song) => out = to_gp5(&song),
                Err(e) => {
                    self.message = Some((format!("Could not convert to Guitar Pro: {e}"), true));
                    return;
                }
            }
        }
        self.message = Some(match std::fs::write(&target, out) {
            Ok(()) => (format!("Saved {}", target.display()), false),
            Err(e) => (format!("Could not save the file: {e}"), true),
        });
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Menu text for a style, with a gap where a double-headed arrow is drawn.
struct StyleLabel {
    text: egui::text::LayoutJob,
    /// Where the gap starts, relative to the text.
    gap: Option<f32>,
}

impl StyleLabel {
    const GAP: f32 = 24.0;

    fn new(ui: &egui::Ui, transform: Option<Transform>) -> Self {
        let font = egui::TextStyle::Button.resolve(ui.style());
        // The placeholder color lets the widget choose the text color.
        let format = egui::TextFormat::simple(font, egui::Color32::PLACEHOLDER);
        let mut text = egui::text::LayoutJob::default();
        let Some(t) = transform else {
            text.append("Negative harmony", 0.0, format);
            return StyleLabel { text, gap: None };
        };
        text.append(&format!("{} (C", t.name()), 0.0, format.clone());
        let gap = ui.fonts(|f| f.layout_job(text.clone())).size().x;
        text.append(&format!("{})", t.image_of_c()), Self::GAP, format);
        StyleLabel { text, gap: Some(gap) }
    }

    /// Draws the arrow over the widget showing this label, which occupies `rect`.
    fn paint_arrow(&self, ui: &egui::Ui, rect: egui::Rect, color: egui::Color32) {
        const MARGIN: f32 = 5.0;
        const HEAD: f32 = 3.0;
        let Some(gap) = self.gap else { return };
        let start = rect.left() + ui.spacing().button_padding.x + gap;
        let left = egui::pos2(start + MARGIN, rect.center().y);
        let right = egui::pos2(start + Self::GAP - MARGIN, rect.center().y);
        let stroke = egui::Stroke::new(1.2, color);
        ui.painter().line_segment([left, right], stroke);
        for (tip, back) in [(left, HEAD), (right, -HEAD)] {
            let head =
                vec![tip + egui::vec2(back, -HEAD), tip, tip + egui::vec2(back, HEAD)];
            ui.painter().add(egui::Shape::line(head, stroke));
        }
    }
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

            if ui.button("Open tab...").clicked() {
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
                    let label = StyleLabel::new(ui, self.transform);
                    let combo = egui::ComboBox::from_id_salt("style")
                        .width(260.0)
                        .selected_text(label.text.clone())
                        .show_ui(ui, |ui| {
                            for t in std::iter::once(None).chain(Transform::ALL.map(Some)) {
                                let label = StyleLabel::new(ui, t);
                                let selected = self.transform == t;
                                let item = ui.selectable_label(selected, label.text.clone());
                                let visuals = ui.style().interact_selectable(&item, selected);
                                label.paint_arrow(ui, item.rect, visuals.text_color());
                                if item.clicked() {
                                    self.transform = t;
                                }
                            }
                        });
                    let visuals = if combo.inner.is_some() {
                        &ui.visuals().widgets.open
                    } else {
                        ui.style().interact(&combo.response)
                    };
                    label.paint_arrow(ui, combo.response.rect, visuals.text_color());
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
                ui.weak("Or drop a .gp5, .gp4, .gp3, .gtp, .ptb or .tbt file here.");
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
