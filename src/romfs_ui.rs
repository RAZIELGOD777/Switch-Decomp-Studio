use super::*;
use crate::romfs::{Image, Progress};
use std::{io, thread::JoinHandle};

fn size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    } else if n >= 1 << 20 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        format!("{n} bytes")
    }
}
type Job = JoinHandle<io::Result<Arc<Image>>>;
#[derive(Default)]
pub(super) struct Panel {
    input: Option<PathBuf>,
    dest: Option<PathBuf>,
    image: Option<Arc<Image>>,
    job: Option<Job>,
    progress: Arc<Progress>,
    error: Option<String>,
    done: bool,
    closing: bool,
    /// extract as soon as the image is open (the game card's Extract RomFS)
    auto: bool,
    /// set when an automatic extraction ends: Some(true) = extracted
    pub(super) outcome: Option<bool>,
}
impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn for_game(&mut self, root: &Path) {
        if !self.busy() {
            *self = Self {
                dest: Some(root.join("romfs")),
                ..Default::default()
            };
        }
    }
    /// open a dump (or image) and extract it into `root/romfs` without further clicks
    pub(super) fn extract_into(&mut self, input: PathBuf, root: &Path) {
        if self.busy() {
            return;
        }
        self.for_game(root);
        self.auto = true;
        self.open(input);
    }
    pub(super) fn open(&mut self, path: PathBuf) {
        if self.busy() {
            return;
        }
        self.input = Some(path.clone());
        self.image = None;
        self.error = None;
        self.done = false;
        self.progress = Arc::default();
        let p = self.progress.clone();
        self.job = Some(std::thread::spawn(move || {
            Image::open(&path, &p).map(Arc::new)
        }));
    }
    fn extract(&mut self) {
        let (Some(image), Some(dest)) = (self.image.clone(), self.dest.clone()) else {
            return;
        };
        self.progress = Arc::default();
        let p = self.progress.clone();
        self.error = None;
        self.job = Some(std::thread::spawn(move || {
            image.extract(&dest, &p)?;
            Ok(image)
        }));
    }
    pub(super) fn tick(&mut self, ctx: &egui::Context) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        if !job.is_finished() {
            if ctx.input(|i| i.viewport().close_requested()) {
                self.progress.cancel.store(true, Ordering::Relaxed);
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        let job = self.job.take().unwrap();
        match job.join() {
            Ok(Ok(img)) => {
                self.done = self.image.is_some();
                self.image = Some(img);
                if self.auto {
                    if self.done {
                        self.auto = false;
                        self.outcome = Some(true);
                    } else if !self.closing && self.dest.as_ref().is_some_and(|d| d.symlink_metadata().is_err()) {
                        self.extract();
                    } else {
                        self.auto = false;
                        self.outcome = Some(false);
                        self.error = Some("A romfs folder already exists here.".into());
                    }
                }
            }
            Ok(Err(e)) => self.error = Some(e.to_string()),
            Err(_) => self.error = Some("The RomFS worker stopped unexpectedly.".into()),
        }
        if self.error.is_some() && self.auto {
            self.auto = false;
            self.outcome = Some(false);
        }
        if self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    pub(super) fn draw(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            "",
            "RomFS Extractor",
            "Extract a game's data from its dump (.xci / .nsp), a plain Switch RomFS image, or a homebrew NRO.",
        );
        let busy = self.busy();
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold("01    Source image", 17.).color(ACCENT_CYAN));
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new("Choose file…"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Game dump, RomFS or homebrew", &["xci", "nsp", "bin", "romfs", "nro", "img"])
                        .add_filter("All files", &["*"])
                        .pick_file()
                    {
                        self.open(path);
                    }
                }
                if let Some(path) = &self.input {
                    ui.label(path.display().to_string());
                } else {
                    ui.label("or drop a file here");
                }
            });
            ui.small("Game dumps are decrypted with your own prod.keys (set in Settings); title.keys beside it is read for eShop titles.");
            if let Some(img) = &self.image {
                ui.add_space(8.);
                ui.label(bold(
                    format!(
                        "{}   ·   {} files   ·   {} folders   ·   {}",
                        img.kind,
                        img.files,
                        img.dirs(),
                        size(img.bytes)
                    ),
                    15.,
                ));
                ui.collapsing("Preview paths", |ui| {
                    for path in img.sample() {
                        ui.monospace(path.display().to_string());
                    }
                });
            }
        });
        ui.add_space(14.);
        card_frame().show(ui,|ui|{
            ui.set_width(ui.available_width());
            ui.label(bold("02    Destination",17.).color(ACCENT_CYAN));
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(!busy,egui::Button::new("Choose folder…")).clicked(){
                    if let Some(path)=rfd::FileDialog::new().pick_folder(){
                        self.dest=Some(path.join("romfs"));
                        self.done=false;
                        if self.image.is_some(){self.error=None;}
                    }
                }
                if let Some(path)=&self.dest{ui.label(path.display().to_string());}
            });
            ui.small("Select the game folder containing exefs, or any output folder. A new romfs folder will be created inside.");
        });
        ui.add_space(14.);
        if self.busy() {
            if let Some(img) = &self.image {
                let bytes = self.progress.bytes.load(Ordering::Relaxed);
                let files = self.progress.files.load(Ordering::Relaxed);
                let ratio = if img.bytes == 0 {
                    files as f32 / img.files as f32
                } else {
                    bytes as f32 / img.bytes as f32
                };
                ui.add(egui::ProgressBar::new(ratio).text(format!(
                    "{} of {}   ·   {files} files",
                    size(bytes),
                    size(img.bytes)
                )));
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading directory tables…");
                });
            }
            if ui.button("Cancel").clicked() {
                self.progress.cancel.store(true, Ordering::Relaxed);
            }
        } else if self.done {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ACCENT_GREEN, "Extraction complete");
                if ui.button("Open romfs folder").clicked() {
                    if let Some(p) = &self.dest {
                        let _ = Command::new("xdg-open").arg(p).spawn();
                    }
                }
            });
        } else {
            let exists = self
                .dest
                .as_ref()
                .is_some_and(|p| p.symlink_metadata().is_ok());
            let enabled = self.image.is_some() && self.dest.is_some() && !exists;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        enabled,
                        big_button("Extract RomFS", Color32::from_rgb(0, 107, 149), enabled),
                    )
                    .clicked()
                {
                    self.extract();
                }
                if exists {
                    ui.colored_label(
                        ACCENT_AMBER,
                        "A romfs folder already exists here. Choose another destination.",
                    );
                } else {
                    ui.small("Existing files are preserved.");
                }
            });
        }
        if let Some(e) = &self.error {
            ui.add_space(8.);
            ui.colored_label(ACCENT_AMBER, e);
        }
    }
}
impl eframe::App for Panel {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.tick(ctx);
        if let Some(file) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            self.open(file);
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG_ROOT).inner_margin(Margin::same(24)))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.draw(ui));
            });
    }
}
pub fn standalone(path: Option<PathBuf>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RomFS Extractor")
            .with_app_id("switch-romfs-extractor")
            .with_inner_size([800., 540.])
            .with_min_inner_size([490., 380.]),
        ..Default::default()
    };
    eframe::run_native(
        "RomFS Extractor",
        options,
        Box::new(move |cc| {
            SwitchStudioApp::apply_theme(&cc.egui_ctx);
            let mut panel = Panel::default();
            if let Some(p) = path {
                panel.open(p);
            }
            Ok(Box::new(panel))
        }),
    )
}
