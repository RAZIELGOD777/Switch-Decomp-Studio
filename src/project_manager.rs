use crate::nso_parser::{NpdmInfo, SwitchBinaryInfo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FunctionEntry {
    pub name: String,
    pub address: String,
    pub size: u64,
    pub signature: String,
    pub calling_convention: String,
    pub is_thunk: bool,
    pub is_external: bool,
    pub callers: u32,
    pub callees: u32,
    pub decompiled: bool,
    pub c_file: String,
    pub asm_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StringEntry {
    pub address: String,
    pub length: u64,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SymbolEntry {
    pub name: String,
    pub address: String,
    #[serde(rename = "type")]
    pub sym_type: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectManifest {
    pub name: String,
    pub source_binary: String,
    pub elf_path: String,
    pub ghidra_project_file: String,
    pub created_at: u64,
    pub binary_summary: Option<SwitchBinaryInfo>,
    pub npdm_summary: Option<NpdmInfo>,
}

#[derive(Debug, Clone)]
pub struct LoadedProject {
    pub project_dir: PathBuf,
    pub name: String,
    pub ghidra_project_file: String,
    pub functions: Vec<FunctionEntry>,
    pub strings: Vec<StringEntry>,
    pub symbols: Vec<SymbolEntry>,
    pub notes: HashMap<String, String>,
}

impl LoadedProject {
    pub fn export_dir(&self) -> PathBuf {
        self.project_dir.join("export")
    }

    pub fn read_decompiled_c(&self, func: &FunctionEntry) -> String {
        if func.c_file.is_empty() {
            return format!(
                "/* Function {} ({}) was not decompiled in this pass.\n * Increase 'Max Functions' in Settings or open the project in Ghidra GUI.\n */",
                func.name, func.address
            );
        }
        let p = self.export_dir().join("decompiled").join(&func.c_file);
        fs::read_to_string(&p)
            .unwrap_or_else(|_| format!("/* Decompiled file not found: {} */", p.display()))
    }

    pub fn read_disasm(&self, func: &FunctionEntry) -> String {
        if func.asm_file.is_empty() {
            return format!("; Disassembly not exported for {} @ {}", func.name, func.address);
        }
        let p = self.export_dir().join("disasm").join(&func.asm_file);
        fs::read_to_string(&p)
            .unwrap_or_else(|_| format!("; Disassembly file not found: {}", p.display()))
    }

    pub fn save_notes(&self) -> Result<(), String> {
        let path = self.project_dir.join("notes.json");
        let json = serde_json::to_string_pretty(&self.notes).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
    }
}

pub fn save_project_manifest(
    project_dir: &Path,
    name: &str,
    source_binary: &str,
    elf_path: &str,
    ghidra_project_file: &str,
    binary_summary: Option<SwitchBinaryInfo>,
    npdm_summary: Option<NpdmInfo>,
) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let manifest = ProjectManifest {
        name: name.to_string(),
        source_binary: source_binary.to_string(),
        elf_path: elf_path.to_string(),
        ghidra_project_file: ghidra_project_file.to_string(),
        created_at: ts,
        binary_summary,
        npdm_summary,
    };
    let path = project_dir.join("project.json");
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&path, json).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn load_project(project_dir: &Path) -> LoadedProject {
    let manifest: ProjectManifest = fs::read_to_string(project_dir.join("project.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let export_dir = project_dir.join("export");
    let functions: Vec<FunctionEntry> = fs::read_to_string(export_dir.join("functions.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let strings: Vec<StringEntry> = fs::read_to_string(export_dir.join("strings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let symbols: Vec<SymbolEntry> = fs::read_to_string(export_dir.join("symbols.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let notes: HashMap<String, String> = fs::read_to_string(project_dir.join("notes.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let name = if manifest.name.is_empty() {
        project_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "SwitchProject".to_string())
    } else {
        manifest.name
    };

    LoadedProject {
        project_dir: project_dir.to_path_buf(),
        name,
        ghidra_project_file: manifest.ghidra_project_file,
        functions,
        strings,
        symbols,
        notes,
    }
}
