#![cfg_attr(windows, windows_subsystem = "windows")]
mod plat;
mod lego_city;
mod botw;
mod exports;
mod romfs;
mod meta;
mod supertreasure;
mod native_check;
mod native;
mod target;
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
    plat::attach_console();
    let args: Vec<String> = std::env::args().collect();
    let action=args.get(1).map(String::as_str).unwrap_or_default();
    if action=="--romfs-extractor"{
        return ui::romfs_ui::standalone(args.get(2).map(std::path::PathBuf::from));
    }
    if matches!(action,"--romfs-info"|"--romfs-extract"){
        let run=||->std::io::Result<()>{
            use std::path::Path;
            let progress=romfs::Progress::default();
            let file=args.get(2).ok_or_else(||std::io::Error::other("Specify a plain RomFS image or a homebrew NRO."))?;
            let image=romfs::Image::open(Path::new(file),&progress)?;
            println!("{} · {} files · {} folders · {} bytes",image.kind,image.files,image.dirs(),image.bytes);
            if action=="--romfs-extract"{
                let dest=args.get(3).ok_or_else(||std::io::Error::other("Specify a new destination directory."))?;
                image.extract(Path::new(dest),&progress)?;
                println!("Extracted to {dest}");
            }else{
                for p in image.sample(){println!("{}",p.display());}
            }
            Ok(())
        };
        if let Err(e)=run(){eprintln!("{e}");std::process::exit(1);}
        return Ok(())
    }
    if matches!(action,"--native-build"|"--native-play"|"--native-path"|"--lego-check"|"--native-check"|"--native-find-data"|
                "--treasure-setup"|"--treasure-build"|"--treasure-play"){
        let run=||->Result<(),String>{
            use std::path::Path;
            let projects=std::path::PathBuf::from(StudioSettings::load().projects_dir);
            let treasure=supertreasure::Treasure::new(&projects);
            let mut job=if matches!(action,"--treasure-setup"|"--treasure-play"){
                treasure.launch(action=="--treasure-play")
            }else{
                let arg=args.get(2).ok_or("Specify a game folder or NRO")?;
                let g=native::Game::new(Path::new(arg),&projects)?;
                let data=args.get(3).filter(|s|s.as_str()!="--optimize").map(Path::new);
                if action=="--treasure-build"{
                    treasure.build(&g,data)
                }else{
                    println!("{}",g.out.display());
                    if action=="--lego-check"{println!("{}",lego_city::verify(&g)?);return Ok(())}
                    if action=="--native-path"{return Ok(())}
                    if action=="--native-find-data"{
                        for path in g.exports()? {println!("{}",path.display());}
                        return Ok(())
                    }
                    if action=="--native-check"{
                        println!("{}",g.profile().summary);
                        println!("{}",g.check_files().map_err(|e|e.to_string())?);
                        return Ok(())
                    }
                    if action=="--native-play"{
                        let renderer=args.iter().skip(3).find_map(|s|s.strip_prefix("--renderer="))
                            .map(native::Renderer::parse).transpose()?.unwrap_or_default();
                        g.play_with(native::Launch{renderer,..Default::default()})
                    }else{g.compile(data,args.iter().any(|s|s=="--optimize"))}
                }
            }.map_err(|e|e.to_string())?;
            println!("Log: {}",job.log.display());
            loop{
                if let Some(msg)=job.poll().map_err(|e|e.to_string())?{println!("{msg}");return Ok(())}
                std::thread::sleep(std::time::Duration::from_millis(350));
            }
        };
        if let Err(e)=run(){eprintln!("{e}");std::process::exit(1)}
        return Ok(())
    }
    if args.iter().any(|a| a == "--smoke-test") {
        let settings = StudioSettings::load();
        println!("SWITCH_STUDIO_RUST_OK ghidra={}", settings.ghidra_dir);
        return Ok(());
    }

    // --build[-c|-cpp|-rust] <project folder> [windows]: compile the project export (the Build button, without the window)
    let target = match action {
        "--build" | "--build-c" | "--ghidra-c" => Some(target::Target::C),
        "--build-cpp" | "--ghidra-cpp" => Some(target::Target::Cpp),
        "--build-rust" | "--ghidra-rust" => Some(target::Target::Rust),
        _ => None,
    };
    if let Some(target) = target {
        let Some(input) = args.get(2).map(std::path::PathBuf::from) else {
            eprintln!("Specify an executable for Ghidra or an exported project for rebuild.");
            std::process::exit(2);
        };
        let dir = if action.starts_with("--ghidra-") {
            let root = args.get(3).cloned().unwrap_or_else(|| StudioSettings::load().projects_dir);
            target.check().and_then(|_| ghidra_bridge::import_cli(&input, std::path::Path::new(&root)))
                .unwrap_or_else(|e| {eprintln!("{e}"); std::process::exit(1)})
        } else { input };
        // a trailing "windows" builds with MinGW instead of for this PC
        let plat = if args.iter().skip(2).any(|a| a.eq_ignore_ascii_case("windows")) { target::Platform::Windows } else { target::Platform::Linux };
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
        match builder::build_on(&dir, target, plat, &tx, Default::default()) {
            Ok(r) => {
                println!("{} of {} functions compile; {} failed; {:.0} s", r.ok, r.total, r.failed.len(), r.seconds);
                for f in r.failed.iter().take(15) {
                    println!("  FAIL {}: {}", f.name, f.error);
                }
                if r.ok > 0 { println!("Library {}", dir.join(target.folder_on(plat)).join("libgame.a").display()); }
                std::process::exit(if r.ok > 0 && r.failed.is_empty() { 0 } else { 1 })
            }
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1)
            }
        }
    }

    // --extract <game.xci|nsp> [out dir]: unpack the game's ExeFS without the window
    if let Some(i) = args.iter().position(|a| a == "--meta") {
        // the game's own title, publisher, version and icon, from the dump's control data
        let settings = StudioSettings::load();
        let res = nx_container::find_keys(&settings.keys_path)
            .ok_or_else(|| "prod.keys not found (set it in Settings)".to_string())
            .and_then(|k| nx_container::Keys::load(&k))
            .and_then(|k| meta::read(std::path::Path::new(args.get(i + 1).map(String::as_str).unwrap_or_default()), &k));
        match res {
            Ok(m) => {
                println!("{}\t{}\t{}\t{}", m.title, m.publisher, m.version, m.icon.map(|p| p.display().to_string()).unwrap_or_else(|| "no icon".into()));
                std::process::exit(0)
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--romfs") {
        // the game's RomFS (its data), decrypted from an .xci / .nsp with the user's keys
        let dump = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_default());
        let p = romfs::Progress::default();
        let res = romfs::Image::open(&dump, &p).and_then(|img| {
            println!("{}: {} files, {} dirs, {} MB", img.kind, img.files, img.dirs(), img.bytes >> 20);
            for s in img.sample() {
                println!("  {}", s.display());
            }
            match args.get(i + 2) {
                Some(out) => img.extract(std::path::Path::new(out), &p).map(|_| println!("extracted to {}", out)),
                None => Ok(()),
            }
        });
        if let Err(e) = res {
            eprintln!("{}", e);
            std::process::exit(1)
        }
        std::process::exit(0)
    }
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
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Switch Decomp Studio",
        options,
        Box::new(|cc| Ok(Box::new(SwitchStudioApp::new(cc)))),
    )
}
