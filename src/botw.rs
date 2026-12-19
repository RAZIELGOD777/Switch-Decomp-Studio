//! Local Breath of the Wild diagnostics. Derived from the supplied ZeldaRET
//! botw tree c34831ca, StarterPackMgr.cpp and data/uking_functions.csv.
//! Never use cross-revision symbol candidates as addresses for the compiler.
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
pub const TITLE: &str = "01007EF00011E000";
pub const BUILD: &str = "2094F152836683A3632C6153FD84AB8000000000";
const SYMBOLS: &str = include_str!("botw_symbols.tsv");
const REQUIRED: [&str; 4] = [
    "Bootup.pack",
    "Bootup_Graphics.pack",
    "Title.pack",
    "TitleBG.pack",
];

fn check_names(names: &[String]) -> io::Result<()> {
    let mut missing: Vec<_> = REQUIRED
        .iter()
        .copied()
        .filter(|n| !names.iter().any(|s| s == n))
        .collect();
    let languages = names
        .iter()
        .filter_map(|n| n.strip_prefix("Bootup_")?.strip_suffix(".pack"))
        .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()));
    if languages.count() == 0 {
        missing.push("Bootup_<language>.pack");
    }
    if !missing.is_empty() {
        return Err(io::Error::other(format!(
            "Breath of the Wild needs a complete Switch RomFS. Missing or empty in Pack/ — {}",
            missing.join(", ")
        )));
    }
    Ok(())
}
pub fn check_folder(root: &Path) -> io::Result<()> {
    let pack = root.join("Pack");
    let mut names = Vec::new();
    if pack.is_dir() {
        for entry in fs::read_dir(&pack)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("Bootup") || name.starts_with("Title")) {
                continue;
            }
            if entry.metadata()?.is_file() && entry.metadata()?.len() >= 20 {
                names.push(name);
            }
        }
    }
    check_names(&names)?;
    for name in REQUIRED {
        let mut h = [0; 8];
        fs::File::open(pack.join(name))?.read_exact(&mut h)?;
        if &h[..4] == b"SARC" && h[6..8] == [0xfe, 0xff] {
            return Err(io::Error::other(format!(
                "Pack/{name} is big-endian. Use the Switch release's assets."
            )));
        }
        if !((&h[..4] == b"SARC" && h[6..8] == [0xff, 0xfe]) || &h[..4] == b"Yaz0") {
            return Err(io::Error::other(format!(
                "Invalid Switch pack header in Pack/{name}."
            )));
        }
    }
    Ok(())
}
pub fn check_image(path: &Path) -> io::Result<()> {
    let img = crate::romfs::Image::open(path, &Default::default())?;
    let names = img.pack_names();
    check_names(&names)
}
pub fn show(ui: &mut egui::Ui, matching: bool, query: &mut String) {
    ui.small("Switch RomFS required • Pack/Bootup.pack, graphics, language and title packs");
    if !matching {
        return;
    }
    ui.collapsing("ZeldaRET function lookup",|ui|{
        ui.label("Candidate names for this build. Addresses are offsets from main. No runtime patches are applied.");
        ui.add(egui::TextEdit::singleline(query).hint_text("Search a function, pack name or main offset").desired_width(480.));
        let q=query.trim().to_ascii_lowercase();
        let hits:Vec<_>=SYMBOLS.lines().skip(1).filter(|line|if q.is_empty(){line.contains("Pack/")}else{line.to_ascii_lowercase().contains(&q)}).collect();
        ui.small(if q.is_empty(){"Showing startup functions. Search to see other candidates.".into()}else{format!("{} matches · showing up to 50",hits.len())});
        egui::ScrollArea::vertical().max_height(210.).id_salt("botw_search").show(ui,|ui|{
            for line in hits.iter().take(50){
                let mut columns=line.split('\t');
                if let (Some(offset),Some(size),Some(name),Some(evidence))=(columns.next(),columns.next(),columns.next(),columns.next()){
                    ui.monospace(format!("{offset}  {name}"));
                    ui.small(format!("{size} bytes · {evidence}"));
                }
            }
        });
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_packs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Pack");
        fs::create_dir(&dir).unwrap();
        let mut b = [0; 20];
        b[..4].copy_from_slice(b"SARC");
        b[6..8].copy_from_slice(&[255, 254]);
        for name in REQUIRED {
            fs::write(dir.join(name), b).unwrap();
        }
        assert!(check_folder(tmp.path()).is_err());
        fs::write(dir.join("Bootup_USen.pack"), b).unwrap();
        check_folder(tmp.path()).unwrap();
        b[6..8].reverse();
        fs::write(dir.join("Bootup.pack"), b).unwrap();
        assert!(check_folder(tmp.path()).is_err());
    }
    #[test]
    fn local_symbols() {
        assert_eq!(
            SYMBOLS
                .lines()
                .filter(|s| s.contains("StarterPackMgr::load"))
                .count(),
            4
        );
        assert!(SYMBOLS.contains("0xd5b758\t"));
    }
}
