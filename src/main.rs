mod builder;
mod config;
mod ghidra_bridge;
mod nso_parser;
mod nx_container;
mod project_manager;
mod syntax;
mod ui;

use crate::config::StudioSettings;
use crate::ui::SwitchStudioApp;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--smoke-test") {
        let settings = StudioSettings::load();
        println!("SWITCH_STUDIO_RUST_OK ghidra={}", settings.ghidra_dir);
        return Ok(());
    }

    // --build <project folder>: compile the project's decompiled C (the Build button, without the window)
    if let Some(i) = args.iter().position(|a| a == "--build") {
        let dir = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for ev in rx {
                match ev {
                    builder::BuildEvent::Log(m) => println!("{}", m),
                    builder::BuildEvent::Progress(a, b) if a == b || a % 500 == 0 => println!("  {}/{}", a, b),
                    _ => {}
                }
            }
        });
        match builder::build(&dir, &tx, Default::default()) {
            Ok(r) => {
                println!("{} of {} functions compile; {} failed; {:.0} s", r.ok, r.total, r.failed.len(), r.seconds);
                for f in r.failed.iter().take(15) {
                    println!("  FAIL {}: {}", f.name, f.error);
                }
                std::process::exit(0)
            }
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1)
            }
        }
    }

    // --extract <game.xci|nsp> [out dir]: unpack the game's ExeFS without the window
    if let Some(i) = args.iter().position(|a| a == "--extract") {
        let settings = StudioSettings::load();
        let dump = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
        let out = args.get(i + 2).map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(&settings.projects_dir).join("_extracted"));
        let res = nx_container::find_keys(&settings.keys_path)
            .ok_or_else(|| "prod.keys not found (set it in Settings)".to_string())
            .and_then(|k| nx_container::Keys::load(&k))
            .and_then(|k| nx_container::extract_exefs(&dump, &k, &out));
        match res {
            Ok(x) => {
                println!("title {} -> {}", x.title_id, x.exefs_dir.display());
                println!("files: {}", x.files.join(" "));
                let scan = nso_parser::scan_exefs_folder(x.exefs_dir.parent().unwrap_or(&x.exefs_dir));
                println!("studio sees {} executable(s){}{}", scan.binaries.len(),
                    scan.npdm.as_ref().map(|n| format!(", title {} [{}]", n.title_name, n.title_id)).unwrap_or_default(),
                    if scan.errors.is_empty() { String::new() } else { format!(", errors: {}", scan.errors.join("; ")) });
                std::process::exit(0)
            }
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1)
            }
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Switch Decomp Studio (Rust)")
            .with_app_id("switch-decomp-studio")
            .with_inner_size([1380.0, 860.0])
            .with_min_inner_size([1080.0, 700.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Switch Decomp Studio",
        options,
        Box::new(|cc| Ok(Box::new(SwitchStudioApp::new(cc)))),
    )
}
