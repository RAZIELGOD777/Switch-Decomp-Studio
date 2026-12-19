//! LEGO City Undercover EU 1.0.3. Reference ZIP commit 03ca32ec,
//! data/lcuswitch_functions.csv, with names demangled and 0x7100000000 subtracted.
use crate::native::Game;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};
const HASHES: [&str; 2] = [
    "cf65ba2016505d83b9a0622704521651566b87510e60ebe0d4413546f2ea59c1",
    "e9cdda9d68e30ce797c6cdf32a71ef8fe1eab269e4280a21cd5acd27611d70c8",
];
fn table() -> PathBuf {
    crate::native::tools().join("lego_city.tsv")
}
fn matches(ex: &Path) -> io::Result<bool> {
    if !ex.is_dir() {
        return Ok(false);
    }
    let mut digest = Sha256::new();
    io::copy(&mut fs::File::open(ex.join("main"))?, &mut digest)?;
    Ok(HASHES.contains(&hex::encode(digest.finalize()).as_str()))
}
pub fn compiler(cmd: &mut Command, ex: &Path, script: PathBuf) -> io::Result<()> {
    if matches(ex)? {
        cmd.arg("-c")
            .arg(include_str!("lego_city.py"))
            .arg(script)
            .arg(table());
    } else {
        cmd.arg(script);
    }
    Ok(())
}
pub fn verify(g: &Game) -> Result<String, String> {
    if !matches(&g.input).map_err(|e| e.to_string())? {
        return Err("This executable does not match LEGO City Undercover EU 1.0.3. The reference map will stay disabled.".into());
    }
    let state = g.check_files().unwrap_or_else(|e| e.to_string());
    Ok(format!("LEGO City Undercover EU 1.0.3 verified. {state}"))
}
#[derive(Default)]
pub struct Panel {
    query: String,
    results: Vec<String>,
    message: String,
}
impl Panel {
    pub fn show(&mut self, ui: &mut egui::Ui, root: &Path, selected: &mut Option<PathBuf>) {
        ui.collapsing("LEGO City Undercover  ·  EU 1.0.3",|ui|{
            ui.label("Choose an extracted game folder containing exefs and romfs. Studio checks main before using the 68,622 reference entries.");
            if ui.button("Verify LEGO game folder…").clicked(){
                if let Some(path)=rfd::FileDialog::new().pick_folder(){
                    match Game::new(&path,root).and_then(|g|verify(&g)){
                        Ok(msg)=>{self.message=msg;*selected=Some(path);}
                        Err(e)=>self.message=e,
                    }
                }
            }
            if !self.message.is_empty(){ui.label(&self.message);}
            ui.horizontal_wrapped(|ui|{
                let field=ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Function name or main offset"));
                if ui.button("Search reference").clicked() || (field.lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter))){
                    self.results.clear();
                    let q=self.query.trim().to_ascii_lowercase();
                    match fs::read_to_string(table()){
                        Ok(s)=>{self.results=s.lines().filter(|s|!q.is_empty()&&s.to_ascii_lowercase().contains(&q)).take(40).map(|s|s.replace('\t',"    ")).collect();
                             if self.results.is_empty(){self.results.push("No matches. Try CountdownTimer.".into());}}
                        Err(e)=>self.results.push(e.to_string()),
                    }
                }
            });
            if !self.results.is_empty(){
                ui.small("EU 1.0.3 only  ·  main offset, size in bytes and name  ·  up to 40 results");
                egui::ScrollArea::vertical().max_height(160.).id_salt("lego_ref").show(ui,|ui|{for line in &self.results{ui.monospace(line);}});
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn other_games_keep_the_standard_compiler() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("main"), b"NSO0").unwrap();
        let mut cmd = Command::new("python3");
        compiler(&mut cmd, tmp.path(), "switchrecomp.py".into()).unwrap();
        assert!(cmd.get_args().eq(["switchrecomp.py"]));
    }
}
