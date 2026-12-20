//! Build: compile the decompiled C of a project, one function per file, so you can see how much of the
//! game's code is valid C and fix what is not.
//!
//! Ghidra's C uses its own types (undefined8, CONCAT44 …), the game's globals (DAT_…) and other functions
//! without declaring them. The build writes `build/include/ghidra.h` (the types and helpers) and
//! `build/include/game.h` (the program's data types when they compile, its globals with the types Ghidra
//! gave them, and a prototype for every function), then compiles each function with the system's C
//! compiler. Results: `build/report.txt`, `build/report.json`, `build/errors/<function>.txt` and the
//! compiled functions in `build/libgame.a`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

pub enum BuildEvent {
    Log(String),
    Progress(usize, usize),
    Finished(Result<BuildReport, String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BuildFailure {
    pub name: String,
    pub c_file: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BuildReport {
    pub compiler: String,
    pub total: usize,
    pub ok: usize,
    pub failed: Vec<BuildFailure>,
    pub not_decompiled: usize,
    pub with_types: bool,
    pub library: String,
    pub seconds: f32,
}

impl BuildReport {
    pub fn load_on(project_dir: &Path, target:crate::target::Target, plat: crate::target::Platform) -> Option<BuildReport> {
        serde_json::from_str(&fs::read_to_string(project_dir.join(target.folder_on(plat)).join("report.json")).ok()?).ok()
    }
}

#[derive(Deserialize)]
struct Func {
    name: String,
    #[serde(default)]
    decompiled: bool,
    #[serde(default)]
    c_file: String,
    #[serde(default)]
    decomp_sig: String,
    #[serde(default)]
    signature: String,
}

#[derive(Deserialize)]
struct Global {
    name: String,
    #[serde(rename = "type")]
    gtype: String,
}

pub fn find_compiler() -> Option<String> {
    for cc in ["gcc", "clang", "cc"] {
        if Command::new(cc).arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
            return Some(cc.to_string());
        }
    }
    None
}

fn utype(n: u32) -> &'static str {
    match n {
        1 => "uint8_t",
        2 => "uint16_t",
        3 | 4 => "uint32_t",
        _ => "uint64_t",
    }
}
fn stype(n: u32) -> &'static str {
    match n {
        1 => "int8_t",
        2 => "int16_t",
        3 | 4 => "int32_t",
        _ => "int64_t",
    }
}

/// Ghidra's decompiler types and helper operations, for compiling its AArch64 C on a 64-bit PC.
pub fn ghidra_h() -> String {
    let mut l: Vec<String> = vec![
        "/* Ghidra's decompiler types and helper operations (Switch Decomp Studio). */".into(),
        "#pragma once".into(),
        "#include <stdint.h>".into(),
        "#include <stddef.h>".into(),
        "#include <stdbool.h>".into(),
        "#include <string.h>".into(),
        "typedef uint8_t undefined; typedef uint8_t undefined1; typedef uint16_t undefined2;".into(),
        "typedef uint32_t undefined3; typedef uint32_t undefined4; typedef uint64_t undefined5;".into(),
        "typedef uint64_t undefined6; typedef uint64_t undefined7; typedef uint64_t undefined8;".into(),
        "typedef struct { uint64_t lo, hi; } undefined16;".into(),
        "typedef uint8_t byte; typedef int8_t sbyte; typedef uint16_t word; typedef uint32_t dword;".into(),
        "typedef uint64_t qword; typedef unsigned int uint; typedef uint16_t ushort; typedef uint8_t uchar;".into(),
        // AArch64's long is 64-bit; on Windows (LLP64) it is 32-bit, so ulong must not be unsigned long there
        "#ifdef _WIN32\ntypedef unsigned long long ulong;\n#else\ntypedef unsigned long ulong;\n#endif\ntypedef long long longlong; typedef unsigned long long ulonglong;".into(),
        "typedef uint32_t uint3; typedef int32_t int3; typedef uint64_t uint5; typedef int64_t int5;".into(),
        "typedef uint64_t uint6; typedef int64_t int6; typedef uint64_t uint7; typedef int64_t int7;".into(),
        "typedef __int128 int16; typedef unsigned __int128 uint16;".into(),
        "typedef long double float10; typedef uint16_t wchar16; typedef uint32_t wchar32;".into(),
        "#if defined(__cplusplus) || defined(SWITCH_C2RUST)\ntypedef uint64_t code(...);\n#else\ntypedef uint64_t code();\n#endif\ntypedef void *pointer; typedef uint64_t pointer64;".into(),
        "void halt_baddata(void); void halt_unimplemented(void);".into(),
        String::new(),
    ];
    for a in 1..=8u32 {
        for b in 1..=8u32 {
            if a + b <= 8 {
                let mask = if b < 8 { format!("0x{:X}ULL", (1u128 << (8 * b)) - 1) } else { "0xFFFFFFFFFFFFFFFFULL".into() };
                l.push(format!(
                    "#define CONCAT{a}{b}(a, b) (({})((((uint64_t)(a)) << {}) | (((uint64_t)(b)) & {mask})))",
                    utype(a + b),
                    8 * b
                ));
            }
            if b < a {
                l.push(format!("#define SUB{a}{b}(v, off) (({})(((uint64_t)(v)) >> ((off) * 8)))", utype(b)));
            }
            if b > a {
                l.push(format!("#define ZEXT{a}{b}(v) (({})({})(v))", utype(b), utype(a)));
                l.push(format!("#define SEXT{a}{b}(v) (({})({})(v))", stype(b), stype(a)));
            }
        }
    }
    for n in [1u32, 2, 4, 8] {
        let (u, s) = (utype(n), stype(n));
        l.push(format!("#define CARRY{n}(a, b) (({u})(({u})(a) + ({u})(b)) < ({u})(a))"));
        l.push(format!(
            "#define SCARRY{n}(a, b) (((({s})(a) ^ ({s})(({u})(a) + ({u})(b))) & (({s})(b) ^ ({s})(({u})(a) + ({u})(b)))) < 0)"
        ));
        l.push(format!(
            "#define SBORROW{n}(a, b) (((({s})(a) ^ ({s})(b)) & (({s})(a) ^ ({s})(({u})(a) - ({u})(b)))) < 0)"
        ));
    }
    // 16-byte helpers (vector registers) as plain 64-bit halves
    l.push("#define ZEXT816(v) ((uint64_t)(v))".into());
    l.push("#define SUB168(v, off) ((uint64_t)0)".into());
    l.push("#define POPCOUNT(v) __builtin_popcountll((uint64_t)(v))".into());
    l.push("#define LZCOUNT(v) ((v) ? __builtin_clzll((uint64_t)(v)) : 64)".into());
    // The game is AArch64 (LP64): its long is 64-bit. Windows is LLP64, so there the decompiled code's
    // long must become long long or values and pointers held in longs are cut to 32 bits.
    l.push("#if defined(_WIN32) || defined(SWITCH_LONG64)\n#define long long long\n#endif".into());
    l.join("\n") + "\n"
}

fn declare(gtype: &str, name: &str) -> Option<String> {
    let t = gtype.trim();
    if t == "code" || t.is_empty() {
        return None;
    }
    // arrays: "undefined1[16]" -> "undefined1 name[16]"
    if let Some(i) = t.find('[') {
        return Some(format!("{} {}{}", t[..i].trim(), name, &t[i..]));
    }
    Some(format!("{} {}", t, name))
}

/// The program's own types from Ghidra's types.h, without its basic typedefs (ghidra.h has them).
fn own_types(types_h: &str) -> String {
    let basic = Regex::new(r"^typedef\s+(unsigned|signed)?\s*(char|short|int|long|long long|float|double)\b[^;{]*\s+\w+;\s*$").unwrap();
    types_h.lines().filter(|l| !basic.is_match(l.trim())).collect::<Vec<_>>().join("\n") + "\n"
}

fn compiles(cc: &str, dir: &Path, header: &str, cpp:bool) -> Result<(), String> {
    let probe = dir.join("probe.c");
    fs::write(&probe, format!("#include \"{}\"\nint dummy_probe;\n", header)).map_err(|e| e.to_string())?;
    let out = Command::new(cc)
        .args(if cpp {["-x","c++","-std=gnu++17","-w","-fsyntax-only","-I"]}else{["-x","c","-std=gnu17","-w","-fsyntax-only","-I"]})
        .arg(dir)
        .arg(&probe)
        .output()
        .map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&probe);
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().take(6).collect::<Vec<_>>().join("\n"))
    }
}

/// Ghidra writes 16-byte values (vector registers) as `undefined1 [16]`: in a signature that is not C.
fn fix_signature(sig: &str) -> String {
    let ret = Regex::new(r"undefined1\s+\[16\]").unwrap();
    let param = Regex::new(r"undefined1\s+(\w+)\s*\[16\]").unwrap();
    let s = param.replace_all(sig, "undefined16 $1");
    ret.replace_all(&s, "undefined16 ").into_owned()
}

/// The function's C with declarations for the registers it reads but never declares (in_x8, unaff_x19 …),
/// and the export's comment line dropped.
fn fix_function(text: &str, declared_elsewhere: &HashSet<String>) -> String {
    let reg = Regex::new(r"\b((?:in|unaff|extraout)_[A-Za-z0-9_]+)\b").unwrap();
    let decl = Regex::new(r"([A-Za-z_]\w*)\s*(?:\[[^\]]*\])?\s*;").unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with("/* Function:")).collect();
    let Some(open) = lines.iter().position(|l| l.trim() == "{") else { return lines.join("\n") };
    let mut declared: HashSet<String> = HashSet::new();
    let mut i = open + 1;
    while i < lines.len() && !lines[i].trim().is_empty() {
        for c in decl.captures_iter(lines[i]) {
            declared.insert(c[1].to_string());
        }
        i += 1;
    }
    let mut extra: BTreeSet<String> = BTreeSet::new();
    for l in &lines[open..] {
        for c in reg.captures_iter(l) {
            let n = c[1].to_string();
            if !declared.contains(&n) && !declared_elsewhere.contains(&n) {
                extra.insert(n);
            }
        }
    }
    let sig_line = lines[..open].join(" ");
    let mut out: Vec<String> = lines[..open].iter().map(|s| fix_signature(s)).collect();
    out.push(lines[open].to_string());
    for n in extra {
        if sig_line.contains(&n) {
            continue;
        }
        let reg_part = n.splitn(2, '_').nth(1).unwrap_or("");
        let t = match reg_part.chars().next() {
            Some('s') if reg_part[1..].chars().all(|c| c.is_ascii_digit()) => "float",
            Some('d') if reg_part[1..].chars().all(|c| c.is_ascii_digit()) => "double",
            Some('q') if reg_part[1..].chars().all(|c| c.is_ascii_digit()) => "undefined16",
            Some('w') if reg_part[1..].chars().all(|c| c.is_ascii_digit()) => "undefined4",
            _ => "undefined8",
        };
        let init = if t == "undefined16" { "{0}" } else { "0" };
        out.push(format!("  {} {} = {};", t, n, init));
    }
    // Ghidra's piece syntax, var._4_4_ (4 bytes at offset 4): a sized access through the variable's address
    let piece = Regex::new(r"([A-Za-z_]\w*(?:\[[^\]]*\])?)\._(\d+)_(\d+)_").unwrap();
    for l in &lines[open + 1..] {
        let l = piece.replace_all(l, |c: &regex::Captures| {
            let size: u32 = c[3].parse().unwrap_or(8);
            let t = match size { 1 => "uint8_t", 2 => "uint16_t", 4 => "uint32_t", _ => "uint64_t" };
            format!("(*({} *)((uint8_t *)&({}) + {}))", t, &c[1], &c[2])
        });
        out.push(l.into_owned());
    }
    out.join("\n") + "\n"
}

/// A prototype that accepts whatever arguments a call passes: Ghidra often disagrees with itself about
/// how many a function takes. Unprototyped declarations allow that in C17, except for parameters of
/// types that C promotes (char, short, float), which need the full list.
fn loose_prototype(sig: &str) -> String {
    let promoted = Regex::new(r"\b(char|short|ushort|uchar|byte|sbyte|bool|float|word|undefined1|undefined2|undefined|wchar16)\b(?:\s*[^\*\s,)])").unwrap();
    let re = Regex::new(r"^(.*?\b[A-Za-z_]\w*)\s*\((.*)\)\s*$").unwrap();
    match re.captures(sig.trim()) {
        Some(c) if !promoted.is_match(&format!("{} ", &c[2])) && !c[2].contains("...") => format!("{}()", &c[1]),
        _ => sig.trim().to_string(),
    }
}

pub fn build_on(project_dir: &Path, target:crate::target::Target, plat: crate::target::Platform, tx: &Sender<BuildEvent>, cancel: Arc<AtomicBool>) -> Result<BuildReport, String> {
    let t0 = std::time::Instant::now();
    let log = |m: String| {
        let _ = tx.send(BuildEvent::Log(m));
    };
    target.check_on(plat)?;
    let cc = plat.cc().ok_or("No C compiler found: install gcc or clang (sudo pacman -S gcc)")?;
    let export = project_dir.join("export");
    let funcs: Vec<Func> = serde_json::from_str(
        &fs::read_to_string(export.join("functions.json")).map_err(|_| "Decompile the game first (no export/functions.json)")?,
    )
    .map_err(|e| format!("functions.json: {}", e))?;
    let globals: Vec<Global> = fs::read_to_string(export.join("globals.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !export.join("globals.json").is_file() {
        log("This project was decompiled before the Build feature: globals are guessed. Decompile it again for a better build.".into());
    }

    let build = project_dir.join(target.folder_on(plat));
    let inc = build.join("include");
    let obj = build.join("obj");
    let errs = build.join("errors");
    let _ = fs::remove_dir_all(&obj);
    let _ = fs::remove_dir_all(&errs);
    for d in [&inc, &obj, &errs] {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    fs::write(inc.join("ghidra.h"), ghidra_h()).map_err(|e| e.to_string())?;

    // the program's data types, if they compile on their own
    let mut with_types = false;
    if let Ok(t) = fs::read_to_string(export.join("types.h")) {
        if !t.starts_with("/* the data types could not") {
            fs::write(inc.join("types.h"), format!("#pragma once\n#include \"ghidra.h\"\n{}", own_types(&t))).map_err(|e| e.to_string())?;
            match compiles(&cc, &inc, "types.h",false) {
                Ok(()) => with_types = true,
                Err(e) => log(format!("The program's data types do not compile as a whole, so they are left out:\n{}", e)),
            }
        }
    }

    let units: Vec<&Func> = funcs.iter().filter(|f| f.decompiled && !f.c_file.is_empty()).collect();
    if units.iter().any(|u| [&u.c_file,&u.name].iter().any(|v|Path::new(v).file_name().and_then(|s|s.to_str())!=Some(v.as_str()))) {
        return Err("Invalid file name in functions.json".into());
    }
    let not_decompiled = funcs.len() - units.len();
    let ident = Regex::new(r"^[A-Za-z_]\w*$").unwrap();
    let fnames: HashSet<String> = funcs.iter().map(|f| f.name.clone()).filter(|n| ident.is_match(n)).collect();

    // game.h: globals, then prototypes for every function and for anything else called
    let mut gl: BTreeMap<String, String> = BTreeMap::new();
    for g in &globals {
        if ident.is_match(&g.name) && !fnames.contains(&g.name) {
            gl.entry(g.name.clone()).or_insert(g.gtype.clone());
        }
    }
    let texts: Vec<(usize, String)> = units
        .iter()
        .enumerate()
        .filter_map(|(i, f)| fs::read_to_string(export.join("decompiled").join(&f.c_file)).ok().map(|t| (i, t)))
        .collect();
    let named = Regex::new(r"\b((?:PTR|DAT|s|u|BYTE|WORD|DWORD|QWORD|FLOAT|DOUBLE|switchD|switchdataD)_\w*?[0-9a-f]{8,})\b").unwrap();
    let call = Regex::new(r"\b([A-Za-z_]\w*)\s*\(").unwrap();
    const KW: &[&str] = &["if", "while", "for", "switch", "return", "sizeof", "do", "else", "case", "goto"];
    let mut externals: BTreeSet<String> = BTreeSet::new();
    let mut guessed: BTreeSet<String> = BTreeSet::new();
    for (_, t) in &texts {
        for c in named.captures_iter(t) {
            let n = c[1].to_string();
            if !gl.contains_key(&n) && !fnames.contains(&n) {
                guessed.insert(n.clone());
                let ty = if n.starts_with("PTR_") { "undefined *" } else if n.starts_with("s_") || n.starts_with("u_") { "char[1]" } else { "undefined8" };
                gl.insert(n, ty.to_string());
            }
        }
        let body = t.splitn(2, '{').nth(1).unwrap_or("");
        for c in call.captures_iter(body) {
            let n = &c[1];
            if KW.contains(&n) || fnames.contains(n) || gl.contains_key(n) || n.starts_with("CONCAT") || n.starts_with("SUB")
                || n.starts_with("ZEXT") || n.starts_with("SEXT") || n.starts_with("CARRY") || n.starts_with("SCARRY")
                || n.starts_with("SBORROW") || n == "POPCOUNT" || n == "LZCOUNT" || n.starts_with("halt_")
                || n.starts_with("in_") || n.starts_with("unaff_") || n.starts_with("extraout_") || n == "code"
            {
                continue;
            }
            externals.insert(n.to_string());
        }
    }
    // a guessed global the code dereferences (*DAT_…, DAT_…[i], DAT_…->) is a pointer
    if !guessed.is_empty() {
        let all: String = texts.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n");
        for n in &guessed {
            if gl.get(n).map(|t| t == "undefined8").unwrap_or(false) {
                let e = regex::escape(n);
                let deref = Regex::new(&format!(r"(?:[=(,!&|^~+\-*/<>?:;{{]|return)\s*\*\s*(?:\([^)]*\)\s*)?{e}\b|\b{e}\s*(?:\[|->)")).unwrap();
                if deref.is_match(&all) {
                    gl.insert(n.clone(), "undefined8 *".into());
                }
            }
        }
    }
    let mut h = vec![
        "/* The game's globals and functions, as Ghidra saw them (Switch Decomp Studio Build). */".to_string(),
        "#pragma once".into(),
        if with_types { "#include \"types.h\"".into() } else { "#include \"ghidra.h\"".into() },
        String::new(),
    ];
    for (n, t) in &gl {
        if let Some(d) = declare(t, n) {
            h.push(format!("extern {};", d));
        }
    }
    h.push(String::new());
    // each decompiled function's own signature, from its C (what its definition will say)
    let mut own_sig: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (i, t) in &texts {
        let head: Vec<&str> = t
            .lines()
            .take_while(|l| l.trim() != "{")
            .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("/*") && !l.trim_start().starts_with("//"))
            .collect();
        let sig = fix_signature(&head.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" "));
        if !sig.is_empty() {
            own_sig.insert(units[*i].name.clone(), sig);
        }
    }
    let assign=Regex::new(r"(?m)^\s*(\w+) = (FUN_[0-9a-fA-F]+)\(").unwrap();
    let mut vectors = HashSet::new();
    let mut scalar = HashSet::new();
    for (_,text) in &texts {
        for cap in assign.captures_iter(text) {
            if text.contains(&format!("undefined1 {} [16];",&cap[1])) && text.contains(&format!("return {};",&cap[1])) {
                vectors.insert(cap[2].to_string());
            } else {scalar.insert(cap[2].to_string());}
        }
    }
    vectors.retain(|n|!scalar.contains(n) && !own_sig.contains_key(n));
    let mut seen = HashSet::new();
    let mut decls = std::collections::HashMap::new();
    for f in &funcs {
        if !ident.is_match(&f.name) || !seen.insert(f.name.clone()) {
            continue;
        }
        let sig = own_sig.get(&f.name).cloned().unwrap_or_else(|| f.decomp_sig.clone());
        let prototype = if vectors.contains(&f.name) {
            let params=if target==crate::target::Target::C {""}else{"..."};
            format!("undefined16 {}({params});",f.name)
        } else if target != crate::target::Target::C && !own_sig.contains_key(&f.name) {
            format!("undefined8 {}(...);",f.name)
        } else if sig.is_empty() || !sig.contains(&f.name) {
            format!("undefined8 {}();", f.name)
        } else if target == crate::target::Target::C {
            format!("{};", loose_prototype(sig.trim_end_matches(';')))
        } else {
            format!("{};",sig.trim_end_matches(';'))
        };
        decls.insert(f.name.clone(),prototype);
    }
    for n in &externals {
        if !seen.contains(n) {
            let params=if target==crate::target::Target::C {""}else{"..."};
            decls.insert(n.clone(),format!("undefined8 {n}({params});"));
        }
    }
    if target!=crate::target::Target::Rust {
        let mut values:Vec<_>=decls.values().cloned().collect();
        values.sort();
        h.extend(values);
    }
    let _ = &funcs.iter().map(|f| &f.signature).count();
    fs::write(inc.join("game.h"), h.join("\n") + "\n").map_err(|e| e.to_string())?;
    if let Err(e) = compiles(&cc, &inc, "game.h",target==crate::target::Target::Cpp) {
        return Err(format!("The generated game.h does not compile, so nothing can be built:\n{}", e));
    }
    log(format!(
        "Compiling {} functions with {} for {} ({} globals declared{}) …",
        units.len(),
        target.label(),
        plat.label(),
        gl.len(),
        if with_types { ", the program's data types included" } else { "" }
    ));

    // compile, in parallel
    let src = build.join("src");
    let _ = fs::remove_dir_all(&src);
    fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    let declared: HashSet<String> = gl.keys().cloned().collect();
    // A function returning a 16-byte register pair cannot return a C array.
    // Only promote temporaries whose complete value is returned, with no indexed accesses.
    let pair = Regex::new(r"undefined1\s+(\w+)\s*\[16\];").unwrap();
    let pair_call = Regex::new(r"(?m)^\s*(\w+) = (FUN_[a-fA-F0-9]+)\(").unwrap();
    let scoped_table = Regex::new(r"\bswitchD_[0-9a-fA-F]+::(switchdataD_[0-9a-fA-F]+)").unwrap();
    let tokens=Regex::new(r"[A-Za-z_]\w*").unwrap();
    let jobs: Vec<(String, String, String)> = texts
        .iter()
         .map(|(i,t)|{
            let mut code=scoped_table.replace_all(&fix_function(t,&declared),"$1").into_owned();
            if code.trim_start().starts_with("undefined16") {
                let pairs:BTreeSet<String>=pair.captures_iter(&code).filter(|c|{
                    code.contains(&format!("return {};", &c[1])) &&
                    !code.contains(&format!("{}[", &c[1]))
                }).map(|c|c[1].to_string()).collect();
                let calls:Vec<_>=pair_call.captures_iter(&code).filter(|c|pairs.contains(&c[1])).map(|c| c[2].to_owned()).collect();
                if calls.iter().all(|callee| vectors.contains(callee)) {
                    code=pair.replace_all(&code,|c:&regex::Captures|if pairs.contains(&c[1]){format!("undefined16 {};",&c[1])}else{c[0].to_string()}).into_owned();
                }
            }
            // Verified against the matching AArch64 disassembly. x0 holds the allocation
            // result across mov x20,x0 until the constructor is called.
            if units[*i].name=="FUN_710002d520" && fs::read_to_string(export.join("disasm/710002d520.asm")).is_ok_and(|s|
                s.contains("0x710002d69c:  mov        x20,x0")&&s.contains("0x710002d6a0:  bl         0x710002dd0c")){
                code=code.replace("uVar10 = thunk_FUN_7100f69ffc(*DAT_71029993c8);\n  FUN_710002dd0c();","uVar10 = thunk_FUN_7100f69ffc(*DAT_71029993c8);\n  FUN_710002dd0c((long *)uVar10);");
            }
            if code.contains("auStack_") { code = adapt_stack_calls(&code, &decls); }
            if target==crate::target::Target::Rust {
                let used:BTreeSet<_>=tokens.find_iter(&code).filter_map(|word|decls.get(word.as_str())).collect();
                let header=used.into_iter().map(String::as_str).collect::<Vec<_>>().join("\n");
                code=format!("{header}\n{code}");
            }
            (units[*i].name.clone(),units[*i].c_file.clone(),code)
        })
        .collect();
    let total = jobs.len();
    let next = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let failed: Arc<Mutex<Vec<BuildFailure>>> = Arc::new(Mutex::new(Vec::new()));
    let jobs = Arc::new(jobs);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let threads=threads.min(12);
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (jobs, next, done, failed, cancel, tx) = (jobs.clone(), next.clone(), done.clone(), failed.clone(), cancel.clone(), tx.clone());
        let (cc, src, obj, inc, errs) = (cc.clone(), src.clone(), obj.clone(), inc.clone(), errs.clone());
        hs.push(std::thread::spawn(move || loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= jobs.len() {
                break;
            }
            let (name, c_file, code) = &jobs[i];
            let stem = c_file.trim_end_matches(".c");
            let err = target.compile_on(plat,&cc,&src,&inc,&obj,stem,code).err();
            if let Some(e) = err {
                let _ = fs::write(errs.join(format!("{}.txt", name)), &e);
                let first = e.lines().find(|l| l.contains("error")).unwrap_or("").to_string();
                let first = first.splitn(2, "error: ").nth(1).unwrap_or(&first).to_string();
                failed.lock().unwrap().push(BuildFailure { name: name.clone(), c_file: c_file.clone(), error: first });
            }
            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
            if d % 25 == 0 || d == jobs.len() {
                let _ = tx.send(BuildEvent::Progress(d, jobs.len()));
            }
        }));
    }
    for h in hs {
        h.join().map_err(|_|"Compiler worker failed")?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Build cancelled".into());
    }
    let mut failed = std::mem::take(&mut *failed.lock().unwrap());
    failed.sort_by(|a, b| a.name.cmp(&b.name));
    let ok = total - failed.len();

    // the functions that compiled, as one library
    let lib = build.join("libgame.a");
    let _ = fs::remove_file(&lib);
    let objs: Vec<PathBuf> = fs::read_dir(&obj).into_iter().flatten().flatten().map(|e| e.path()).collect();
    if !objs.is_empty() {
        for chunk in objs.chunks(2000) {
            let out = Command::new(plat.ar()).arg("rcs").arg(&lib).args(chunk).output().map_err(|e|e.to_string())?;
            if !out.status.success(){return Err(String::from_utf8_lossy(&out.stderr).into_owned());}
        }
    }
    let report = BuildReport {
        compiler: format!("{}{}", match target {crate::target::Target::C=>cc,crate::target::Target::Cpp=>format!("{} (C++17)", plat.cxx()),crate::target::Target::Rust=>"C2Rust + rustc".into()},
            if plat == crate::target::Platform::Windows { " · Windows" } else { "" }),
        total,
        ok,
        failed,
        not_decompiled,
        with_types,
        library: if lib.is_file() { lib.to_string_lossy().into_owned() } else { String::new() },
        seconds: t0.elapsed().as_secs_f32(),
    };
    let mut txt = format!(
        "Build of {}: {} of {} functions compile ({:.0}%), {} not decompiled, {:.0} s with {}.\nLibrary: {}\n\n",
        project_dir.display(),
        ok,
        total,
        if total > 0 { 100.0 * ok as f32 / total as f32 } else { 0.0 },
        not_decompiled,
        report.seconds,
        report.compiler,
        if report.library.is_empty() { "none" } else { &report.library }
    );
    for f in &report.failed {
        txt.push_str(&format!("FAIL {}: {}\n", f.name, f.error));
    }
    let _ = fs::write(build.join("report.txt"), txt);
    let _ = fs::write(build.join("report.json"), serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(report)
}

// Ghidra sometimes models a stack object as bytes at the caller and as a
// typed pointer in the callee. Limit repairs to simple calls with bare stack array arguments.
fn adapt_stack_calls(code: &str, decls: &std::collections::HashMap<String, String>) -> String {
    use std::sync::LazyLock;
    static STACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?m)^([ \t]*)undefined1[ \t]+(auStack_[0-9a-fA-F]+)[ \t]*\[([0-9]+)\];"
    ).unwrap());
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?s)/\*.*?\*/|//[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\b(FUN_[0-9a-fA-F]+)\(([a-zA-Z0-9_, \t]+)\)"#
    ).unwrap());
    static POINTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"^(undefined[1248]|int|uint|float|double|long|ulong)\s*\*\s*param_[0-9]+$"
    ).unwrap());
    let arrays: BTreeMap<_,_> = STACK.captures_iter(code)
        .map(|c| (c[2].to_string(), c[3].parse::<usize>().unwrap_or(0))).collect();
    if arrays.is_empty() { return code.into(); }
    let mut aligned = HashSet::new();
    let result = CALL.replace_all(code, |c: &regex::Captures| {
        let original = || c[0].to_owned();
        let Some(name) = c.get(1).map(|m| m.as_str()) else { return original() };
        let Some(sig) = decls.get(name) else { return original() };
        let Some(params) = sig.split_once('(').and_then(|(_,p)| p.strip_suffix(");")) else { return original() };
        let mut args: Vec<_> = c[2].split(',').map(|a| a.trim().to_owned()).collect();
        // A bare array expression has no side effects. Keep expressions and
        // unknown signatures intact for review in the compiler report.
        if params == "void" && args.len() == 1 && arrays.contains_key(&args[0]) {
            return format!("{name}()");
        }
        if params.split(',').count() != args.len() { return original(); }
        let mut changed = false;
        for (arg, param) in args.iter_mut().zip(params.split(',')) {
            let Some(&size) = arrays.get(arg) else { continue };
            let Some(cap) = POINTER.captures(param.trim()) else { continue };
            let ty = &cap[1];
            let required = match ty {
                "undefined1" => continue,
                "undefined2" => 2,
                "undefined4" | "int" | "uint" | "float" => 4,
                _ => 8,
            };
            if size < required { continue; }
            aligned.insert(arg.clone());
            *arg = format!("({ty} *){arg}");
            changed = true;
        }
        if changed { format!("{name}({})", args.join(", ")) } else { original() }
    });
    STACK.replace_all(&result, |c: &regex::Captures| {
        if aligned.contains(&c[2]) {
            format!("{}undefined1 {}[{}] __attribute__((aligned(8)));", &c[1], &c[2], &c[3])
        } else { c[0].to_owned() }
    }).into_owned()
}

#[test]
fn stack_arguments_follow_the_known_signature() {
    let decls = std::collections::HashMap::from([
        ("FUN_10".into(), "void FUN_10(int *param_1);".into()),
        ("FUN_20".into(), "void FUN_20(void);".into()),
    ]);
    let result = adapt_stack_calls("undefined1 auStack_a [8];\nundefined1 auStack_b [2];\nFUN_10(auStack_a);\nFUN_10(auStack_b);\nFUN_20(auStack_a);\nFUN_20(next());\nFUN_30(auStack_a);\nvalue = FUN_10(auStack_a);\n// FUN_20(auStack_a);", &decls);
    assert!(result.contains("value = FUN_10((int *)auStack_a);"));
    assert!(result.contains("// FUN_20(auStack_a);"));
    assert!(result.contains("FUN_10((int *)auStack_a);"));
    assert!(result.contains("aligned(8)"));
    assert!(result.contains("FUN_10(auStack_b);"));
    assert!(result.contains("FUN_20();"));
    assert!(result.contains("FUN_20(next());"));
    assert!(result.contains("FUN_30(auStack_a);"));
}
