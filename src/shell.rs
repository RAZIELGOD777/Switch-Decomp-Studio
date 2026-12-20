//! The window's layout, after Dreamcast Studio: a game library in the sidebar, a card for the selected
//! game (its steps and every action as buttons), and the studio's pages as tabs under it.

use super::*;
use crate::target::{Platform, Target};

/// One game in the library: a dump in the games folder, its extracted ExeFS, or both
#[derive(Clone)]
pub(super) struct LibGame {
    pub name: String,
    pub dump: Option<PathBuf>,
    pub extracted: Option<PathBuf>,
}

impl LibGame {
    pub fn key(&self) -> PathBuf {
        self.dump.clone().or_else(|| self.extracted.clone()).unwrap_or_default()
    }
    /// the title ID at the end of the extracted folder's name
    pub fn title_id(&self) -> Option<String> {
        let n = self.extracted.as_ref()?.file_name()?.to_string_lossy().into_owned();
        let id = n.rsplit('_').next()?;
        (id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())).then(|| id.to_string())
    }
}

/// What the selected game has done so far (re-read every 2 s, not on every frame)
#[derive(Default, Clone)]
pub(super) struct CardState {
    pub imported: bool,
    pub analysed: bool,
    pub exported: bool,
    pub romfs: bool,
    pub cpp: bool,
    pub rust: bool,
    pub built: bool,
    pub native: bool,
    pub playable: bool,
    pub problem: Option<String>,
    pub project: Option<PathBuf>,
}

/// the name extract_exefs gives a dump's folder, without the title ID
fn clean_stem(dump: &Path) -> String {
    let stem = dump.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let c: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    c.trim_matches('_').to_string()
}

fn pretty(name: &str) -> String {
    let n = name.replace('_', " ");
    let n = n.split(" (").next().unwrap_or(&n).trim().to_string();
    // "Legend of Zelda, The - …" style names from dumps keep their commas; folder names lost them
    n.split("  ").next().unwrap_or(&n).trim().to_string()
}

/// the project.json "source_binary" of a Ghidra project folder
fn project_source(dir: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("project.json")).ok()?).ok()?;
    v["source_binary"].as_str().map(|s| s.to_string())
}

/// a step chip: ① Imported, green when done, amber while running
fn chip(ui: &mut egui::Ui, num: &str, label: &str, on: bool, running: bool) {
    let (fill, stroke, col) = if running {
        (ACCENT_AMBER.gamma_multiply(0.16), ACCENT_AMBER, ACCENT_AMBER)
    } else if on {
        (ACCENT_GREEN.gamma_multiply(0.14), ACCENT_GREEN.gamma_multiply(0.8), Color32::from_rgb(0x86, 0xEF, 0xAC))
    } else {
        (Color32::TRANSPARENT, BORDER, TEXT_MUTED)
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0f32, stroke))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                ui.label(bold(num, 13.0).color(col));
                ui.label(bold(label, 13.0).color(col));
            });
        });
}

/// a filled action button in one colour, like Dreamcast Studio's glowing buttons
fn action(text: &str, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(bold(text, 14.5).color(Color32::WHITE))
        .fill(fill)
        .stroke(Stroke::new(1.0f32, fill.gamma_multiply(1.3)))
        .corner_radius(CornerRadius::same(12))
        .min_size(Vec2::new(0.0, 40.0))
}

/// an outlined button tinted with a colour (the second row and the quieter actions)
fn outline(text: &str, tint: Color32) -> egui::Button<'static> {
    egui::Button::new(bold(text, 13.5).color(TEXT_PRIMARY))
        .fill(tint.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0f32, tint.gamma_multiply(0.7)))
        .corner_radius(CornerRadius::same(12))
        .min_size(Vec2::new(0.0, 36.0))
}

impl SwitchStudioApp {
    /// the library: dumps in the games folder and games already extracted, re-read every 10 s
    pub(super) fn scan_library(&mut self, force: bool) {
        if !force && self.games_scanned.map(|t| t.elapsed().as_secs() < 10).unwrap_or(false) {
            return;
        }
        self.games_scanned = Some(std::time::Instant::now());
        let dir = self.settings.games_folder();
        let mut dumps: Vec<PathBuf> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && crate::nx_container::is_container(p))
            .collect();
        dumps.sort();
        self.games = dumps.clone();
        let mut extracted: Vec<PathBuf> = fs::read_dir(PathBuf::from(&self.settings.projects_dir).join("_extracted"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && (p.join("exefs").join("main").is_file() || p.join("main").is_file()))
            .collect();
        extracted.sort();
        let mut lib: Vec<LibGame> = Vec::new();
        for d in dumps {
            let stem = clean_stem(&d);
            let ex = extracted
                .iter()
                .position(|e| e.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{stem}_"))))
                .map(|i| extracted.remove(i));
            let name = d.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            lib.push(LibGame { name: pretty(&name), dump: Some(d), extracted: ex });
        }
        for e in extracted {
            let n = e.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let base = n.rsplit_once('_').map(|(a, _)| a.to_string()).unwrap_or(n.clone());
            lib.push(LibGame { name: pretty(&base), dump: None, extracted: Some(e) });
        }
        lib.sort_by_key(|g| g.name.to_lowercase());
        self.library = lib;
        self.meta_wanted = true;
    }

    pub(super) fn lib_game(&self) -> Option<&LibGame> {
        let k = self.lib_sel.as_ref()?;
        self.library.iter().find(|g| &g.key() == k)
    }

    fn native_game(&self, g: &LibGame) -> Option<crate::native::Game> {
        crate::native::Game::new(g.extracted.as_ref()?, Path::new(&self.settings.projects_dir)).ok()
    }

    /// the newest Ghidra project made from this game's ExeFS
    fn find_project(&self, ex: &Path) -> Option<PathBuf> {
        let ex = ex.to_string_lossy().into_owned();
        fs::read_dir(&self.settings.projects_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| project_source(p).is_some_and(|s| s.starts_with(&ex)))
            .max_by_key(|p| p.join("project.json").metadata().and_then(|m| m.modified()).ok())
    }

    pub(super) fn select_game(&mut self, key: PathBuf) {
        self.lib_sel = Some(key);
        self.card_state = None;
        let Some(g) = self.lib_game().cloned() else { return };
        if let Some(ex) = &g.extracted {
            // list its modules (fast for a folder), so Decompile is ready; only errors are worth a notice
            self.load_input_path(ex.clone());
            if self.status_toast.as_ref().is_some_and(|t| !t.1) {
                self.status_toast = None;
            }
            if let Some(p) = self.find_project(ex) {
                self.open_project(&p);
            } else {
                self.current_project = None;
                self.build_report = None;
            }
            if let Some(ng) = self.native_game(&g) {
                self.project_name_input = format!("Ghidra_{}", ng.out.file_name().unwrap_or_default().to_string_lossy());
            }
        } else {
            self.current_project = None;
            self.build_report = None;
            self.scan_result = None;
            self.selected_bin_idx = None;
        }
        if self.page == Page::Settings {
            self.page = Page::Decompiler;
        }
    }

    fn card_state(&mut self) -> CardState {
        if let Some((t, s)) = &self.card_state {
            if t.elapsed().as_secs() < 2 && !self.pipeline_running && !self.build_running {
                return s.clone();
            }
        }
        let mut s = CardState::default();
        let g = self.lib_game().cloned();
        if let Some(g) = &g {
            s.imported = g.extracted.is_some();
            if let Some(ng) = self.native_game(g) {
                let profile = ng.profile();
                s.native = ng.built();
                s.playable = ng.ready_with(&profile);
                s.romfs = s.playable || ng.input.is_file() || ng.source_data().is_ok_and(|p| p.is_some());
                s.problem = profile.problem.clone();
            }
        }
        if let Some(p) = &self.current_project {
            s.project = Some(p.project_dir.clone());
            s.imported |= g.is_none();
            s.analysed = !p.ghidra_project_file.is_empty() && Path::new(&p.ghidra_project_file).is_file();
            s.exported = p.functions.iter().any(|f| f.decompiled);
            let has = |t: Target| [Platform::Linux, Platform::Windows].iter().any(|&pl| crate::builder::BuildReport::load_on(&p.project_dir, t, pl).is_some());
            s.cpp = has(Target::Cpp);
            s.rust = has(Target::Rust);
            s.built = has(Target::C) || s.cpp || s.rust;
        }
        self.card_state = Some((std::time::Instant::now(), s.clone()));
        s
    }

    pub(super) fn busy(&self) -> bool {
        self.pipeline_running || self.build_running || self.native_job.is_some() || self.romfs.busy()
    }

    // ── sidebar ──────────────────────────────────────────────────────────────

    /// the dump's own metadata (title, publisher, version, icon), once read
    pub(super) fn game_meta(&self, g: &LibGame) -> Option<crate::meta::GameMeta> {
        self.meta.lock().ok()?.get(g.dump.as_ref()?).cloned().filter(|m| !m.title.is_empty())
    }

    /// the game's icon as a texture (decoded once)
    fn game_icon(&mut self, ctx: &egui::Context, g: &LibGame) -> Option<egui::TextureHandle> {
        let path = self.game_meta(g)?.icon?;
        if let Some(t) = self.icons.get(&path) {
            return t.clone();
        }
        let tex = image::open(&path).ok().map(|img| {
            let img = img.into_rgba8();
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            ctx.load_texture(path.to_string_lossy(), ci, egui::TextureOptions::LINEAR)
        });
        self.icons.insert(path, tex.clone());
        tex
    }

    /// the name to show: the game's own title once known, else the file name
    pub(super) fn display_name(&self, g: &LibGame) -> String {
        self.game_meta(g).map(|m| m.title).unwrap_or_else(|| g.name.clone())
    }

    pub(super) fn render_library_sidebar(&mut self, ctx: &egui::Context) {
        self.scan_library(false);
        if std::mem::take(&mut self.meta_wanted) {
            let dumps = self.library.iter().filter_map(|g| g.dump.clone()).collect();
            crate::meta::load_all(dumps, self.settings.keys_path.clone(), self.meta.clone(), ctx.clone());
        }
        egui::SidePanel::left("sidebar")
            .exact_width(300.0)
            .resizable(false)
            .frame(Frame::new().fill(BG_SIDEBAR).stroke(Stroke::new(1.0f32, BORDER)).inner_margin(Margin::symmetric(16, 16)))
            .show(ctx, |ui| {
                // brand: two Joy-Con with the name between them
                ui.horizontal(|ui| {
                    let (r1, _) = ui.allocate_exact_size(Vec2::new(14.0, 50.0), egui::Sense::hover());
                    ui.painter().rect_filled(r1, CornerRadius::same(7), ACCENT_CYAN);
                    ui.painter().circle_filled(r1.center_top() + Vec2::new(0.0, 15.0), 3.0, BG_SIDEBAR);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(bold("SWITCH", 26.0).color(TEXT_PRIMARY));
                        ui.label(bold("DECOMP STUDIO", 11.5).color(ACCENT_CYAN));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r2, _) = ui.allocate_exact_size(Vec2::new(14.0, 50.0), egui::Sense::hover());
                        ui.painter().rect_filled(r2, CornerRadius::same(7), ACCENT_RED);
                        ui.painter().circle_filled(r2.center_bottom() - Vec2::new(0.0, 15.0), 3.0, BG_SIDEBAR);
                    });
                });
                let n = self.library.len();
                ui.label(RichText::new(format!("{n} game{} · Import · Ghidra · read the C", if n == 1 { "" } else { "s" })).size(12.0).color(TEXT_SECONDARY));
                ui.add_space(10.0);

                // import buttons
                let w = ui.available_width();
                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), egui::Sense::click());
                let hover = resp.hovered();
                ui.painter().rect_filled(r, CornerRadius::same(12), ACCENT_CYAN);
                let inner = r.shrink2(Vec2::new(12.0, 0.0));
                paint_gradient(ui.painter(), inner, ACCENT_CYAN, ACCENT_RED);
                ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(inner.right(), r.top()), r.right_bottom()), CornerRadius { nw: 0, sw: 0, ne: 12, se: 12 }, ACCENT_RED);
                if hover {
                    ui.painter().rect_stroke(r.expand(1.5), CornerRadius::same(13), Stroke::new(2.0f32, Color32::WHITE.gamma_multiply(0.5)), egui::StrokeKind::Outside);
                }
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "+  Import game…", FontId::new(16.0, egui::FontFamily::Name("bold".into())), Color32::WHITE);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Import a Switch game dump (.xci / .nsp), or a .nso / .nro / .elf").clicked() && !self.busy() {
                    if let Some(f) = rfd::FileDialog::new()
                        .set_title("Select Switch Game Dump or Binary")
                        .add_filter("Switch games and binaries", &["xci", "nsp", "nso", "nro", "elf", "XCI", "NSP"])
                        .add_filter("All files", &["*"])
                        .pick_file()
                    {
                        self.import_path(f);
                    }
                }
                ui.add_space(2.0);
                if ui
                    .add(outline("⟳  Import an ExeFS / game folder", Color32::from_rgb(0x7C, 0x4D, 0xFF)).min_size(Vec2::new(w, 36.0)))
                    .on_hover_text("Import an extracted game folder (with exefs/main) or an ExeFS folder")
                    .clicked()
                {
                    if let Some(d) = rfd::FileDialog::new().set_title("Select Switch Game or ExeFS Folder").pick_folder() {
                        self.import_path(d);
                    }
                }
                ui.add_space(10.0);
                if self.library.len() > 8 {
                    ui.add(egui::TextEdit::singleline(&mut self.games_filter).hint_text("🔍  Find a game").desired_width(f32::INFINITY));
                    ui.add_space(4.0);
                }

                // the library
                let q = self.games_filter.to_lowercase();
                let bottom_h = 132.0;
                let mut pick = None;
                let rows: Vec<(LibGame, String, Option<egui::TextureHandle>)> = self
                    .library
                    .clone()
                    .into_iter()
                    .filter_map(|g| {
                        let name = self.display_name(&g);
                        (q.is_empty() || name.to_lowercase().contains(&q) || g.name.to_lowercase().contains(&q)).then(|| {
                            let icon = self.game_icon(ui.ctx(), &g);
                            (g, name, icon)
                        })
                    })
                    .collect();
                ScrollArea::vertical().id_salt("library").max_height((ui.available_height() - bottom_h).max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
                    for (g, name, icon) in &rows {
                        let sel = self.lib_sel.as_ref() == Some(&g.key());
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), egui::Sense::click());
                        let p = ui.painter();
                        if sel {
                            p.rect_filled(r, CornerRadius::same(12), ACCENT_CYAN);
                            paint_gradient(p, r.shrink2(Vec2::new(12.0, 0.0)), ACCENT_CYAN.gamma_multiply(0.9), ACCENT_RED.gamma_multiply(0.9));
                            p.rect_filled(egui::Rect::from_min_max(egui::pos2(r.right() - 12.0, r.top()), r.right_bottom()), CornerRadius { nw: 0, sw: 0, ne: 12, se: 12 }, ACCENT_RED.gamma_multiply(0.9));
                            p.rect_filled(egui::Rect::from_min_max(r.left_top(), egui::pos2(r.left() + 12.0, r.bottom())), CornerRadius { nw: 12, sw: 12, ne: 0, se: 0 }, ACCENT_CYAN.gamma_multiply(0.9));
                        } else if resp.hovered() {
                            p.rect_filled(r, CornerRadius::same(12), Color32::from_rgb(0x16, 0x20, 0x33));
                        }
                        let (dot, sub) = if g.extracted.is_some() { (if sel { Color32::WHITE } else { ACCENT_GREEN }, "Extracted") } else { (if sel { Color32::WHITE } else { TEXT_MUTED }, "Not imported yet") };
                        // the game's icon, or its initial on a tile while the icon is read
                        let ir = egui::Rect::from_min_size(egui::pos2(r.left() + 7.0, r.top() + 7.0), Vec2::splat(42.0));
                        match icon {
                            Some(t) => {
                                egui::Image::new((t.id(), ir.size())).corner_radius(CornerRadius::same(9)).paint_at(ui, ir);
                            }
                            None => {
                                ui.painter().rect_filled(ir, CornerRadius::same(9), Color32::from_rgb(0x1B, 0x27, 0x3D));
                                let ch = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
                                ui.painter().text(ir.center(), egui::Align2::CENTER_CENTER, ch, FontId::new(18.0, egui::FontFamily::Name("bold".into())), TEXT_SECONDARY);
                            }
                        }
                        let p = ui.painter();
                        p.circle_filled(ir.right_bottom() - Vec2::splat(1.0), 5.0, if sel { ACCENT_CYAN.gamma_multiply(0.95) } else { BG_SIDEBAR });
                        p.circle_filled(ir.right_bottom() - Vec2::splat(1.0), 3.5, dot);
                        let tx = r.left() + 60.0;
                        let txt = if sel { Color32::WHITE } else { TEXT_PRIMARY };
                        let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), FontId::new(14.0, egui::FontFamily::Name("bold".into())), txt);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(r.right() - tx - 8.0);
                        let galley = ui.fonts(|f| f.layout_job(job));
                        ui.painter().galley(egui::pos2(tx, r.top() + 9.0), galley, txt);
                        let sub = match g.title_id() { Some(id) => format!("{id}  ·  {sub}"), None => sub.to_string() };
                        ui.painter().text(egui::pos2(tx, r.top() + 37.0), egui::Align2::LEFT_CENTER, sub, FontId::proportional(12.0), if sel { Color32::WHITE.gamma_multiply(0.85) } else { TEXT_SECONDARY });
                        if sel && self.lib_scrolled.as_ref() != Some(&g.key()) {
                            resp.scroll_to_me(Some(Align::Center));
                            self.lib_scrolled = Some(g.key());
                        }
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            pick = Some(g.key());
                            self.lib_scrolled = Some(g.key()); // already in view
                        }
                        ui.add_space(2.0);
                    }
                    if self.library.is_empty() {
                        ui.label(RichText::new(format!("No games found in {}.\nImport one, or set the games folder in Settings.", self.settings.games_folder().display())).size(12.0).color(TEXT_MUTED));
                    }
                });
                if let Some(k) = pick {
                    self.select_game(k);
                }

                // bottom: projects, Ghidra, settings
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let w = ui.available_width();
                    let set_on = self.page == Page::Settings;
                    if ui.add(outline("⚙  Settings", if set_on { ACCENT_CYAN } else { TEXT_MUTED }).min_size(Vec2::new(w, 34.0))).clicked() {
                        self.page = if set_on { Page::Decompiler } else { Page::Settings };
                    }
                    card_frame().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                        let ready = get_analyze_headless_path(&self.settings.ghidra_dir).is_some();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(if ready { "✔ Ghidra" } else { "✖ No Ghidra" }).strong().size(13.0).color(if ready { ACCENT_GREEN } else { ACCENT_RED }))
                                .on_hover_text(if ready { self.settings.ghidra_dir.as_str() } else { "Set the Ghidra folder in Settings" });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::Button::new(RichText::new("Open project…").size(13.0)).corner_radius(CornerRadius::same(8))).on_hover_text("Open an existing Switch Studio project folder").clicked() {
                                    if let Some(dir) = rfd::FileDialog::new().set_title("Open Switch Studio Project").set_directory(&self.settings.projects_dir).pick_folder() {
                                        if dir.join("project.json").is_file() || dir.join("export").join("metadata.json").is_file() {
                                            self.lib_sel = None;
                                            self.card_state = None;
                                            self.open_project(&dir);
                                            self.page = Page::Decompiler;
                                        } else {
                                            self.status_toast = Some(("Selected folder is not a Switch Studio project.".to_string(), true));
                                        }
                                    }
                                }
                            });
                        });
                    });
                });
            });
    }

    /// a dump, folder or binary from the Import buttons: extract it, then select it in the library
    pub(super) fn import_path(&mut self, path: PathBuf) {
        self.load_input_path(path.clone());
        self.scan_library(true);
        let found = self
            .library
            .iter()
            .find(|g| g.dump.as_deref() == Some(path.as_path()) || g.extracted.as_ref().is_some_and(|e| path.starts_with(e) || e.starts_with(&path)))
            .map(|g| g.key());
        if let Some(k) = found {
            self.select_game(k);
        } else {
            // a loose binary: no library entry, its modules are on the Import tab
            self.lib_sel = None;
            self.page = Page::Setup;
        }
    }

    // ── the game card ────────────────────────────────────────────────────────

    pub(super) fn render_game_card(&mut self, ui: &mut egui::Ui) {
        let g = self.lib_game().cloned();
        let st = self.card_state();
        let busy = self.busy();
        let running = if self.pipeline_running { Some("analysed") } else if self.build_running { Some(match self.target { Target::C => "built", Target::Cpp => "cpp", Target::Rust => "rust" }) } else if self.native_job.is_some() { Some("native") } else { None };
        let resp = card_frame().inner_margin(Margin::symmetric(26, 20)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // title and what we know about the game
            let title = g.as_ref().map(|g| self.display_name(g)).or_else(|| self.current_project.as_ref().map(|p| p.name.clone())).unwrap_or_else(|| "No game selected".into());
            let gm = g.as_ref().and_then(|g| self.game_meta(g));
            let icon = g.as_ref().and_then(|g| self.game_icon(ui.ctx(), g));
            ui.horizontal(|ui| {
                if let Some(t) = &icon {
                    ui.add(egui::Image::new((t.id(), Vec2::splat(64.0))).corner_radius(CornerRadius::same(12)));
                    ui.add_space(6.0);
                }
                ui.vertical(|ui| {
                    ui.label(bold(&title, 30.0).color(TEXT_PRIMARY));
                    if let Some(m) = &gm {
                        let line = [m.publisher.clone(), if m.version.is_empty() { String::new() } else { format!("version {}", m.version) }]
                            .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ");
                        ui.label(RichText::new(line).size(14.0).color(ACCENT_CYAN));
                    }
                });
            });
            let mut meta: Vec<String> = Vec::new();
            if let Some(g) = &g {
                if let Some(id) = g.title_id() {
                    meta.push(format!("Title ID {id}"));
                }
                if let Some(d) = &g.dump {
                    let size = d.metadata().map(|m| m.len()).unwrap_or(0);
                    meta.push(format!("{}  ({})", d.file_name().unwrap_or_default().to_string_lossy(), fmt_bytes(size)));
                }
            }
            if let Some(scan) = self.scan_result.as_ref().filter(|_| st.imported) {
                meta.push(format!("{} module{} in ExeFS", scan.binaries.len(), if scan.binaries.len() == 1 { "" } else { "s" }));
            }
            if let Some(p) = &self.current_project {
                let nd = p.functions.iter().filter(|f| f.decompiled).count();
                meta.push(format!("Ghidra project {}  ·  {} functions, {} decompiled", p.name, p.functions.len(), nd));
            }
            let meta = if meta.is_empty() {
                if g.is_some() { "Not imported yet: Decompile with Ghidra extracts its ExeFS first (needs your prod.keys).".to_string() } else { "Pick a game on the left, or import one.".to_string() }
            } else {
                meta.join("  ·  ")
            };
            ui.label(RichText::new(meta).size(13.0).color(TEXT_SECONDARY));
            if let Some(p) = &st.problem {
                ui.label(RichText::new(p).size(12.5).color(ACCENT_AMBER));
            }
            ui.add_space(4.0);
            // steps
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (num, label, key, on) in [
                    ("①", "Imported", "imported", st.imported),
                    ("②", "Ghidra analysis", "analysed", st.analysed),
                    ("③", "C exported", "exported", st.exported),
                    ("④", "RomFS", "romfs", st.romfs),
                    ("⑤", "C++", "cpp", st.cpp),
                    ("⑥", "Rust", "rust", st.rust),
                    ("⑦", "Built", "built", st.built),
                    ("⑧", "Native PC build", "native", st.native),
                ] {
                    chip(ui, num, label, on, running == Some(key));
                }
            });
            ui.add_space(8.0);

            let has_game = g.is_some();
            let ng = g.as_ref().and_then(|g| self.native_game(g));
            let has_c = self.current_project.as_ref().is_some_and(|p| p.functions.iter().any(|f| f.decompiled));
            // first row: play, build native, decompile, Ghidra, files, folder
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                // like Dreamcast Studio: Play does every step that is missing (native build), then plays
                let has_dump = g.as_ref().is_some_and(|g| g.dump.is_some());
                let one_click = !st.playable && st.problem.is_none() && (st.romfs || has_dump) && (ng.is_some() || has_dump);
                let (label, tip) = if st.playable {
                    ("▶  Play", "Play the native build of the game".to_string())
                } else if one_click {
                    ("▶  Make it playable & Play", format!("{}Builds the native PC game, then plays it. The first build takes a while.",
                        match (ng.is_none(), st.romfs) {
                            (true, false) => "Extracts the game's code and data from the dump, then b",
                            (false, false) => "Extracts the game's data (RomFS) from the dump, then b",
                            (true, true) => "Extracts the game's code from the dump, then b",
                            _ => "B",
                        }).replace("then bB", "then b"))
                } else {
                    ("▶  Play", String::new())
                };
                let why = if let Some(p) = &st.problem { p.clone() } else if !st.romfs { "The native build needs the game's RomFS: use Extract RomFS first".into() } else { "Busy".into() };
                if ui
                    .add_enabled((st.playable || one_click) && !busy, action(label, Color32::from_rgb(0x00, 0xB8, 0x5C)))
                    .on_hover_text(tip)
                    .on_disabled_hover_text(why)
                    .clicked()
                {
                    self.press_play();
                }
                let nat_label = if st.native { "🎮  Rebuild native PC game" } else { "🎮  Build native PC game" };
                if ui
                    .add_enabled(ng.is_some() && st.problem.is_none() && !busy, action(nat_label, Color32::from_rgb(0xF5, 0x7C, 0x00)))
                    .on_hover_text("Recompile the game's modules into a program for this PC (SwitchRecomp); then Play runs it. Options are on the Native tab.")
                    .on_disabled_hover_text("Import the game first (its ExeFS must be extracted)")
                    .clicked()
                {
                    if let Some(ng) = &ng {
                        let r = ng.compile(None, self.optimize_native);
                        self.after_native_launch(&ng.name, r, true);
                    }
                }
                let dec_label = if st.exported { "⚙  Decompile again" } else { "⚙  Decompile with Ghidra" };
                if ui
                    .add_enabled((has_game || self.selected_binary().is_some()) && !busy, action(dec_label, Color32::from_rgb(0xE0, 0x3A, 0x5C)))
                    .on_hover_text(if self.build_after_decompile { "Analyse the game's main module in Ghidra, export every function as C, then rebuild it" } else { "Analyse the game's main module in Ghidra and export every function as C" })
                    .clicked()
                {
                    self.decompile_selected();
                }
                if ui
                    .add_enabled(st.analysed, action("🐉  Open in Ghidra", Color32::from_rgb(0x8E, 0x24, 0xAA)))
                    .on_hover_text("Open this game's Ghidra project in the full Ghidra window")
                    .on_disabled_hover_text("Decompile with Ghidra first")
                    .clicked()
                {
                    let gpr = self.current_project.as_ref().map(|p| PathBuf::from(&p.ghidra_project_file));
                    match launch_ghidra_gui(&self.settings, gpr.as_deref()) {
                        Ok(m) => self.status_toast = Some((m, false)),
                        Err(e) => self.status_toast = Some((e, true)),
                    }
                }
                let ex_base = g.as_ref().and_then(|g| g.extracted.clone());
                let dump = g.as_ref().and_then(|g| g.dump.clone());
                let (label, tip) = if st.romfs {
                    ("📦  RomFS extracted", "The game's data is already unpacked: open the Files tab")
                } else if dump.is_some() {
                    ("📦  Extract RomFS", "Decrypt the game's data (RomFS) from its dump with your keys, into this game's folder, for the native build")
                } else {
                    ("📦  Extract RomFS", "Unpack a RomFS image (the game's data) into this game's folder, for the native build")
                };
                if ui
                    .add_enabled((ex_base.is_some() || dump.is_some()) && !busy, outline(label, ACCENT_CYAN))
                    .on_hover_text(tip)
                    .on_disabled_hover_text("Import the game first")
                    .clicked()
                {
                    if st.romfs {
                    } else if dump.is_some() {
                        if let Some(g) = self.ensure_extracted() {
                            if let (Some(d), Some(b)) = (g.dump.clone(), g.extracted.clone()) {
                                self.romfs.extract_into(d, &b);
                            }
                        }
                    } else if let Some(b) = &ex_base {
                        self.romfs.for_game(b);
                    }
                    self.page = Page::Romfs;
                }
                let folder = st.project.clone().or_else(|| ex_base.clone());
                if ui.add_enabled(folder.is_some(), outline("📁  Project folder", ACCENT_GREEN)).on_hover_text("Open the project folder").clicked() {
                    if let Some(f) = folder {
                        let _ = Command::new("xdg-open").arg(f).spawn();
                    }
                }
            });
            // second row: build the decompiled code
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                let can = has_c && !busy;
                let mut pick: Option<(Target, Platform)> = None;
                for (plat, label, tint, tip) in [
                    (Platform::Linux, "🐧  Build for Linux  ▾", Color32::from_rgb(0x43, 0xA0, 0x47), "Compile every decompiled function for Linux (as C, C++ or Rust) into libgame.a; failures are listed on the Builds tab"),
                    (Platform::Windows, "⊞  Build for Windows  ▾", Color32::from_rgb(0x1E, 0x88, 0xE5), "Compile every decompiled function for Windows with MinGW (as C, C++ or Rust) into a Windows libgame.a; failures are listed on the Builds tab"),
                ] {
                    ui.add_enabled_ui(can, |ui| {
                        let r = egui::menu::menu_custom_button(ui, outline(label, tint), |ui| {
                            ui.set_min_width(170.0);
                            for (t, l) in [(Target::C, "From C"), (Target::Cpp, "From C++"), (Target::Rust, "From Rust")] {
                                let ok = t.check_on(plat);
                                if ui.add_enabled(ok.is_ok(), egui::Button::new(l)).on_disabled_hover_text(ok.err().unwrap_or_default()).clicked() {
                                    pick = Some((t, plat));
                                    ui.close_menu();
                                }
                            }
                        });
                        r.response.on_hover_text(tip).on_disabled_hover_text("Decompile with Ghidra first: the build starts from its C export");
                    });
                }
                if ui
                    .add_enabled(can, outline(if st.cpp { "➕  C → C++ again" } else { "➕  C → C++" }, Color32::from_rgb(0x00, 0xAC, 0xC1)))
                    .on_hover_text("Turn the decompiled C into C++ and compile it (build-cpp)")
                    .clicked()
                {
                    pick = Some((Target::Cpp, Platform::Linux));
                }
                let rust_ok = Target::Rust.check();
                if ui
                    .add_enabled(can && rust_ok.is_ok(), outline(if st.rust { "C → Rust again" } else { "C → Rust" }, Color32::from_rgb(0xF4, 0x51, 0x1E)))
                    .on_hover_text("Translate the decompiled C to Rust with c2rust and compile it (build-rust)")
                    .on_disabled_hover_text(rust_ok.err().unwrap_or_else(|| "Decompile with Ghidra first".into()))
                    .clicked()
                {
                    pick = Some((Target::Rust, Platform::Linux));
                }
                if let Some((t, pl)) = pick {
                    self.build_in(t, pl);
                }
                ui.add_space(8.0);
                ui.add_enabled(!busy, egui::Checkbox::new(&mut self.build_after_decompile, RichText::new("Rebuild after Ghidra").size(13.0).color(TEXT_SECONDARY)));
            });
            // progress of whatever is running
            if self.pipeline_running {
                ui.add(egui::ProgressBar::new(self.pipeline_progress).text(self.pipeline_stage.clone()).animate(true));
            } else if self.build_running {
                let (a, b) = self.build_progress;
                ui.add(egui::ProgressBar::new(if b > 0 { a as f32 / b as f32 } else { 0.0 }).text(if b > 0 { format!("Compiling {} for {} · {a} / {b}", self.target.label(), self.platform.label()) } else { "Preparing headers …".into() }).animate(true));
            } else if self.native_job.is_some() {
                ui.add(egui::ProgressBar::new(0.0).text(self.native_message.clone()).animate(true));
            }
        });
        // Joy-Con gradient along the top edge of the card
        let r = resp.response.rect;
        paint_gradient(ui.painter(), egui::Rect::from_min_size(r.left_top() + Vec2::new(18.0, 0.0), Vec2::new(r.width() - 36.0, 3.0)), ACCENT_CYAN, ACCENT_RED);
    }

    /// one-click Play: extract the ExeFS if needed, build native, and play when the build is done
    /// what the card's Play button does
    pub(super) fn press_play(&mut self) {
        let st = self.card_state();
        if st.playable {
            if let Some(ng) = self.lib_game().cloned().and_then(|g| self.native_game(&g)) {
                let r = ng.play_with(self.native_options);
                self.after_native_launch(&ng.name, r, false);
            }
        } else {
            self.make_playable_and_play();
        }
    }

    /// the selected game, with its ExeFS extracted from the dump if it wasn't yet
    fn ensure_extracted(&mut self) -> Option<LibGame> {
        let g = self.lib_game().cloned()?;
        if g.extracted.is_some() {
            return Some(g);
        }
        let d = g.dump.clone()?;
        self.load_input_path(d.clone());
        self.scan_library(true);
        let x = self.library.iter().find(|x| x.dump.as_deref() == Some(d.as_path())).cloned()?;
        // otherwise load_input_path left its error in the toast
        x.extracted.as_ref()?;
        self.lib_sel = Some(x.key());
        self.card_state = None;
        Some(x)
    }

    pub(super) fn make_playable_and_play(&mut self) {
        let Some(g) = self.ensure_extracted() else { return };
        let Some(ng) = self.native_game(&g) else { return };
        // the native build needs the game's data: decrypt it from the dump first
        if !ng.input.is_file() && !ng.source_data().is_ok_and(|p| p.is_some()) && !ng.ready() {
            if let (Some(d), Some(root)) = (g.dump.clone(), g.extracted.clone()) {
                self.play_after_romfs = true;
                self.romfs.extract_into(d, &root);
                self.status_toast = Some((format!("{}: extracting the game's data (RomFS) from the dump, then building…", ng.name), false));
                return;
            }
        }
        self.play_after = Some(ng.input.clone());
        let r = ng.compile(None, self.optimize_native);
        let failed = r.is_err();
        self.after_native_launch(&ng.name, r, true);
        if failed {
            self.play_after = None;
        }
    }

    /// called when a native job ends: start the game if one-click Play asked for it
    pub(super) fn play_after_build(&mut self) {
        let Some(input) = self.play_after.take() else { return };
        let Ok(ng) = crate::native::Game::new(&input, Path::new(&self.settings.projects_dir)) else { return };
        if ng.ready() {
            let r = ng.play_with(self.native_options);
            self.after_native_launch(&ng.name, r, false);
        } else {
            self.status_toast = Some((format!("{}: the native build did not finish with its game data, so it can't play yet. See the Native tab and its build log.", ng.name), true));
        }
    }

    fn after_native_launch(&mut self, name: &str, r: std::io::Result<crate::native::Running>, building: bool) {
        self.native_log.clear();
        match r {
            Ok(job) => {
                self.native_message = format!("{} · {}", name, job.log.file_name().unwrap_or_default().to_string_lossy());
                self.native_job = Some(job);
                if building {
                    self.page = Page::Native;
                }
                // an info message from an earlier step (one-click Play) moves on with it; errors stay
                if self.status_toast.as_ref().is_some_and(|(_, err)| !err) {
                    let what = if building { "building the native PC game (the Native tab shows its progress)…" } else { "playing. Close the game's window to stop it." };
                    self.status_toast = Some((format!("{name}: {what}"), false));
                }
            }
            Err(e) => {
                self.native_message = e.to_string();
                self.status_toast = Some((e.to_string(), true));
            }
        }
        self.card_state = None;
    }

    fn build_in(&mut self, t: Target, pl: Platform) {
        if let Err(e) = t.check_on(pl) {
            self.status_toast = Some((e, true));
            return;
        }
        if self.target != t || self.platform != pl {
            self.target = t;
            self.platform = pl;
            self.build_report = self.current_project.as_ref().and_then(|p| crate::builder::BuildReport::load_on(&p.project_dir, t, pl));
        }
        self.start_build();
        self.card_state = None;
    }

    /// Decompile with Ghidra from the card: extracts a dump first, then runs Ghidra on its main module
    fn decompile_selected(&mut self) {
        if let Some(g) = self.lib_game().cloned() {
            let ex = match &g.extracted {
                Some(e) => e.clone(),
                None => {
                    let Some(d) = g.dump.clone() else { return };
                    self.load_input_path(d.clone());
                    self.scan_library(true);
                    let Some(e) = self.library.iter().find(|x| x.dump.as_deref() == Some(d.as_path())).and_then(|x| x.extracted.clone()) else {
                        return; // load_input_path left its error in the toast
                    };
                    self.lib_sel = Some(d);
                    e
                }
            };
            let main = [ex.join("exefs").join("main"), ex.join("main")].into_iter().find(|p| p.is_file()).unwrap_or(ex.clone());
            self.load_input_path(main);
            if let Some(ng) = self.lib_game().cloned().and_then(|g| self.native_game(&g)) {
                self.project_name_input = format!("Ghidra_{}", ng.out.file_name().unwrap_or_default().to_string_lossy());
            }
        }
        if self.selected_binary().is_some() {
            self.start_decompilation();
            self.card_state = None;
        }
    }

    // ── tabs ─────────────────────────────────────────────────────────────────

    pub(super) fn render_tabs(&mut self, ui: &mut egui::Ui) {
        let tabs = [
            (Page::Decompiler, "Functions & C"),
            (Page::Romfs, "Files"),
            (Page::Build, "Builds"),
            (Page::Native, "Native"),
            (Page::Setup, "Modules"),
            (Page::Inspector, "Inspector"),
            (Page::StringsSymbols, "Strings & Symbols"),
            (Page::Pipeline, "Log"),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for (p, label) in tabs {
                let on = self.page == p;
                let label = if p == Page::Pipeline && self.pipeline_running { "Log ●" } else { label };
                let resp = ui.add(egui::Label::new(bold(label, 14.5).color(if on { TEXT_PRIMARY } else { TEXT_SECONDARY })).sense(egui::Sense::click()));
                if on {
                    let r = resp.rect;
                    let bar = egui::Rect::from_min_size(egui::pos2(r.left() - 10.0, r.bottom() + 6.0), Vec2::new(r.width() + 20.0, 3.0));
                    paint_gradient(ui.painter(), bar, ACCENT_CYAN, ACCENT_RED);
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.page = p;
                }
            }
        });
        ui.add_space(10.0);
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(r, CornerRadius::ZERO, BORDER);
        ui.add_space(10.0);
    }
}
