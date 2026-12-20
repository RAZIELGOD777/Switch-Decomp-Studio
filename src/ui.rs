#[path="romfs_ui.rs"]
pub mod romfs_ui;
#[path="shell.rs"]
mod shell;
use crate::config::{
    detect_ghidra_installations, get_analyze_headless_path, StudioSettings,
};
use crate::ghidra_bridge::{
    launch_ghidra_gui, run_ghidra_pipeline, PipelineEvent, PipelineResult,
};
use crate::nso_parser::{
    convert_to_elf64, scan_exefs_folder, ExeFSScanResult, SwitchBinaryInfo,
};
use crate::project_manager::{
    load_project, save_project_manifest, LoadedProject,
};
use crate::syntax::{highlight_aarch64, highlight_c_code};
use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    Vec2,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

// Switch Obsidian Dark Palette
const BG_ROOT: Color32 = Color32::from_rgb(0x08, 0x0B, 0x14);
const BG_SIDEBAR: Color32 = Color32::from_rgb(0x0C, 0x11, 0x1D);
const BG_CARD: Color32 = Color32::from_rgb(0x13, 0x1A, 0x2B);
const BG_INPUT: Color32 = Color32::from_rgb(0x0D, 0x13, 0x1E);
const BG_CODE: Color32 = Color32::from_rgb(0x0A, 0x0E, 0x16);
const BORDER: Color32 = Color32::from_rgb(0x26, 0x33, 0x4D);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xEE, 0xF2, 0xF9);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x64, 0x74, 0x8B);
const ACCENT_CYAN: Color32 = Color32::from_rgb(0x00, 0xD2, 0xFF);
const ACCENT_RED: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x5C);
const ACCENT_GREEN: Color32 = Color32::from_rgb(0x22, 0xC5, 0x5E);
const ACCENT_AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Setup,
    Decompiler,
    Inspector,
    StringsSymbols,
    Pipeline,
    Native,
    Romfs,
    Build,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeTab {
    DecompiledC,
    Disasm,
    Details, // narrow windows: the details & notes panel as a tab
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StringsTab {
    Strings,
    Symbols,
}

fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{} B", n)
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0f32, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(18))
        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 22, spread: 0, color: Color32::from_black_alpha(110) })
}

/// a horizontal colour gradient (Joy-Con blue to red by default)
fn paint_gradient(p: &egui::Painter, r: egui::Rect, a: Color32, b: Color32) {
    use egui::epaint::{Mesh, Vertex, WHITE_UV};
    let mut m = Mesh::default();
    for (pos, c) in [(r.left_top(), a), (r.right_top(), b), (r.right_bottom(), b), (r.left_bottom(), a)] {
        m.vertices.push(Vertex { pos, uv: WHITE_UV, color: c });
    }
    m.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(egui::Shape::mesh(m));
}

/// text in the bold face
fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).size(size).family(egui::FontFamily::Name("bold".into()))
}

/// big bold page title with a Joy-Con gradient underline and a subtitle
fn page_header(ui: &mut egui::Ui, _icon: &str, title: &str, subtitle: &str) {
    // pages are tabs under the game card, so only a small heading
    ui.vertical(|ui| {
        ui.label(bold(title, 18.0).color(TEXT_PRIMARY));
        if !subtitle.is_empty() {
            ui.label(RichText::new(subtitle).size(13.0).color(TEXT_SECONDARY));
        }
    });
    ui.add_space(6.0);
}

/// a big pill button with bold white text
fn big_button(text: &str, fill: Color32, enabled: bool) -> egui::Button<'static> {
    egui::Button::new(bold(text, 16.0).color(Color32::WHITE))
        .fill(if enabled { fill } else { Color32::from_rgb(0x26, 0x2F, 0x44) })
        .stroke(if enabled { Stroke::new(1.0f32, fill.gamma_multiply(1.4)) } else { Stroke::NONE })
        .corner_radius(CornerRadius::same(22))
        .min_size(Vec2::new(150.0, 42.0))
}

fn code_frame() -> Frame {
    Frame::new()
        .fill(BG_CODE)
        .stroke(Stroke::new(1.0f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

pub struct SwitchStudioApp {
    pub settings: StudioSettings,
    page: Page,
    romfs:romfs_ui::Panel,
    native_job:Option<crate::native::Running>,
    lego_panel:crate::lego_city::Panel,
    botw_search:String,
    native_message:String,
    exports:Option<(PathBuf,Vec<PathBuf>)>,
    native_options:crate::native::Launch,
    optimize_native:bool,
    native_log:String,
    manual_game:Option<PathBuf>,
    stepper_step: usize,

    // Setup / Import state
    scan_result: Option<ExeFSScanResult>,
    selected_bin_idx: Option<usize>,
    project_name_input: String,
    status_toast: Option<(String, bool)>,

    // Active loaded project & Decompiler IDE state
    current_project: Option<LoadedProject>,
    selected_func_idx: Option<usize>,
    func_search: String,
    only_decompiled: bool,
    code_tab: CodeTab,
    cached_c: String,
    cached_asm: String,
    note_draft: String,

    // Strings & Symbols state
    strings_tab: StringsTab,
    str_search: String,

    // Pipeline state
    pipeline_running: bool,
    pipeline_progress: f32,
    pipeline_stage: String,
    pipeline_logs: Vec<String>,
    pipeline_rx: Option<Receiver<PipelineEvent>>,
    cancel_flag: Arc<AtomicBool>,

    // Build (compile the decompiled C)
    build_running: bool,
    build_rx: Option<Receiver<crate::builder::BuildEvent>>,
    build_progress: (usize, usize),
    build_logs: Vec<String>,
    build_report: Option<crate::builder::BuildReport>,
    target:crate::target::Target,
    platform:crate::target::Platform,
    build_after_decompile: bool,
    build_filter: String,
    build_error_view: Option<(String, String)>,

    // the game library (games folder)
    games: Vec<PathBuf>,
    games_scanned: Option<std::time::Instant>,
    games_filter: String,

    shot_frames: u64,

    // the library in the sidebar and the selected game's card
    library: Vec<shell::LibGame>,
    lib_sel: Option<PathBuf>,
    card_state: Option<(std::time::Instant, shell::CardState)>,
    /// the game to start once its native build finishes (one-click Play)
    play_after: Option<PathBuf>,
    /// one-click Play is waiting for the RomFS extraction
    play_after_romfs: bool,
    /// each dump's own title, publisher, version and icon (read in the background)
    meta: crate::meta::Shared,
    meta_wanted: bool,
    /// the library row last scrolled into view (a selection made elsewhere scrolls the list to it)
    lib_scrolled: Option<PathBuf>,
    shot_said: Option<String>,
    shot_taken: bool,
    icons: std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl SwitchStudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::apply_theme(&cc.egui_ctx);
        let settings = StudioSettings::load();
        let mut app = Self {
            settings,
            page: Page::Decompiler,
            romfs:Default::default(),
            native_job:None,
            lego_panel:Default::default(),
            botw_search:String::new(),
            native_message:String::new(),
            exports:None,
            native_options:Default::default(),
            optimize_native:false,
            native_log:String::new(),
            manual_game:None,
            stepper_step: 0,
            scan_result: None,
            selected_bin_idx: None,
            project_name_input: String::new(),
            status_toast: None,
            current_project: None,
            selected_func_idx: None,
            func_search: String::new(),
            only_decompiled: false,
            code_tab: CodeTab::DecompiledC,
            cached_c: String::new(),
            cached_asm: String::new(),
            note_draft: String::new(),
            strings_tab: StringsTab::Strings,
            str_search: String::new(),
            pipeline_running: false,
            pipeline_progress: 0.0,
            pipeline_stage: "Idle — Ready to analyze a Switch binary.".to_string(),
            pipeline_logs: Vec::new(),
            pipeline_rx: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            build_running: false,
            build_rx: None,
            build_progress: (0, 0),
            build_logs: Vec::new(),
            build_report: None,
            target:crate::target::Target::C,
            platform:crate::target::Platform::Linux,
            build_after_decompile: true,
            build_filter: String::new(),
            build_error_view: None,
            games: Vec::new(),
            games_scanned: None,
            games_filter: String::new(),
            shot_frames: 0,
            library: Vec::new(),
            lib_sel: None,
            card_state: None,
            play_after: None,
            play_after_romfs: false,
            meta: Default::default(),
            meta_wanted: true,
            lib_scrolled: None,
            shot_said: None,
            shot_taken: false,
            icons: Default::default(),
        };
        if let Ok(p) = std::env::var("SWITCHSTUDIO_PROJECT") {
            app.open_project(Path::new(&p));
        }
        // a game or folder given on the command line ("Open with"): load it straight away
        if let Some(p) = std::env::args().skip(1).find(|a| !a.starts_with("--")) {
            app.import_path(PathBuf::from(p));
        }
        // like Dreamcast Studio: open on the first game of the library
        if app.current_project.is_none() && app.lib_sel.is_none() && app.scan_result.is_none() {
            app.scan_library(true);
            if let Some(k) = app.library.first().map(|g| g.key()) {
                app.select_game(k);
            }
        }
        app
    }

    fn apply_theme(ctx: &egui::Context) {
        // a real bold face for titles, buttons and numbers (egui's own font has no bold): the system's
        // Noto Sans Bold when it is there, otherwise the normal font under the same name
        let mut fonts = egui::FontDefinitions::default();
        let bold_file = ["/usr/share/fonts/noto/NotoSans-Bold.ttf", "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
                         "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", crate::plat::WIN_BOLD]
            .iter()
            .find_map(|p| fs::read(p).ok());
        let mut fam: Vec<String> = Vec::new();
        if let Some(data) = bold_file {
            fonts.font_data.insert("bold".into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
            fam.push("bold".into());
        }
        fam.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
        fonts.families.insert(egui::FontFamily::Name("bold".into()), fam);
        // symbols the text fonts lack (① ▾ → 🐧 …), tried last
        for (name, file) in [("sym-dejavu", "/usr/share/fonts/TTF/DejaVuSans.ttf"), ("sym-dejavu2", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
                             ("sym-noto2", "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf"), ("sym-noto", "/usr/share/fonts/noto/NotoSansSymbols-Regular.ttf"),
                             ("sym-win", crate::plat::WIN_SYMBOLS)] {
            if let Ok(data) = fs::read(file) {
                fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(data)));
                for f in [egui::FontFamily::Proportional, egui::FontFamily::Name("bold".into()), egui::FontFamily::Monospace] {
                    fonts.families.entry(f).or_default().push(name.into());
                }
            }
        }
        ctx.set_fonts(fonts);

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG_ROOT;
        visuals.window_fill = BG_CARD;
        visuals.extreme_bg_color = BG_INPUT;
        visuals.faint_bg_color = BG_SIDEBAR;
        visuals.widgets.noninteractive.bg_fill = BG_CARD;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, BORDER);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0f32, TEXT_PRIMARY);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x1B, 0x25, 0x38);
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0f32, BORDER);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0f32, TEXT_PRIMARY);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x24, 0x31, 0x4A);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0f32, ACCENT_CYAN);
        visuals.widgets.active.bg_fill = Color32::from_rgb(0x16, 0x23, 0x38);
        visuals.widgets.active.bg_stroke = Stroke::new(1.5f32, ACCENT_CYAN);
        visuals.selection.bg_fill = Color32::from_rgb(0x18, 0x30, 0x4E);
        visuals.selection.stroke = Stroke::new(1.0f32, ACCENT_CYAN);
        for w in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.noninteractive] {
            w.corner_radius = CornerRadius::same(10);
        }
        visuals.widgets.hovered.expansion = 1.5;
        visuals.window_corner_radius = CornerRadius::same(16);
        ctx.set_theme(egui::Theme::Dark); // not the system's light mode: the design is dark only
        ctx.set_visuals(visuals);
        ctx.style_mut(|st| {
            use egui::{FontId, TextStyle};
            st.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
            st.text_styles.insert(TextStyle::Button, FontId::proportional(15.0));
            st.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
            st.text_styles.insert(TextStyle::Heading, FontId::proportional(26.0));
            st.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.5));
            st.spacing.item_spacing = Vec2::new(10.0, 8.0);
            st.spacing.button_padding = Vec2::new(14.0, 7.0);
            st.spacing.interact_size.y = 30.0;
        });
    }

    fn selected_binary(&self) -> Option<&SwitchBinaryInfo> {
        let scan = self.scan_result.as_ref()?;
        let idx = self.selected_bin_idx?;
        scan.binaries.get(idx)
    }

    fn load_input_path(&mut self, path: PathBuf) {
        // a game dump (.xci / .nsp): decrypt its ExeFS with the user's prod.keys, then load that like a folder
        let path = if path.is_file() && crate::nx_container::is_container(&path) {
            let out = PathBuf::from(&self.settings.projects_dir).join("_extracted");
            let res = crate::nx_container::find_keys(&self.settings.keys_path)
                .ok_or_else(|| {
                    "prod.keys not found: set its location in Settings (your own keys, dumped from your Switch)"
                        .to_string()
                })
                .and_then(|k| crate::nx_container::Keys::load(&k))
                .and_then(|k| crate::nx_container::extract_exefs(&path, &k, &out));
            match res {
                Ok(x) => x.exefs_dir.parent().map(|p| p.to_path_buf()).unwrap_or(x.exefs_dir),
                Err(e) => {
                    self.selected_bin_idx = None;
                    self.scan_result = None;
                    self.status_toast = Some((format!("Could not read {}:\n{}", path.display(), e), true));
                    return;
                }
            }
        } else {
            path
        };
        let res = scan_exefs_folder(&path);
        if !res.binaries.is_empty() {
            self.selected_bin_idx = Some(0);
            self.stepper_step = 1;
            let first = &res.binaries[0];
            let base = res
                .npdm
                .as_ref()
                .filter(|n| !n.title_name.is_empty())
                .map(|n| n.title_name.clone())
                .unwrap_or_else(|| {
                    Path::new(&first.path)
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Switch".to_string())
                });
            let clean: String = format!("{}_{}", base, first.filename)
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            self.project_name_input = clean;
            self.status_toast = Some((
                format!("Loaded {} Switch executable(s)", res.binaries.len()),
                false,
            ));
        } else {
            self.selected_bin_idx = None;
            let msg = if res.errors.is_empty() {
                "No valid Switch binaries (NSO0/NRO0/ELF) found.".to_string()
            } else {
                res.errors.join("\n")
            };
            self.status_toast = Some((msg, true));
        }
        self.scan_result = Some(res);
    }

    fn start_decompilation(&mut self) {
        let Some(bin) = self.selected_binary().cloned() else {
            return;
        };
        if get_analyze_headless_path(&self.settings.ghidra_dir).is_none() {
            self.status_toast = Some((
                "Ghidra not configured! Set Ghidra Install Directory in Settings.".to_string(),
                true,
            ));
            self.page = Page::Settings;
            return;
        }

        let project = match crate::ghidra_bridge::fresh_project(
            Path::new(&self.settings.projects_dir), self.project_name_input.trim()
        ) {
            Ok(dir) => dir,
            Err(error) => { self.status_toast = Some((error,true)); return; }
        };
        let cfg = crate::ghidra_bridge::config_for(&self.settings, PathBuf::from(&bin.path), project);

        let (tx, rx) = mpsc::channel();
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_clone = self.cancel_flag.clone();

        self.pipeline_running = true;
        self.pipeline_progress = 0.05;
        self.pipeline_stage = "Starting Ghidra Headless pipeline...".to_string();
        self.pipeline_logs.clear();
        self.pipeline_rx = Some(rx);
        self.stepper_step = 2;
        self.page = Page::Pipeline;

        std::thread::spawn(move || {
            let res = run_ghidra_pipeline(cfg, Some(tx.clone()), cancel_clone);
            let _ = tx.send(PipelineEvent::Finished(res));
        });
    }

    fn poll_pipeline(&mut self, ctx: &egui::Context) {
        if !self.pipeline_running {
            return;
        }
        ctx.request_repaint();
        let mut finished: Option<PipelineResult> = None;

        if let Some(ref rx) = self.pipeline_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    PipelineEvent::Log(line) => {
                        self.pipeline_logs.push(line);
                        if self.pipeline_logs.len() > 2500 {
                            self.pipeline_logs.drain(0..500);
                        }
                    }
                    PipelineEvent::Stage(text, pct) => {
                        self.pipeline_stage = text;
                        self.pipeline_progress = pct;
                    }
                    PipelineEvent::Finished(res) => {
                        finished = Some(res);
                    }
                }
            }
        }

        if let Some(res) = finished {
            self.pipeline_running = false;
            self.pipeline_rx = None;
            if res.success {
                let npdm = self.scan_result.as_ref().and_then(|s| s.npdm.clone());
                let src_bin = self
                    .selected_binary()
                    .map(|b| b.path.clone())
                    .unwrap_or_default();
                let name = res
                    .project_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "SwitchProject".to_string());
                let _ = save_project_manifest(
                    &res.project_dir,
                    &name,
                    &src_bin,
                    res.elf_path
                        .as_deref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .as_str(),
                    res.ghidra_project_file
                        .as_deref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .as_str(),
                    res.binary_info.clone(),
                    npdm,
                );
                self.settings.add_recent_project(&res.project_dir);
                let _ = self.settings.save();
                self.stepper_step = 4;
                self.open_project(&res.project_dir);
                self.page = Page::Decompiler;
                self.status_toast = Some(("Decompilation finished successfully!".to_string(), false));
                if self.build_after_decompile {
                    self.start_build();
                }
            } else {
                self.pipeline_stage = format!("Failed: {}", res.error_message);
                self.status_toast = Some((res.error_message, true));
            }
        }
    }

    fn start_build(&mut self) {
        let Some(dir) = self.current_project.as_ref().map(|p| p.project_dir.clone()) else {
            self.status_toast = Some(("Open or decompile a project first.".to_string(), true));
            return;
        };
        if self.build_running {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_flag.clone();
        self.build_running = true;
        self.build_rx = Some(rx);
        self.build_progress = (0, 0);
        self.build_logs.clear();
        self.build_error_view = None;
        self.page = Page::Build;
        let (target, plat)=(self.target, self.platform);
        std::thread::spawn(move || {
            let r = crate::builder::build_on(&dir, target, plat, &tx, cancel);
            let _ = tx.send(crate::builder::BuildEvent::Finished(r));
        });
    }

    fn poll_build(&mut self, ctx: &egui::Context) {
        if !self.build_running {
            return;
        }
        ctx.request_repaint();
        let mut done = None;
        if let Some(ref rx) = self.build_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    crate::builder::BuildEvent::Log(m) => self.build_logs.push(m),
                    crate::builder::BuildEvent::Progress(a, b) => self.build_progress = (a, b),
                    crate::builder::BuildEvent::Finished(r) => done = Some(r),
                }
            }
        }
        if let Some(r) = done {
            self.build_running = false;
            self.build_rx = None;
            match r {
                Ok(rep) => {
                    self.status_toast = Some((
                        format!("Build done: {} of {} functions compile", rep.ok, rep.total),
                        false,
                    ));
                    self.build_report = Some(rep);
                }
                Err(e) => {
                    self.build_logs.push(format!("Build failed: {}", e));
                    self.status_toast = Some((e, true));
                }
            }
        }
    }

    /// the Switch games in the games folder (.xci / .nsp), re-read every 10 s
    #[allow(dead_code)]
    fn scan_games(&mut self) {
        if self.games_scanned.map(|t| t.elapsed().as_secs() < 10).unwrap_or(false) {
            return;
        }
        self.games_scanned = Some(std::time::Instant::now());
        let dir = self.settings.games_folder();
        let mut v: Vec<PathBuf> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && crate::nx_container::is_container(p))
            .collect();
        v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default());
        self.games = v;
    }

    fn target_picker(&mut self,ui:&mut egui::Ui){
        use crate::target::Target;
        ui.add_enabled_ui(!self.build_running && !self.pipeline_running,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.label("Rebuild in");
                let mut changed=false;
                for t in [Target::C,Target::Cpp,Target::Rust] {
                    changed|=ui.selectable_value(&mut self.target,t,t.label()).changed();
                }
                ui.label("for");
                for p in [crate::target::Platform::Linux,crate::target::Platform::Windows] {
                    changed|=ui.selectable_value(&mut self.platform,p,p.label()).changed();
                }
                if changed {
                    self.build_report=self.current_project.as_ref().and_then(|p|crate::builder::BuildReport::load_on(&p.project_dir,self.target,self.platform));
                    self.build_error_view=None;
                    self.build_logs.clear();
                }
            });
        });
    }

    fn render_build_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "🔨", "Build", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = self.current_project.is_some() && !self.build_running && !self.pipeline_running;
                let b = big_button(&format!("Rebuild {} · {}",self.target.label(),self.platform.label()), ACCENT_GREEN, can);
                if ui.add_enabled(can, b).on_hover_text("Rebuild the existing Ghidra export in the selected language, for the selected platform").clicked() {
                    self.start_build();
                }
                if self.build_running && ui.button("Cancel").clicked() {
                    self.cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(ref p) = self.current_project {
                    let bdir = p.project_dir.join(self.target.folder_on(self.platform));
                    if bdir.is_dir() && ui.button("📂  Open build folder").clicked() {
                        crate::plat::open(&bdir);
                    }
                }
            });
        });
        self.target_picker(ui);
        if ui.link("Open Native Play to build the executable from the original modules").clicked(){self.page=Page::Native;}
        ui.label(
            RichText::new("Every decompiled function is compiled on its own, with headers made from what Ghidra knows (types, globals, prototypes). \
                           The ones that fail are listed: click one to see its code and the compiler's error. Each language produces its own libgame.a static library. A playable port needs a runtime.")
                .size(12.5)
                .color(TEXT_SECONDARY),
        );
        ui.add_space(10.0);
        if self.current_project.is_none() {
            ui.label(RichText::new("Open a project (Setup: Recent Projects) or decompile a game first.").color(TEXT_MUTED));
            return;
        }
        if self.build_running {
            let (a, b) = self.build_progress;
            let frac = if b > 0 { a as f32 / b as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).text(if b > 0 { format!("Compiling {a} / {b}") } else { "Preparing headers …".to_string() }));
        }
        if let Some(rep) = self.build_report.clone() {
            let pct = if rep.total > 0 { 100.0 * rep.ok as f32 / rep.total as f32 } else { 0.0 };
            ui.columns(4, |cols| {
                Self::render_stat_card(&mut cols[0], "Compile", &format!("{} / {}", rep.ok, rep.total), ACCENT_GREEN);
                Self::render_stat_card(&mut cols[1], "Success", &format!("{:.1}%", pct), ACCENT_CYAN);
                Self::render_stat_card(&mut cols[2], "Fail", &rep.failed.len().to_string(), ACCENT_RED);
                Self::render_stat_card(&mut cols[3], "Time", &format!("{:.0} s · {}", rep.seconds, rep.compiler), ACCENT_AMBER);
            });
            if rep.not_decompiled > 0 {
                ui.label(
                    RichText::new(format!(
                        "{} functions were not decompiled (raise Settings: Max Functions to Decompile; 0 = all), so they are not built.",
                        rep.not_decompiled
                    ))
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
            }
            ui.add_space(8.0);
            card_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold(format!("Functions that do not compile ({})", rep.failed.len()), 16.0));
                    ui.add(egui::TextEdit::singleline(&mut self.build_filter).hint_text("Filter …").desired_width(200.0));
                });
                ui.add_space(4.0);
                let q = self.build_filter.to_lowercase();
                let mut open: Option<String> = None;
                ScrollArea::vertical().id_salt("build_fail").max_height(ui.available_height() - 120.0).auto_shrink([false, true]).show(ui, |ui| {
                    for f in rep.failed.iter().filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q) || f.error.to_lowercase().contains(&q)) {
                        ui.horizontal(|ui| {
                            if ui.link(RichText::new(&f.name).monospace().color(ACCENT_CYAN)).clicked() {
                                open = Some(f.name.clone());
                            }
                            ui.label(RichText::new(&f.error).size(12.0).color(TEXT_SECONDARY));
                        });
                    }
                    if rep.failed.is_empty() {
                        ui.label(RichText::new("Every decompiled function compiles.").color(ACCENT_GREEN));
                    }
                });
                if let Some(name) = open {
                    self.open_function_by_name(&name);
                }
            });
        }
        if !self.build_logs.is_empty() {
            ui.add_space(8.0);
            for l in self.build_logs.iter().rev().take(6).rev() {
                ui.label(RichText::new(l).size(12.0).color(TEXT_SECONDARY));
            }
        }
    }

    /// show a function in the Decompiler page, with its build error under the code when it has one
    fn open_function_by_name(&mut self, name: &str) {
        let Some(idx) = self.current_project.as_ref().and_then(|p| p.functions.iter().position(|f| f.name == name)) else { return };
        self.select_function(idx);
        let err = self
            .current_project
            .as_ref()
            .and_then(|p| fs::read_to_string(p.project_dir.join(self.target.folder_on(self.platform)).join("errors").join(format!("{}.txt", name))).ok());
        self.build_error_view = err.map(|e| (name.to_string(), e));
        self.page = Page::Decompiler;
    }

    fn open_project(&mut self, dir: &Path) {
        self.build_report = crate::builder::BuildReport::load_on(dir,self.target,self.platform);
        self.build_error_view = None;
        let proj = load_project(dir);
        self.selected_func_idx = None;
        self.cached_c.clear();
        self.cached_asm.clear();
        self.note_draft.clear();
        let has_funcs = !proj.functions.is_empty();
        self.current_project = Some(proj);
        if has_funcs {
            self.select_function(0);
        }
    }

    fn select_function(&mut self, idx: usize) {
        if let Some(ref proj) = self.current_project {
            if let Some(f) = proj.functions.get(idx) {
                self.selected_func_idx = Some(idx);
                self.cached_c = proj.read_decompiled_c(f);
                self.cached_asm = proj.read_disasm(f);
                self.note_draft = proj.notes.get(&f.address).cloned().unwrap_or_default();
            }
        }
    }

    #[allow(dead_code)]
    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar")
            .exact_width(235.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(BG_SIDEBAR)
                    .stroke(Stroke::new(1.0f32, BORDER))
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                let panel_bottom = ui.max_rect().bottom();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().button_padding.y = 6.0;
                ui.spacing_mut().item_spacing.y = 6.0;
                // Brand: two Joy-Con with the name between them
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (r1, _) = ui.allocate_exact_size(Vec2::new(14.0, 50.0), egui::Sense::hover());
                    ui.painter().rect_filled(r1, CornerRadius::same(7), ACCENT_CYAN);
                    ui.painter().circle_filled(r1.center_top() + Vec2::new(0.0, 15.0), 3.0, BG_SIDEBAR);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(bold("SWITCH", 26.0).color(TEXT_PRIMARY));
                        ui.label(bold("DECOMP STUDIO", 11.5).color(ACCENT_CYAN));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r2, _) = ui.allocate_exact_size(Vec2::new(14.0, 50.0), egui::Sense::hover());
                        ui.painter().rect_filled(r2, CornerRadius::same(7), ACCENT_RED);
                        ui.painter().circle_filled(r2.center_bottom() - Vec2::new(0.0, 15.0), 3.0, BG_SIDEBAR);
                    });
                });
                ui.add_space(10.0);
                let (gr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 3.0), egui::Sense::hover());
                paint_gradient(ui.painter(), gr, ACCENT_CYAN, ACCENT_RED);
                ui.add_space(12.0);

                let nav_items = [
                    ("🎮   Games & Import", Page::Setup),
                    ("📄   Decompiler", Page::Decompiler),
                    ("▶   Native Play", Page::Native),
                    ("📄   RomFS Extractor", Page::Romfs),
                    ("🔨   Build", Page::Build),
                    ("🔍   Binary Inspector", Page::Inspector),
                    ("📋   Strings & Symbols", Page::StringsSymbols),
                    ("⚡   Ghidra Pipeline", Page::Pipeline),
                    ("⚙   Settings", Page::Settings),
                ];

                for (label, target) in nav_items {
                    let active = self.page == target;
                    let fill = if active {
                        Color32::from_rgb(0x16, 0x23, 0x38)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let txt_col = if active { Color32::WHITE } else { TEXT_SECONDARY };
                    let fill = if active { Color32::from_rgb(0x12, 0x2C, 0x48) } else { fill };
                    let btn = egui::Button::new(if active { bold(label, 15.5) } else { RichText::new(label).size(15.5) }.color(txt_col))
                        .fill(fill)
                        .stroke(if active { Stroke::new(1.0f32, ACCENT_CYAN.gamma_multiply(0.6)) } else { Stroke::NONE })
                        .corner_radius(CornerRadius::same(12))
                        .min_size(Vec2::new(ui.available_width(), 36.0));
                    let resp = ui.add(btn);
                    if active {
                        // glowing accent bar on the left of the current page
                        let r = resp.rect;
                        let bar = egui::Rect::from_min_size(r.left_top() + Vec2::new(0.0, 9.0), Vec2::new(4.0, r.height() - 18.0));
                        ui.painter().rect_filled(bar.expand(3.0), CornerRadius::same(4), ACCENT_CYAN.gamma_multiply(0.25));
                        ui.painter().rect_filled(bar, CornerRadius::same(2), ACCENT_CYAN);
                    }
                    if resp.clicked() {
                        self.page = target;
                    }
                    ui.add_space(1.0);
                }

                // the project and Ghidra buttons: at the bottom when there is room, else right after the pages
                let bottom_h = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::new("sidebar_bottom_h"))).unwrap_or(190.0);
                let spare = panel_bottom - ui.cursor().top() - bottom_h;
                ui.add_space(spare.max(10.0));
                let top = ui.cursor().top();
                ui.vertical(|ui| {
                    let open_btn = egui::Button::new(RichText::new("Open Existing Project").strong())
                        .min_size(Vec2::new(ui.available_width(), 34.0))
                        .corner_radius(CornerRadius::same(8));
                    if ui.add(open_btn).clicked() {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("Open Switch Studio Project")
                            .set_directory(&self.settings.projects_dir)
                            .pick_folder()
                        {
                            if dir.join("project.json").is_file()
                                || dir.join("export").join("metadata.json").is_file()
                            {
                                self.open_project(&dir);
                                self.page = Page::Decompiler;
                            } else {
                                self.status_toast = Some((
                                    "Selected folder is not a Switch Studio project.".to_string(),
                                    true,
                                ));
                            }
                        }
                    }
                    ui.add_space(8.0);
                    card_frame().inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                        let ready = get_analyze_headless_path(&self.settings.ghidra_dir).is_some();
                        let (badge_txt, badge_col) = if ready {
                            ("✔ Ghidra", ACCENT_GREEN)
                        } else {
                            ("✖ No Ghidra", ACCENT_RED)
                        };
                        let mut clicked = false;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(badge_txt).strong().size(13.0).color(badge_col))
                                .on_hover_text(if ready { self.settings.ghidra_dir.as_str() } else { "Set the Ghidra folder in Settings" });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let gh_btn = egui::Button::new(RichText::new("Open Ghidra").strong().size(13.0))
                                    .corner_radius(CornerRadius::same(8));
                                clicked = ui.add_enabled(ready, gh_btn).clicked();
                            });
                        });
                        if clicked {
                            let gpr = self
                                .current_project
                                .as_ref()
                                .filter(|p| !p.ghidra_project_file.is_empty())
                                .map(|p| PathBuf::from(&p.ghidra_project_file));
                            match launch_ghidra_gui(&self.settings, gpr.as_deref()) {
                                Ok(msg) => self.status_toast = Some((msg, false)),
                                Err(e) => self.status_toast = Some((e, true)),
                            }
                        }
                    });

                });
                let h = ui.cursor().top() - top + 4.0;
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("sidebar_bottom_h"), h));
                });
            });
    }

    #[allow(dead_code)]
    fn render_stepper(&self, ui: &mut egui::Ui) {
        let steps = [
            ("1", "Select Switch Binary"),
            ("2", "NSO to AArch64 ELF"),
            ("3", "Ghidra Decompilation"),
            ("4", "Explore & Export C"),
        ];
        ui.columns(4, |cols| {
            for (idx, (num, title)) in steps.iter().enumerate() {
                let (fill, border, badge_col, txt_col) = if idx < self.stepper_step {
                    (
                        Color32::from_rgb(0x10, 0x26, 0x1E),
                        Color32::from_rgb(0x1E, 0x5A, 0x38),
                        ACCENT_GREEN,
                        Color32::from_rgb(0x86, 0xEF, 0xAC),
                    )
                } else if idx == self.stepper_step {
                    (
                        Color32::from_rgb(0x13, 0x25, 0x3B),
                        ACCENT_CYAN,
                        ACCENT_CYAN,
                        TEXT_PRIMARY,
                    )
                } else {
                    (BG_CARD, BORDER, TEXT_MUTED, TEXT_MUTED)
                };
                Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0f32, border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(&mut cols[idx], |ui| {
                        ui.horizontal(|ui| {
                            let mark = if idx < self.stepper_step { "✓" } else { *num };
                            ui.label(RichText::new(mark).strong().color(badge_col));
                            ui.label(RichText::new(*title).strong().size(12.0).color(txt_col));
                        });
                    });
            }
        });
    }

    fn native_tick(&mut self, ctx:&egui::Context) {
        let Some(job)=self.native_job.as_mut() else{return};
        ctx.request_repaint_after(std::time::Duration::from_millis(400));
        self.native_log=crate::native::tail(&job.log).unwrap_or_default();
        self.native_message=match job.poll() {
            Ok(None)=>return,
            Ok(Some(s))=>s,
            Err(e)=>e.to_string()
        };
        self.native_job=None;
        self.card_state=None;
        self.play_after_build();
    }

    fn treasure_panel(&mut self,ui:&mut egui::Ui,root:&std::path::Path) {
        let runtime=crate::supertreasure::Treasure::new(root);
        let busy=self.native_job.is_some()||self.pipeline_running||self.build_running||self.romfs.busy();
        let installed=runtime.image.is_file();
        let ready=installed&&runtime.ready();
        card_frame().show(ui,|ui|{
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui|{
                ui.label(bold("Captain Toad · Treasure Tracker",17.));
                ui.colored_label(ACCENT_CYAN,"SuperTreasure  ·  Vulkan");
                if ready {ui.colored_label(ACCENT_GREEN,"Built");}
                ui.hyperlink_to("Project","https://github.com/vfjoo888/SuperTreasure");
            });
            if !installed {
                ui.colored_label(ACCENT_AMBER,"Missing SuperTreasure Linux runtime.");
                return;
            }
            if !ready {
                ui.small(if runtime.dir.join("preparing").exists(){
                    if busy {"Preparing shaders and native code…"}else{"Build unfinished. Retry Build Vulkan or check build.log."}
                }else{"Requires extracted version 1.4.2. Open setup for separate ExeFS and RomFS folders."});
            }
            let mut launch=None;
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(!busy,egui::Button::new("Open setup")).clicked(){
                    launch=Some(runtime.launch(false));
                }
                if ui.add_enabled(!busy,egui::Button::new("Build Vulkan")).on_hover_text("Choose the game folder containing exefs and romfs. Builds code, shaders and a local copy of the game data.").clicked(){
                    if let Some(path)=rfd::FileDialog::new().set_title("Captain Toad 1.4.2 game folder").pick_folder(){
                        launch=Some(runtime.build_folder(root,&path,None));
                    }
                }
                if ui.add_enabled(ready&&!busy,big_button("▶  Play Vulkan",ACCENT_GREEN,ready&&!busy)).clicked(){
                    launch=Some(runtime.launch(true));
                }
                if runtime.dir.is_dir() && ui.button("Folder & logs").clicked(){
                    crate::plat::open(&runtime.dir);
                }
            });
            if let Some(result)=launch {
                self.native_log.clear();
                match result {
                    Ok(job)=>{self.native_message=format!("SuperTreasure · {}",job.log.file_name().unwrap().to_string_lossy());self.native_job=Some(job);}
                    Err(e)=>self.native_message=e.to_string()
                }
            }
        });
        ui.add_space(10.);
    }

    fn native_page(&mut self,ui:&mut egui::Ui) {
        use crate::native::Game;
        page_header(ui,"▶","Native Play","Linux x86-64  ·  Native game builds");
        let root=PathBuf::from(&self.settings.projects_dir);
        if !self.native_message.is_empty(){ui.label(bold(&self.native_message,14.).color(ACCENT_CYAN));}
        if !self.native_log.is_empty(){ui.monospace(&self.native_log);}
        // the game-specific runtimes only for their own game (or when no game is picked)
        let sel=self.lib_game().map(|g|g.name.to_lowercase());
        if sel.as_ref().is_none_or(|n|n.contains("lego city")) {self.lego_panel.show(ui,&root,&mut self.manual_game);}
        if sel.as_ref().is_none_or(|n|n.contains("captain toad")) {self.treasure_panel(ui,&root);}
        ui.label(bold("SwitchRecomp by MZ Labs  ·  OpenGL & Vulkan",17.));
        ui.label("Build directly from ExeFS or a homebrew NRO. Games also need their matching RomFS data. Compatibility varies by title.");
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui|{
            if ui.button("Open game folder").clicked(){
                if let Some(d)=rfd::FileDialog::new().pick_folder(){self.manual_game=Some(d);}
            }
            ui.checkbox(&mut self.optimize_native,"Optimize for play").on_hover_text("Use Clang -O2. The first build takes longer.");
            if ui.button("Extract RomFS").clicked(){self.page=Page::Romfs;}
            if ui.button("Open NRO").clicked(){
                if let Some(d)=rfd::FileDialog::new().add_filter("Homebrew",&["nro"]).pick_file(){self.manual_game=Some(d);}
            }
        });
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui|{
            ui.label("Launch options");
            let renderer=&mut self.native_options.renderer;
            egui::ComboBox::from_id_salt("native_renderer").selected_text(renderer.label()).show_ui(ui,|ui|{
                for option in crate::native::Renderer::OPTIONS {
                    ui.selectable_value(renderer,option,option.label());
                }
            }).response.on_hover_text("NVN requires an NVN game. Eden uses Vulkan for GPU commands. Both are experimental and still require the game files.");
            for (label,setting,on,off) in [("Display",&mut self.native_options.fullscreen,"Fullscreen","Windowed"),("Mode",&mut self.native_options.docked,"Docked","Handheld")]{
                egui::ComboBox::from_id_salt(label).selected_text(match setting {Some(true)=>on,Some(false)=>off,None=>label}).show_ui(ui,|ui|{
                    ui.selectable_value(setting,None,"Game default");
                    ui.selectable_value(setting,Some(true),on);
                    ui.selectable_value(setting,Some(false),off);
                });
            }
            ui.small("This session only");
        });
        let mut games=vec![];
        if let Some(p)=&self.manual_game {
            match Game::new(p,&root){Ok(g)=>games.push(g),Err(e)=>{ui.colored_label(ACCENT_AMBER,e);}}
        }
        let mut dirs:Vec<_>=fs::read_dir(root.join("_extracted")).into_iter().flatten().flatten().map(|e|e.path()).collect();
        dirs.sort();
        for d in dirs{
            if let Ok(game)=Game::new(&d,&root){
                if !games.iter().any(|g|g.out==game.out){games.push(game)}
            }
        }
        if let Some(ex)=self.lib_game().and_then(|g|g.extracted.clone()).and_then(|e|crate::plat::real(&e).ok()) {
            let manual=self.manual_game.clone();
            games.retain(|g|g.input.starts_with(&ex)||manual.as_ref().is_some_and(|m|g.input.starts_with(m)));
        }
        if games.is_empty(){ui.label("Import the game (its ExeFS must be extracted), or open an extracted game folder here.");}
        for game in games {
            let profile=game.profile();
            let active=game.active();
            let busy=active||self.native_job.is_some()||self.pipeline_running||self.build_running||self.romfs.busy();
            let playable=game.ready_with(&profile);
            let built=game.built();
            ui.add_space(8.);
            card_frame().show(ui,|ui|{
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui|{
                    ui.label(bold(&game.name,17.));
                    let (label,color)=if let Some(error)=profile.problem.as_deref(){(error,ACCENT_AMBER)}
                       else if active {("Running",ACCENT_CYAN)}
                       else if playable {("Built with data",ACCENT_GREEN)}
                       else if !built && game.unfinished(){("Build unfinished",ACCENT_AMBER)}
                       else if game.input.is_file()||game.source_data().is_ok_and(|p|p.is_some()){("Ready to build",ACCENT_CYAN)}
                       else if built{("Built · RomFS missing or invalid",ACCENT_AMBER)}
                       else{("ExeFS only · RomFS missing",ACCENT_AMBER)};
                    ui.colored_label(color,label);
                });
                if active{
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(450));
                    if game.out.join("building").exists(){
                        let log=crate::native::tail(&game.out.join("build.log")).unwrap_or_default();
                        if let Some((phase,n,d))=crate::native::phase(&log){
                            ui.add(egui::ProgressBar::new(n as f32/d as f32).text(format!("{phase}   {n} / {d}")));
                        }else if let Some(last)=log.lines().last(){ui.small(last);}
                    }
                }
                ui.small(&profile.summary);
                if profile.botw {crate::botw::show(ui,profile.mapped,&mut self.botw_search);}
                if profile.toad {
                    ui.hyperlink_to("SuperTreasure · Captain Toad 1.4.2 requirements", "https://github.com/vfjoo888/SuperTreasure");
                }
                ui.small(game.input.display().to_string());
                if profile.problem.is_none() {
                    ui.horizontal_wrapped(|ui| {
                        use crate::target::Target;
                        ui.label(bold("Ghidra", 14.));
                        ui.label("Decompile & rebuild");
                        for lang in [Target::C, Target::Cpp, Target::Rust] {
                            if ui.add_enabled(!busy, egui::Button::new(lang.label()))
                                .on_hover_text("Analyze the main executable in a new project. Rebuild the exported functions into libgame.a.")
                                .clicked() {
                                if let Err(error) = lang.check() {
                                    self.status_toast = Some((error, true));
                                    return;
                                }
                                let input = if game.input.is_dir() { game.input.join("main") } else { game.input.clone() };
                                self.load_input_path(input);
                                if self.selected_binary().is_some() {
                                    self.project_name_input = format!("Ghidra_{}", game.out.file_name().unwrap().to_string_lossy());
                                    self.target = lang;
                                    self.build_after_decompile = true;
                                    self.start_decompilation();
                                }
                            }
                        }
                        ui.small("Source + static library");
                    });
                    ui.separator();
                }
                if profile.problem.is_some(){return;}
                let mut launch=None;
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!busy,egui::Button::new("Check files")).on_hover_text("Compare modules with the last build and check game data.").clicked(){
                        self.native_log.clear();
                        self.native_message=format!("{} · {}",game.name,game.check_files().unwrap_or_else(|e|e.to_string()));
                    }
                    if ui.add_enabled(!busy, big_button(if built{"Rebuild native"}else{"Build native"},ACCENT_CYAN,!busy)).clicked(){
                        launch=Some(game.compile(None,self.optimize_native));
                    }
                    if game.input.is_dir() && !playable && game.source_data().is_ok_and(|v|v.is_none()) &&
                        ui.add_enabled(!busy&&!self.romfs.busy(),egui::Button::new("Extract for game")).on_hover_text("Unpack a plain RomFS image into this game's folder.").clicked(){
                        let base=if game.input.file_name().is_some_and(|n|n.eq_ignore_ascii_case("exefs")){
                            game.input.parent().unwrap_or(&game.input)
                        }else{&game.input};
                        self.romfs.for_game(base);
                        self.page=Page::Romfs;
                    }
                    if game.input.is_dir() && !playable && ui.add_enabled(!busy,egui::Button::new("Find emulator exports")).on_hover_text("Search for extracted RomFS folders by title ID in emulator dumps, Downloads, Documents and SwitchDecompProjects/Exports.").clicked(){
                        self.native_log.clear();
                        self.exports=None;
                        match game.exports(){
                            Ok(paths)=>{self.native_message=format!("{} · Found {} candidate folders. Check the game version before building.",game.name,paths.len());self.exports=Some((game.input.clone(),paths));}
                            Err(error)=>self.native_message=error
                        }
                    }
                    if !game.input.is_file() && ui.add_enabled(!busy,egui::Button::new("Attach RomFS & build")).on_hover_text("Select this game's extracted RomFS or a folder containing romfs or extract/romfs. Files are copied to the native output.").clicked(){
                        if let Some(path)=rfd::FileDialog::new().pick_folder(){launch=Some(game.compile(Some(&path),self.optimize_native));}
                    }
                    if ui.add_enabled(!busy&&playable,big_button("▶  Play native",ACCENT_GREEN,!busy&&playable)).on_disabled_hover_text("Finish a native build with game data first.").clicked(){
                        launch=Some(game.play_with(self.native_options));
                    }
                    if game.out.is_dir()&&ui.button("Folder & logs").clicked(){crate::plat::open(&game.out);}
                });
                if let Some((_,paths))=self.exports.as_ref().filter(|(input,_)|*input==game.input){
                    for path in paths{
                        ui.horizontal_wrapped(|ui|{
                            if ui.add_enabled(!busy,egui::Button::new("Use export & build")).clicked(){
                                launch=Some(game.compile(Some(path),self.optimize_native));
                            }
                            ui.small(path.display().to_string());
                        });
                    }
                }
                if let Some(r)=launch{
                    self.native_log.clear();
                    match r {
                        Ok(job)=>{self.native_message=format!("{} · {}",game.name,job.log.file_name().unwrap().to_string_lossy());self.native_job=Some(job);}
                        Err(e)=>self.native_message=e.to_string()
                    }
                }
            });
        }
    }

    fn render_setup_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, "🎮", "Modules & import",
            "The modules of the game you picked, or of a dump, ExeFS folder or .nso / .nro / .elf you drop on the window.");
        // Drop Zone Card
        Frame::new()
            .fill(Color32::from_rgb(0x10, 0x18, 0x27))
            .stroke(Stroke::new(1.5f32, Color32::from_rgb(0x2A, 0x3B, 0x59)))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(22))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("Drop your Switch ExeFS folder or binary anywhere on this window")
                            .size(16.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Supports game dumps (.xci / .nsp, with your prod.keys), extracted exefs/ folders (main, rtld, subsdk*, sdk, main.npdm), or standalone .nso, .nro and AArch64 .elf files")
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 515.0).max(0.0) / 2.0);
                        let btn_folder = egui::Button::new(
                            RichText::new("Browse ExeFS / Game Folder").strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(0x02, 0x84, 0xC7))
                        .corner_radius(CornerRadius::same(9))
                        .min_size(Vec2::new(205.0, 36.0));
                        if ui.add(btn_folder).clicked() {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_title("Select Switch Game or ExeFS Folder")
                                .pick_folder()
                            {
                                self.load_input_path(dir);
                            }
                        }
                        ui.add_space(8.0);
                        let btn_file = egui::Button::new(
                            RichText::new("Browse Game / Binary (.xci .nsp .nso .nro .elf)").strong(),
                        )
                        .corner_radius(CornerRadius::same(9))
                        .min_size(Vec2::new(300.0, 36.0));
                        if ui.add(btn_file).clicked() {
                            if let Some(file) = rfd::FileDialog::new()
                                .set_title("Select Switch Game Dump or Binary")
                                .add_filter("Switch games and binaries", &["xci", "nsp", "nso", "nro", "elf", "XCI", "NSP"])
                                .add_filter("All files", &["*"])
                                .pick_file()
                            {
                                self.load_input_path(file);
                            }
                        }
                    });
                });
            });

        ui.add_space(14.0);

        // Two-column bottom: Detected Modules + Recent Projects
        ui.columns(2, |cols| {
            // Left: Detected Switch Executables
            card_frame().show(&mut cols[0], |ui| {
                ui.horizontal(|ui| {
                    ui.label(bold("Detected Switch Executables", 16.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let badge = if let Some(ref scan) = self.scan_result {
                            if let Some(ref npdm) = scan.npdm {
                                format!("{} [{}]", npdm.title_name, npdm.title_id)
                            } else {
                                format!("{} binary(ies)", scan.binaries.len())
                            }
                        } else {
                            "No binary loaded".to_string()
                        };
                        ui.label(RichText::new(badge).size(11.5).strong().color(ACCENT_CYAN));
                    });
                });
                ui.add_space(8.0);

                let mut newly_selected = None;
                ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    if let Some(ref scan) = self.scan_result {
                        for (idx, b) in scan.binaries.iter().enumerate() {
                            let selected = self.selected_bin_idx == Some(idx);
                            let label = format!(
                                "{}  |  {} ({})  |  {}  |  BuildID: {}",
                                b.filename,
                                b.format_type,
                                b.arch,
                                fmt_bytes(b.file_size),
                                if b.build_id.is_empty() {
                                    "—"
                                } else {
                                    &b.build_id[..b.build_id.len().min(16)]
                                }
                            );
                            if ui.selectable_label(selected, label).clicked() {
                                newly_selected = Some(idx);
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new("Select or drop an ExeFS folder to list modules.")
                                .color(TEXT_MUTED),
                        );
                    }
                });
                if let Some(idx) = newly_selected {
                    self.selected_bin_idx = Some(idx);
                }

                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Project:").color(TEXT_SECONDARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.project_name_input)
                            .hint_text("e.g. LinksAwakening_main")
                            .desired_width(190.0),
                    );
                    let enabled = self.selected_binary().is_some() && !self.pipeline_running && !self.build_running;
                    let cta = big_button(
                        if self.build_after_decompile { "Ghidra · Decompile & Rebuild" } else { "Ghidra · Decompile" },
                        ACCENT_RED,
                        enabled,
                    );
                    if ui.add_enabled(enabled, cta).clicked() {
                        self.start_decompilation();
                    }
                });
                self.target_picker(ui);
                ui.add_enabled(!self.pipeline_running && !self.build_running,egui::Checkbox::new(&mut self.build_after_decompile, "Rebuild after Ghidra finishes"));
            });

            // Right: Recent Projects
            card_frame().show(&mut cols[1], |ui| {
                ui.label(bold("Recent Projects", 16.0));
                ui.add_space(8.0);
                let mut to_open: Option<PathBuf> = None;
                ScrollArea::vertical().max_height(265.0).show(ui, |ui| {
                    let recents = self.settings.recent_projects.clone();
                    let mut any = false;
                    for p_str in recents {
                        let p = PathBuf::from(&p_str);
                        if p.join("project.json").is_file() {
                            any = true;
                            let name = p
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| p_str.clone());
                            if ui
                                .button(
                                    RichText::new(format!("📁  {}\n     {}", name, p_str))
                                        .size(12.0),
                                )
                                .clicked()
                            {
                                to_open = Some(p);
                            }
                            ui.add_space(4.0);
                        }
                    }
                    if !any {
                        ui.label(
                            RichText::new("Decompiled projects will appear here for quick access.")
                                .color(TEXT_MUTED),
                        );
                    }
                });
                if let Some(p) = to_open {
                    self.open_project(&p);
                    self.page = Page::Decompiler;
                }
            });
        });
    }

    fn render_stat_card(ui: &mut egui::Ui, title: &str, value: &str, accent: Color32) {
        card_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (bar, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), egui::Sense::hover());
            paint_gradient(ui.painter(), bar, accent, accent.gamma_multiply(0.15));
            ui.add_space(6.0);
            ui.label(bold(title.to_uppercase(), 11.5).color(TEXT_SECONDARY));
            ui.add(egui::Label::new(bold(value, 30.0).color(accent.lerp_to_gamma(Color32::WHITE, 0.55))).truncate())
                .on_hover_text(value);
        });
    }

    fn render_decompiler_page(&mut self, ui: &mut egui::Ui) {
        // KPI row
        let (p_name, n_funcs, n_decomp, n_strings) = if let Some(ref p) = self.current_project {
            (
                p.name.clone(),
                p.functions.len().to_string(),
                p.functions.iter().filter(|f| f.decompiled).count().to_string(),
                p.strings.len().to_string(),
            )
        } else {
            ("None".into(), "0".into(), "0".into(), "0".into())
        };

        let _ = &p_name;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{n_funcs} functions  ·  {n_decomp} decompiled to C  ·  {n_strings} strings")).size(13.0).color(TEXT_SECONDARY));
            if let Some(r) = &self.build_report {
                let pct = if r.total > 0 { 100.0 * r.ok as f32 / r.total as f32 } else { 0.0 };
                if ui.link(RichText::new(format!("Last {} build: {} of {} compile ({:.0}%), {} fail", self.target.label(), r.ok, r.total, pct, r.failed.len()))
                    .size(13.0).color(if r.failed.is_empty() { ACCENT_GREEN } else { ACCENT_AMBER })).clicked() {
                    self.page = Page::Build;
                }
            }
        });
        ui.add_space(4.0);
        if let Some((name, err)) = self.build_error_view.clone() {
            let sel = self.selected_func_idx.and_then(|i| self.current_project.as_ref().map(|p| p.functions[i].name.clone()));
            if sel.as_deref() == Some(name.as_str()) {
                ui.add_space(6.0);
                Frame::new()
                    .fill(Color32::from_rgb(0x2A, 0x12, 0x1A))
                    .stroke(Stroke::new(1.0f32, ACCENT_RED))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Build error in {}", name)).strong().color(ACCENT_RED));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Close").clicked() {
                                    self.build_error_view = None;
                                }
                            });
                        });
                        // "…/build/src/<file>.c:376:12: error: …" -> "line 374: …" (the build adds 2 lines before the code)
                        let short: String = err
                            .lines()
                            .filter(|l| l.contains("error"))
                            .take(4)
                            .map(|l| {
                                let mut it = l.splitn(4, ':');
                                let (_f, ln, _col, rest) = (it.next(), it.next(), it.next(), it.next());
                                match (ln.and_then(|n| n.trim().parse::<i64>().ok()), rest) {
                                    (Some(n), Some(r)) => format!("line {}: {}", n - 2, r.trim().trim_start_matches("error: ")),
                                    _ => l.to_string(),
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.label(RichText::new(short).monospace().size(11.5).color(TEXT_PRIMARY));
                    });
            }
        }

        ui.add_space(12.0);

        let avail = ui.available_size();
        // the three panels share the width: list and info shrink on small windows, the code gets the rest
        let left_w = (avail.x * 0.27).clamp(190.0, 265.0);
        let right_w = (avail.x * 0.25).clamp(180.0, 250.0);
        let narrow = avail.x < 1050.0;
        if !narrow && self.code_tab == CodeTab::Details {
            self.code_tab = CodeTab::DecompiledC;
        }
        ui.horizontal_top(|ui| {
            // Left: Function list
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, avail.y - 8.0),
                Layout::top_down(Align::Min),
                |ui| {
                    card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
                        ui.label(bold("Functions", 16.0));
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.func_search)
                                .hint_text("Filter name or 0x addr...")
                                .desired_width(ui.available_width()),
                        );
                        ui.checkbox(&mut self.only_decompiled, "Decompiled only");
                        ui.add_space(4.0);

                        let mut clicked_idx = None;
                        let q = self.func_search.trim().to_lowercase();
                        ScrollArea::vertical()
                            .id_salt("func_list_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Some(ref proj) = self.current_project {
                                    let mut shown = 0usize;
                                    for (idx, f) in proj.functions.iter().enumerate() {
                                        if self.only_decompiled && !f.decompiled {
                                            continue;
                                        }
                                        if !q.is_empty()
                                            && !f.name.to_lowercase().contains(&q)
                                            && !f.address.to_lowercase().contains(&q)
                                        {
                                            continue;
                                        }
                                        let selected = self.selected_func_idx == Some(idx);
                                        let dot = if f.decompiled { "●" } else { "○" };
                                        let label = format!("{} {} [{}]", dot, f.name, f.address);
                                        if ui.selectable_label(selected, label).clicked() {
                                            clicked_idx = Some(idx);
                                        }
                                        shown += 1;
                                        if shown >= 3000 {
                                            break;
                                        }
                                    }
                                } else {
                                    ui.label(
                                        RichText::new("No project loaded yet.").color(TEXT_MUTED),
                                    );
                                }
                            });
                        if let Some(i) = clicked_idx {
                            self.select_function(i);
                        }
                    });
                },
            );

            ui.add_space(8.0);

            // Center: Syntax-Highlighted C & AArch64 Disassembly
            let center_w = if narrow { avail.x - left_w - 2.0 * 24.0 } else { (avail.x - left_w - right_w - 3.0 * 24.0).max(240.0) };
            ui.allocate_ui_with_layout(
                Vec2::new(center_w, avail.y - 8.0),
                Layout::top_down(Align::Min),
                |ui| {
                    card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            let header_txt = self
                                .current_project
                                .as_ref()
                                .and_then(|p| self.selected_func_idx.and_then(|i| p.functions.get(i)))
                                .map(|f| format!("{}  @  {}", f.name, f.address))
                                .unwrap_or_else(|| "Select a function to inspect".to_string());
                            ui.add(egui::Label::new(RichText::new(header_txt).size(14.0).strong().color(ACCENT_CYAN)).truncate());
                            ui.horizontal(|ui| {
                                if ui.button("Open Folder").clicked() {
                                    if let Some(ref p) = self.current_project {
                                        crate::plat::open(&p.project_dir);
                                    }
                                }
                                if ui.button("Save .c").clicked() {
                                    if let Some(file) = rfd::FileDialog::new()
                                        .set_file_name("function.c")
                                        .save_file()
                                    {
                                        if std::fs::write(&file, &self.cached_c).is_ok() {
                                            self.status_toast = Some((
                                                format!("Saved {}", file.display()),
                                                false,
                                            ));
                                        }
                                    }
                                }
                                if ui.button("Copy C").clicked() {
                                    ui.ctx().copy_text(self.cached_c.clone());
                                    self.status_toast =
                                        Some(("Copied decompiled C to clipboard".to_string(), false));
                                }
                            });
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut self.code_tab,
                                CodeTab::DecompiledC,
                                if narrow { "C code" } else { "Decompiled C (Ghidra)" },
                            );
                            ui.selectable_value(
                                &mut self.code_tab,
                                CodeTab::Disasm,
                                if narrow { "Disassembly" } else { "AArch64 Disassembly" },
                            );
                            if narrow {
                                ui.selectable_value(&mut self.code_tab, CodeTab::Details, "Details & Notes");
                            }
                        });
                        ui.add_space(6.0);

                        if self.code_tab == CodeTab::Details {
                            ScrollArea::vertical().id_salt("details_scroll").auto_shrink([false, false]).show(ui, |ui| self.render_details(ui));
                        } else {
                        code_frame().show(ui, |ui| {
                            ScrollArea::both()
                                .id_salt("code_viewer_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let job = match self.code_tab {
                                        CodeTab::DecompiledC => highlight_c_code(&self.cached_c),
                                        CodeTab::Disasm | CodeTab::Details => highlight_aarch64(&self.cached_asm),
                                    };
                                    ui.add(egui::Label::new(job).selectable(true));
                                });
                        });
                        }
                    });
                },
            );

            ui.add_space(8.0);

            // Right: Function Details & Notes (a tab beside the code on narrow windows)
            if !narrow {
            ui.allocate_ui_with_layout(
                Vec2::new(right_w - 10.0, avail.y - 8.0),
                Layout::top_down(Align::Min),
                |ui| {
                    card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
                        self.render_details(ui);
                    });
                },
            );
            }
        });
    }

    fn render_details(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Function Details").size(14.0).strong());
        ui.add_space(6.0);
        if let Some(f) = self
            .current_project
            .as_ref()
            .and_then(|p| self.selected_func_idx.and_then(|i| p.functions.get(i)))
        {
            ui.label(RichText::new(format!("Address: {}", f.address)).size(12.0).color(TEXT_SECONDARY));
            ui.label(RichText::new(format!("Size: {} bytes", f.size)).size(12.0).color(TEXT_SECONDARY));
            ui.label(RichText::new(format!("Calling Conv: {}", f.calling_convention)).size(12.0).color(TEXT_SECONDARY));
            ui.label(RichText::new(format!("Callers: {}  |  Callees: {}", f.callers, f.callees)).size(12.0).color(TEXT_SECONDARY));
            ui.add_space(4.0);
            ui.label(RichText::new(&f.signature).font(FontId::monospace(11.0)).color(ACCENT_CYAN));
        } else {
            ui.label(RichText::new("No function selected.").color(TEXT_MUTED));
        }

        ui.add_space(12.0);
        ui.label(RichText::new("Reverse Engineering Notes").size(13.5).strong());
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::multiline(&mut self.note_draft)
                .desired_rows(10)
                .desired_width(ui.available_width())
                .hint_text("Write notes for this function..."),
        );
        ui.add_space(8.0);
        let save_btn = egui::Button::new(RichText::new("Save Note").strong().color(Color32::WHITE))
            .fill(Color32::from_rgb(0x02, 0x84, 0xC7))
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(ui.available_width(), 32.0));
        if ui.add(save_btn).clicked() {
            if let (Some(ref mut proj), Some(idx)) =
                (&mut self.current_project, self.selected_func_idx)
            {
                if let Some(f) = proj.functions.get(idx) {
                    let addr = f.address.clone();
                    let name = f.name.clone();
                    proj.notes.insert(addr, self.note_draft.clone());
                    if proj.save_notes().is_ok() {
                        self.status_toast =
                            Some((format!("Saved note for {}", name), false));
                    }
                }
            }
        }
}

    fn render_inspector_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "🔍", "Binary Inspector", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.selected_binary().is_some();
                let btn = egui::Button::new(
                    RichText::new("Convert Selected NSO/NRO to AArch64 ELF64")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(if enabled {
                    Color32::from_rgb(0x02, 0x84, 0xC7)
                } else {
                    Color32::from_rgb(0x27, 0x32, 0x44)
                })
                .corner_radius(CornerRadius::same(8));
                if ui.add_enabled(enabled, btn).clicked() {
                    if let Some(bin) = self.selected_binary().cloned() {
                        if let Some(out) = rfd::FileDialog::new()
                            .set_file_name(format!("{}.elf", bin.filename))
                            .save_file()
                        {
                            let base = u64::from_str_radix(
                                self.settings
                                    .switch_base_address
                                    .trim()
                                    .trim_start_matches("0x")
                                    .trim_start_matches("0X"),
                                16,
                            )
                            .unwrap_or(0x7100000000);
                            match convert_to_elf64(Path::new(&bin.path), &out, base) {
                                Ok((p, _)) => {
                                    self.status_toast = Some((
                                        format!("Exported AArch64 ELF64 to {}", p.display()),
                                        false,
                                    ));
                                }
                                Err(e) => self.status_toast = Some((e, true)),
                            }
                        }
                    }
                }
            });
        });

        ui.add_space(10.0);

        if let Some(bin) = self.selected_binary().cloned() {
            card_frame().show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Binary: {}  ({} / {})   |   Build ID: {}   |   BSS: {}",
                        bin.path,
                        bin.format_type,
                        bin.arch,
                        if bin.build_id.is_empty() { "N/A" } else { &bin.build_id },
                        fmt_bytes(bin.bss_size as u64)
                    ))
                    .color(TEXT_SECONDARY),
                );
                if let Some(ref npdm) = self.scan_result.as_ref().and_then(|s| s.npdm.as_ref()) {
                    ui.label(
                        RichText::new(format!(
                            "NPDM Title: {}   |   Title ID: {}   |   {}",
                            npdm.title_name,
                            npdm.title_id,
                            if npdm.is_64bit { "64-bit" } else { "32-bit" }
                        ))
                        .color(ACCENT_CYAN),
                    );
                }

                ui.add_space(12.0);
                egui::Grid::new("segment_grid")
                    .striped(true)
                    .spacing([24.0, 8.0])
                    .show(ui, |ui| {
                        for h in ["Segment", "File Offset", "Memory Offset", "Compressed", "Decompressed", "Flags"] {
                            ui.label(RichText::new(h).strong().color(ACCENT_CYAN));
                        }
                        ui.end_row();

                        for s in &bin.segments {
                            ui.label(&s.name);
                            ui.label(format!("0x{:X}", s.file_offset));
                            ui.label(format!("0x{:X}", s.memory_offset));
                            ui.label(fmt_bytes(s.compressed_size as u64));
                            ui.label(fmt_bytes(s.decompressed_size as u64));
                            let mut f_txt = if s.is_compressed { "LZ4" } else { "Raw" }.to_string();
                            if s.has_hash {
                                f_txt.push_str(" + SHA256");
                            }
                            ui.label(f_txt);
                            ui.end_row();
                        }
                    });
            });
        } else {
            card_frame().show(ui, |ui| {
                ui.label(
                    RichText::new("Load a Switch ExeFS folder or NSO/NRO/ELF file in Setup & Import to inspect its segments.")
                        .color(TEXT_MUTED),
                );
            });
        }
    }

    fn render_strings_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, "📋", "Strings & Symbols", "");
        ui.add(
            egui::TextEdit::singleline(&mut self.str_search)
                .hint_text("🔍 Search strings or symbols...")
                .desired_width(ui.available_width().min(420.0)),
        );
        ui.add_space(4.0);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.strings_tab, StringsTab::Strings, "Defined Strings");
            ui.selectable_value(&mut self.strings_tab, StringsTab::Symbols, "Symbols");
        });
        ui.add_space(8.0);

        let q = self.str_search.trim().to_lowercase();
        card_frame().show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("strings_symbols_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(ref proj) = self.current_project {
                        match self.strings_tab {
                            StringsTab::Strings => {
                                egui::Grid::new("str_grid").striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                                    ui.label(RichText::new("Address").strong().color(ACCENT_CYAN));
                                    ui.label(RichText::new("Len").strong().color(ACCENT_CYAN));
                                    ui.label(RichText::new("Value").strong().color(ACCENT_CYAN));
                                    ui.end_row();
                                    let mut shown = 0;
                                    for s in &proj.strings {
                                        if !q.is_empty()
                                            && !s.value.to_lowercase().contains(&q)
                                            && !s.address.to_lowercase().contains(&q)
                                        {
                                            continue;
                                        }
                                        ui.label(RichText::new(&s.address).monospace().color(TEXT_MUTED));
                                        ui.label(s.length.to_string());
                                        ui.label(RichText::new(&s.value).monospace());
                                        ui.end_row();
                                        shown += 1;
                                        if shown >= 1500 {
                                            break;
                                        }
                                    }
                                });
                            }
                            StringsTab::Symbols => {
                                egui::Grid::new("sym_grid").striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                                    ui.label(RichText::new("Address").strong().color(ACCENT_CYAN));
                                    ui.label(RichText::new("Name").strong().color(ACCENT_CYAN));
                                    ui.label(RichText::new("Type").strong().color(ACCENT_CYAN));
                                    ui.label(RichText::new("Source").strong().color(ACCENT_CYAN));
                                    ui.end_row();
                                    let mut shown = 0;
                                    for sym in &proj.symbols {
                                        if !q.is_empty()
                                            && !sym.name.to_lowercase().contains(&q)
                                            && !sym.address.to_lowercase().contains(&q)
                                        {
                                            continue;
                                        }
                                        ui.label(RichText::new(&sym.address).monospace().color(TEXT_MUTED));
                                        ui.label(RichText::new(&sym.name).monospace());
                                        ui.label(&sym.sym_type);
                                        ui.label(&sym.source);
                                        ui.end_row();
                                        shown += 1;
                                        if shown >= 1500 {
                                            break;
                                        }
                                    }
                                });
                            }
                        }
                    } else {
                        ui.label(RichText::new("Open or decompile a project to browse strings and symbols.").color(TEXT_MUTED));
                    }
                });
        });
    }

    fn render_pipeline_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "⚡", "Ghidra Pipeline", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(self.pipeline_running, egui::Button::new("Cancel Run"))
                    .clicked()
                {
                    self.cancel_flag.store(true, Ordering::Relaxed);
                    self.pipeline_stage = "Cancelling Ghidra Headless...".to_string();
                }
            });
        });
        ui.add_space(6.0);
        ui.label(RichText::new(&self.pipeline_stage).color(TEXT_SECONDARY));
        ui.add_space(6.0);
        ui.add(
            egui::ProgressBar::new(self.pipeline_progress)
                .show_percentage()
                .animate(self.pipeline_running),
        );
        ui.add_space(10.0);

        code_frame().show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("pipeline_log_scroll")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if self.pipeline_logs.is_empty() {
                        ui.label(
                            RichText::new("Ghidra analyzeHeadless output will stream here in real time...")
                                .monospace()
                                .color(TEXT_MUTED),
                        );
                    } else {
                        for line in &self.pipeline_logs {
                            ui.label(
                                RichText::new(line)
                                    .font(FontId::monospace(11.5))
                                    .color(Color32::from_rgb(0xCB, 0xD5, 0xE1)),
                            );
                        }
                    }
                });
        });
    }

    fn render_settings_page(&mut self, ui: &mut egui::Ui) {
        page_header(ui, "⚙", "Settings", "Ghidra, your keys, your games folder and how much to decompile.");
        ui.add_space(12.0);

        // the path fields shrink to leave room for their Browse buttons on small windows
        let fw = (ui.available_width() - 360.0 - 140.0).clamp(160.0, 360.0);
        card_frame().show(ui, |ui| {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([20.0, 12.0])
                .show(ui, |ui| {
                    ui.label("Ghidra Install Directory:");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.settings.ghidra_dir).desired_width(fw));
                        if ui.button("Browse...").clicked() {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                self.settings.ghidra_dir = d.to_string_lossy().into_owned();
                            }
                        }
                        if ui.button("Auto-Detect").clicked() {
                            let found = detect_ghidra_installations();
                            if let Some(first) = found.into_iter().next() {
                                self.settings.ghidra_dir = first.clone();
                                self.status_toast = Some((format!("Detected Ghidra at {}", first), false));
                            } else {
                                self.status_toast = Some(("Could not auto-detect Ghidra.".to_string(), true));
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("Projects Workspace Folder:");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.settings.projects_dir).desired_width(fw));
                        if ui.button("Browse...").clicked() {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                self.settings.projects_dir = d.to_string_lossy().into_owned();
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("Switch Keys (prod.keys):");
                    ui.horizontal(|ui| {
                        let found = crate::nx_container::find_keys(&self.settings.keys_path);
                        let hint = found
                            .as_ref()
                            .map(|p| format!("auto: {}", p.display()))
                            .unwrap_or_else(|| "not found: needed for .xci / .nsp".to_string());
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.keys_path)
                                .hint_text(hint)
                                .desired_width(fw),
                        );
                        if ui.button("Browse...").clicked() {
                            if let Some(f) = rfd::FileDialog::new()
                                .set_title("Select prod.keys")
                                .add_filter("Keys", &["keys", "txt"])
                                .pick_file()
                            {
                                self.settings.keys_path = f.to_string_lossy().into_owned();
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("Max Functions to Decompile (0 = All):");
                    ui.add(egui::DragValue::new(&mut self.settings.max_decompile_functions).range(0..=100000));
                    ui.end_row();

                    ui.label("Decompiler Timeout per Function (sec):");
                    ui.add(egui::DragValue::new(&mut self.settings.decompile_timeout_sec).range(5..=300));
                    ui.end_row();

                    ui.label("Ghidra Java Max Heap (MAXMEM):");
                    egui::ComboBox::from_id_salt("java_mem_combo")
                        .selected_text(&self.settings.java_max_memory)
                        .show_ui(ui, |ui| {
                            for opt in ["2G", "4G", "8G", "12G", "16G"] {
                                ui.selectable_value(&mut self.settings.java_max_memory, opt.to_string(), opt);
                            }
                        });
                    ui.end_row();

                    ui.label("Switch Virtual Base Address:");
                    ui.add(egui::TextEdit::singleline(&mut self.settings.switch_base_address).desired_width(180.0));
                    ui.end_row();

                    ui.label("");
                    ui.checkbox(&mut self.settings.export_disassembly, "Export AArch64 disassembly alongside C code");
                    ui.end_row();

                    ui.label("");
                    ui.checkbox(&mut self.settings.export_recomp_scaffold, "Generate CMake / C recompilation starter scaffold");
                    ui.end_row();
                });

            ui.add_space(16.0);
            let save = egui::Button::new(RichText::new("Save Settings").strong().color(Color32::WHITE))
                .fill(ACCENT_RED)
                .corner_radius(CornerRadius::same(9))
                .min_size(Vec2::new(140.0, 36.0));
            if ui.add(save).clicked() {
                match self.settings.save() {
                    Ok(()) => self.status_toast = Some(("Settings saved.".to_string(), false)),
                    Err(e) => self.status_toast = Some((format!("Save failed: {}", e), true)),
                }
            }
        });
    }
}

impl SwitchStudioApp {
    /// SWITCHSTUDIO_SHOT=<file.ppm>: picture of the window after a few frames, then quit
    /// (SWITCHSTUDIO_PAGE=build|decompiler|settings picks the page; SWITCHSTUDIO_FUNC=<name> opens a function;
    /// SWITCHSTUDIO_PLAY=1 presses the game's Play button, prints the studio's messages, and takes the picture once
    /// everything it started is done, the game included: it waits for the game to quit)
    fn self_shot(&mut self, ctx: &egui::Context) {
        let Ok(out) = std::env::var("SWITCHSTUDIO_SHOT") else { return };
        self.shot_frames += 1;
        if self.shot_frames == 2 {
            match std::env::var("SWITCHSTUDIO_PAGE").as_deref() {
                Ok("build") => self.page = Page::Build,
                Ok("romfs") => self.page = Page::Romfs,
                Ok("decompiler") => self.page = Page::Decompiler,
                Ok("settings") => self.page = Page::Settings,
                Ok("inspector") => self.page = Page::Inspector,
                Ok("strings") => self.page = Page::StringsSymbols,
                Ok("pipeline") => self.page = Page::Pipeline,
                Ok("native") => self.page = Page::Native,
                Ok("modules") => self.page = Page::Setup,
                _ => {}
            }
            if let Ok(q) = std::env::var("SWITCHSTUDIO_GAME") {
                let q = q.to_lowercase();
                if let Some(k) = self.library.iter().find(|g| g.name.to_lowercase().contains(&q)).map(|g| g.key()) {
                    let page = self.page;
                    self.select_game(k);
                    self.page = page;
                }
            }
            if let Ok(f) = std::env::var("SWITCHSTUDIO_FUNC") {
                self.open_function_by_name(&f);
            }
            if std::env::var_os("SWITCHSTUDIO_PLAY").is_some() {
                self.press_play();
            }
        }
        let playing = std::env::var_os("SWITCHSTUDIO_PLAY").is_some();
        if playing {
            if let Some((m, err)) = &self.status_toast {
                if self.shot_said.as_deref() != Some(m.as_str()) {
                    eprintln!("{}{m}", if *err { "error: " } else { "" });
                    self.shot_said = Some(m.clone());
                }
            }
        }
        let done = !playing || (self.shot_frames > 30 && !self.busy() && !self.play_after_romfs && self.play_after.is_none());
        if self.shot_frames >= 30 && done && !self.shot_taken {
            self.shot_taken = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        ctx.request_repaint();
        let shots: Vec<std::sync::Arc<egui::ColorImage>> = ctx.input(|i| {
            i.raw.events.iter().filter_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }).collect()
        });
        if let Some(img) = shots.first() {
            let mut b = format!("P6\n{} {}\n255\n", img.size[0], img.size[1]).into_bytes();
            for p in &img.pixels {
                b.extend_from_slice(&[p.r(), p.g(), p.b()]);
            }
            let _ = std::fs::write(&out, b);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for SwitchStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_pipeline(ctx);
        self.poll_build(ctx);
        self.native_tick(ctx);
        self.romfs.tick(ctx);
        if let Some(ok) = self.romfs.outcome.take() {
            self.card_state = None;
            if std::mem::take(&mut self.play_after_romfs) {
                if ok {
                    self.make_playable_and_play();
                } else {
                    self.status_toast = Some(("Couldn't extract the game's RomFS, so it can't be built and played yet: see the Files tab.".into(), true));
                }
            }
        }
        self.self_shot(ctx);

        // Native Drag-and-Drop anywhere on the window
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if let Some(first) = dropped.into_iter().next() {
            if self.page==Page::Romfs || first.extension().is_some_and(|e|e.eq_ignore_ascii_case("romfs")) || first.file_name().is_some_and(|n|n.eq_ignore_ascii_case("romfs.bin")){
                self.page=Page::Romfs;
                self.romfs.open(first);
            }else{
                self.import_path(first);
            }
        }

        // soft Joy-Con glows behind everything
        {
            let r = ctx.screen_rect();
            let p = ctx.layer_painter(egui::LayerId::background());
            p.rect_filled(r, CornerRadius::ZERO, BG_ROOT);
            for (k, c) in [(0.0f32, ACCENT_CYAN), (1.0, ACCENT_RED)] {
                let center = if k == 0.0 { r.left_top() + Vec2::new(r.width() * 0.35, 0.0) } else { r.right_bottom() };
                for i in 0..14 {
                    let rad = 520.0 - i as f32 * 34.0;
                    p.circle_filled(center, rad, c.gamma_multiply(0.006 + i as f32 * 0.0011));
                }
            }
        }
        self.render_library_sidebar(ctx);

        // Optional status toast bar at bottom
        if let Some((msg, is_err)) = self.status_toast.clone() {
            egui::TopBottomPanel::bottom("toast_bar")
                .frame(
                    Frame::new()
                        .fill(if is_err {
                            Color32::from_rgb(0x38, 0x14, 0x22)
                        } else {
                            Color32::from_rgb(0x10, 0x26, 0x1E)
                        })
                        .inner_margin(Margin::symmetric(16, 7)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&msg)
                                .strong()
                                .color(if is_err { ACCENT_RED } else { ACCENT_GREEN }),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                self.status_toast = None;
                            }
                        });
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(Margin::same(26)))
            .show(ctx, |ui| {
              if self.page == Page::Settings {
                ScrollArea::vertical().id_salt("settings_page").auto_shrink([false, false]).show(ui, |ui| self.render_settings_page(ui));
                return;
              }
              self.render_game_card(ui);
              ui.add_space(14.0);
              self.render_tabs(ui);
              match self.page {
                // these pages are taller than small windows: they scroll
                Page::Setup => { ScrollArea::vertical().id_salt("setup_page").auto_shrink([false, false]).show(ui, |ui| self.render_setup_page(ui)); }
                Page::Decompiler => self.render_decompiler_page(ui),
                Page::Inspector => self.render_inspector_page(ui),
                Page::StringsSymbols => self.render_strings_page(ui),
                Page::Pipeline => self.render_pipeline_page(ui),
                Page::Romfs => {ScrollArea::vertical().id_salt("romfs").auto_shrink([false,false]).show(ui,|ui|{
                    self.romfs.draw(ui);
                    if ui.link("Go to Native Play").clicked(){self.page=Page::Native;}
                });}
                Page::Native => { ScrollArea::vertical().id_salt("native").auto_shrink([false,false]).show(ui, |ui| self.native_page(ui)); }
                Page::Build => self.render_build_page(ui),
                Page::Settings => {}
              }
            });
    }
}
