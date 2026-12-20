//! Locate already extracted game assets. Never use patches, caches or save data.
use crate::native::Game;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn search(home: &Path, id: &str) -> Vec<PathBuf> {
    let mut results = Vec::new();
    if id.len() != 16 || !id.bytes().all(|c| c.is_ascii_hexdigit()) || id == "0000000000000000" {
        return results;
    }
    for location in [
        ".var/app/dev.eden_emu.eden/data/eden/dump",
        ".var/app/io.github.ryubing.Ryujinx/config/Ryujinx/dump",
        ".local/share/eden/dump",
        ".local/share/citron/dump",
        "/mnt/6TB/games/NINTENDO SWITCH/user/dump",
        ".local/share/yuzu/dump",
        ".config/Ryujinx/dump",
        ".var/app/org.yuzu_emu.yuzu/data/yuzu/dump",
        "Downloads",
        "Documents",
        "SwitchDecompProjects/Exports",
    ] {
        let root = home.join(location);
        if !root.is_dir() {
            continue;
        }
        for title in [id.to_ascii_uppercase(), id.to_ascii_lowercase()] {
            let base = root.join(title);
            for sub in ["romfs", "RomFS", "extract/romfs", "extract/RomFS"] {
                let p = base.join(sub);
                if !p.is_dir() {
                    continue;
                }
                let Ok(dir) = crate::plat::real(&p) else { continue };
                if results.contains(&dir)
                    || dir.components().any(|c| {
                        matches!(
                            c.as_os_str().to_str(),
                            Some("mods" | "load" | "cache" | "saves" | "save")
                        )
                    })
                {
                    continue;
                }
                if fs::read_dir(&dir).is_ok_and(|it| {
                    it.flatten().any(|e| {
                        !e.file_name().as_encoded_bytes().starts_with(b".")
                            && e.file_type().is_ok_and(|t| t.is_dir() || t.is_file())
                    })
                }) {
                    results.push(dir);
                }
            }
        }
    }
    results
}

impl Game {
    pub fn exports(&self) -> Result<Vec<PathBuf>, String> {
        let info = crate::nso_parser::parse_npdm(&self.input.join("main.npdm"))?;
        let home = dirs_next::home_dir().ok_or("No home folder found.")?;
        let mut list = search(&home, &info.title_id);
        let profile = self.profile();
        list.retain(|path| profile.check_data(path).is_ok());
        if list.is_empty() {
            return Err(format!("No extracted RomFS found for {}. Choose Attach RomFS & build if the files are elsewhere.",info.title_id));
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_exported_data() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let id = "0100ABCD1234EF00";
        let base = home.join(".var/app/dev.eden_emu.eden/data/eden");
        for folder in ["load", "mods", "cache", "saves", "dump"] {
            let p = base.join(folder).join(id).join("romfs");
            fs::create_dir_all(&p).unwrap();
            if folder != "dump" {
                fs::write(p.join("data"), b"patch").unwrap();
            }
        }
        assert!(search(home, id).is_empty());
        let a = base.join("dump").join(id).join("romfs");
        fs::write(a.join("data"), b"game").unwrap();
        assert_eq!(search(home, &id.to_lowercase()), [a]);
        assert!(search(home, "0100ABCD1234EF01").is_empty());
        let b = home.join("Downloads").join(id).join("RomFS");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("data"), b"alt").unwrap();
        assert_eq!(search(home, id).len(), 2);
    }
}
