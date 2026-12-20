use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_u64_le(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

/// Decompress a raw LZ4 block (as used by Nintendo Switch NSO0 segments).
pub fn lz4_decompress_block(src: &[u8], expected_size: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_size);
    let mut i = 0usize;
    let n = src.len();

    while i < n {
        let token = src[i];
        i += 1;

        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            while i < n {
                let b = src[i] as usize;
                i += 1;
                lit_len += b;
                if b != 255 {
                    break;
                }
            }
        }

        if i + lit_len > n {
            return Err(format!(
                "LZ4 literal overflow at offset {}: need {}, have {}",
                i,
                lit_len,
                n - i
            ));
        }

        out.extend_from_slice(&src[i..i + lit_len]);
        i += lit_len;

        if i >= n {
            break;
        }

        if i + 2 > n {
            return Err(format!("LZ4 truncated match offset at {}", i));
        }
        let offset = (src[i] as usize) | ((src[i + 1] as usize) << 8);
        i += 2;
        if offset == 0 || offset > out.len() {
            return Err(format!(
                "LZ4 invalid match offset {} (output len {})",
                offset,
                out.len()
            ));
        }

        let mut match_len = ((token & 0x0F) as usize) + 4;
        if (token & 0x0F) == 15 {
            while i < n {
                let b = src[i] as usize;
                i += 1;
                match_len += b;
                if b != 255 {
                    break;
                }
            }
        }

        let mut match_start = out.len() - offset;
        if offset >= match_len {
            out.extend_from_within(match_start..match_start + match_len);
        } else {
            for _ in 0..match_len {
                let b = out[match_start];
                out.push(b);
                match_start += 1;
            }
        }
    }

    if expected_size > 0 && out.len() != expected_size {
        return Err(format!(
            "LZ4 decompressed size mismatch: got {}, expected {}",
            out.len(),
            expected_size
        ));
    }
    Ok(out)
}

#[cfg(test)]
pub fn lz4_compress_block_simple(src: &[u8]) -> Vec<u8> {
    if src.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(src.len() + 8);
    let n = src.len();
    if n < 15 {
        out.push((n as u8) << 4);
    } else {
        out.push(0xF0);
        let mut rem = n - 15;
        while rem >= 255 {
            out.push(255);
            rem -= 255;
        }
        out.push(rem as u8);
    }
    out.extend_from_slice(src);
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentInfo {
    pub name: String,
    pub file_offset: u32,
    pub memory_offset: u32,
    pub decompressed_size: u32,
    pub compressed_size: u32,
    pub is_compressed: bool,
    pub has_hash: bool,
    pub expected_sha256: String,
    pub actual_sha256: String,
    pub hash_valid: Option<bool>,
    #[serde(skip)]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchBinaryInfo {
    pub path: String,
    pub filename: String,
    pub format_type: String, // "NSO0", "NRO0", "ELF64", "ELF32"
    pub arch: String,
    pub build_id: String,
    pub module_name: String,
    pub file_size: u64,
    pub bss_size: u32,
    pub flags: u32,
    pub segments: Vec<SegmentInfo>,
    pub entry_offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpdmInfo {
    pub path: String,
    pub title_name: String,
    pub product_code: String,
    pub is_64bit: bool,
    pub address_space_type: u8,
    pub main_thread_priority: u8,
    pub main_thread_stack_size: u32,
    pub title_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExeFSScanResult {
    #[allow(dead_code)]
    pub root_dir: String,
    pub exefs_dir: Option<String>,
    pub romfs_dir: Option<String>,
    pub npdm: Option<NpdmInfo>,
    pub binaries: Vec<SwitchBinaryInfo>,
    pub errors: Vec<String>,
}

fn cstr_from_slice(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

pub fn parse_npdm(path: &Path) -> Result<NpdmInfo, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    if raw.len() < 0x80 || &raw[0..4] != b"META" {
        return Err(format!(
            "{}: Not a valid NPDM (missing META magic)",
            path.display()
        ));
    }

    let flags = raw[0x0C];
    let is_64bit = (flags & 0x01) != 0;
    let addr_space = (flags >> 1) & 0x07;
    let priority = raw[0x0E];
    let stack_size = read_u32_le(&raw, 0x1C);
    let title_name = cstr_from_slice(&raw[0x10..0x20]);
    let product_code = cstr_from_slice(&raw[0x20..0x30]);

    let aci0_offset = read_u32_le(&raw, 0x70) as usize;
    let mut title_id = String::new();
    if aci0_offset + 0x18 <= raw.len() && &raw[aci0_offset..aci0_offset + 4] == b"ACI0" {
        let prog_id = read_u64_le(&raw, aci0_offset + 0x10);
        title_id = format!("{:016X}", prog_id);
    }

    Ok(NpdmInfo {
        path: path.to_string_lossy().into_owned(),
        title_name,
        product_code,
        is_64bit,
        address_space_type: addr_space,
        main_thread_priority: priority,
        main_thread_stack_size: stack_size,
        title_id,
    })
}

pub fn parse_nso0(path: &Path, decompress: bool) -> Result<SwitchBinaryInfo, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    if raw.len() < 0x100 || &raw[0..4] != b"NSO0" {
        return Err(format!("{}: Missing NSO0 magic", path.display()));
    }

    let flags = read_u32_le(&raw, 0x0C);
    let text_foff = read_u32_le(&raw, 0x10);
    let text_moff = read_u32_le(&raw, 0x14);
    let text_dsize = read_u32_le(&raw, 0x18);
    let mod_name_off = read_u32_le(&raw, 0x1C) as usize;

    let ro_foff = read_u32_le(&raw, 0x20);
    let ro_moff = read_u32_le(&raw, 0x24);
    let ro_dsize = read_u32_le(&raw, 0x28);
    let mod_name_size = read_u32_le(&raw, 0x2C) as usize;

    let data_foff = read_u32_le(&raw, 0x30);
    let data_moff = read_u32_le(&raw, 0x34);
    let data_dsize = read_u32_le(&raw, 0x38);
    let bss_size = read_u32_le(&raw, 0x3C);

    let mod_id_bytes = &raw[0x40..0x60];
    let trimmed_end = mod_id_bytes
        .iter()
        .rposition(|&b| b != 0)
        .map(|p| p + 1)
        .unwrap_or(mod_id_bytes.len());
    let build_id = hex::encode_upper(&mod_id_bytes[..trimmed_end]);

    let text_fsize = read_u32_le(&raw, 0x60);
    let ro_fsize = read_u32_le(&raw, 0x64);
    let data_fsize = read_u32_le(&raw, 0x68);

    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".to_string());

    let module_name = if mod_name_size > 0 && mod_name_off + mod_name_size <= raw.len() {
        let s = cstr_from_slice(&raw[mod_name_off..mod_name_off + mod_name_size]);
        if s.is_empty() {
            filename.clone()
        } else {
            s
        }
    } else {
        filename.clone()
    };

    let specs = [
        (
            ".text",
            text_foff,
            text_moff,
            text_dsize,
            text_fsize,
            (flags & 0x01) != 0,
            (flags & 0x08) != 0,
            &raw[0xA0..0xC0],
        ),
        (
            ".rodata",
            ro_foff,
            ro_moff,
            ro_dsize,
            ro_fsize,
            (flags & 0x02) != 0,
            (flags & 0x10) != 0,
            &raw[0xC0..0xE0],
        ),
        (
            ".data",
            data_foff,
            data_moff,
            data_dsize,
            data_fsize,
            (flags & 0x04) != 0,
            (flags & 0x20) != 0,
            &raw[0xE0..0x100],
        ),
    ];

    let mut segments = Vec::with_capacity(3);
    for (name, foff, moff, dsize, fsize, is_comp, has_hash, exp_hash) in specs {
        let mut seg_data = Vec::new();
        let mut actual_hash = String::new();
        let mut hash_valid = None;

        if decompress && dsize > 0 {
            let start = foff as usize;
            let end = (foff as usize).saturating_add(fsize as usize);
            if end > raw.len() {
                return Err(format!(
                    "{}: Segment {} out of bounds ({}..{} > {})",
                    filename,
                    name,
                    start,
                    end,
                    raw.len()
                ));
            }
            let chunk = &raw[start..end];
            seg_data = if is_comp {
                lz4_decompress_block(chunk, dsize as usize)?
            } else {
                chunk[..chunk.len().min(dsize as usize)].to_vec()
            };

            let digest = Sha256::digest(&seg_data);
            actual_hash = hex::encode(digest);
            if has_hash {
                hash_valid = Some(actual_hash.eq_ignore_ascii_case(&hex::encode(exp_hash)));
            }
        }

        segments.push(SegmentInfo {
            name: name.to_string(),
            file_offset: foff,
            memory_offset: moff,
            decompressed_size: dsize,
            compressed_size: fsize,
            is_compressed: is_comp,
            has_hash,
            expected_sha256: if has_hash {
                hex::encode(exp_hash)
            } else {
                String::new()
            },
            actual_sha256: actual_hash,
            hash_valid,
            data: seg_data,
        });
    }

    Ok(SwitchBinaryInfo {
        path: path.to_string_lossy().into_owned(),
        filename,
        format_type: "NSO0".to_string(),
        arch: "AArch64".to_string(),
        build_id,
        module_name,
        file_size: raw.len() as u64,
        bss_size,
        flags,
        segments,
        entry_offset: text_moff as u64,
    })
}

pub fn parse_nro0(path: &Path, decompress: bool) -> Result<SwitchBinaryInfo, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    if raw.len() < 0x80 || &raw[0x10..0x14] != b"NRO0" {
        return Err(format!("{}: Missing NRO0 magic at 0x10", path.display()));
    }

    let flags = read_u32_le(&raw, 0x1C);
    let text_moff = read_u32_le(&raw, 0x20);
    let text_size = read_u32_le(&raw, 0x24);
    let ro_moff = read_u32_le(&raw, 0x28);
    let ro_size = read_u32_le(&raw, 0x2C);
    let data_moff = read_u32_le(&raw, 0x30);
    let data_size = read_u32_le(&raw, 0x34);
    let bss_size = read_u32_le(&raw, 0x38);

    let mod_id_bytes = &raw[0x40..0x60];
    let trimmed_end = mod_id_bytes
        .iter()
        .rposition(|&b| b != 0)
        .map(|p| p + 1)
        .unwrap_or(0);
    let build_id = hex::encode_upper(&mod_id_bytes[..trimmed_end]);

    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "module.nro".to_string());

    let mut segments = Vec::with_capacity(3);
    for (name, moff, sz) in [
        (".text", text_moff, text_size),
        (".rodata", ro_moff, ro_size),
        (".data", data_moff, data_size),
    ] {
        let seg_data = if decompress && sz > 0 && (moff as usize + sz as usize) <= raw.len() {
            raw[moff as usize..moff as usize + sz as usize].to_vec()
        } else {
            Vec::new()
        };
        segments.push(SegmentInfo {
            name: name.to_string(),
            file_offset: moff,
            memory_offset: moff,
            decompressed_size: sz,
            compressed_size: sz,
            is_compressed: false,
            has_hash: false,
            expected_sha256: String::new(),
            actual_sha256: String::new(),
            hash_valid: None,
            data: seg_data,
        });
    }

    Ok(SwitchBinaryInfo {
        path: path.to_string_lossy().into_owned(),
        filename: filename.clone(),
        format_type: "NRO0".to_string(),
        arch: "AArch64".to_string(),
        build_id,
        module_name: filename,
        file_size: raw.len() as u64,
        bss_size,
        flags,
        segments,
        entry_offset: text_moff as u64,
    })
}

pub fn parse_elf_summary(path: &Path) -> Result<SwitchBinaryInfo, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    if raw.len() < 0x40 || &raw[0..4] != b"\x7fELF" {
        return Err(format!("{}: Not an ELF binary", path.display()));
    }

    let is_64 = raw[4] == 2;
    let e_machine = read_u16_le(&raw, 0x12);
    let arch = match e_machine {
        183 => "AArch64".to_string(),
        40 => "ARM32".to_string(),
        62 => "x86_64".to_string(),
        3 => "x86".to_string(),
        other => format!("Machine({})", other),
    };
    let entry = if is_64 {
        read_u64_le(&raw, 0x18)
    } else {
        read_u32_le(&raw, 0x18) as u64
    };

    let digest = Sha256::digest(&raw[..raw.len().min(65536)]);
    let build_id = hex::encode_upper(&digest[..16]);

    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "binary.elf".to_string());

    Ok(SwitchBinaryInfo {
        path: path.to_string_lossy().into_owned(),
        filename: filename.clone(),
        format_type: if is_64 { "ELF64" } else { "ELF32" }.to_string(),
        arch,
        build_id,
        module_name: filename,
        file_size: raw.len() as u64,
        bss_size: 0,
        flags: 0,
        segments: Vec::new(),
        entry_offset: entry,
    })
}

pub fn inspect_binary(path: &Path, decompress: bool) -> Result<SwitchBinaryInfo, String> {
    let mut head = [0u8; 0x20];
    let mut f = fs::File::open(path).map_err(|e| format!("Cannot open {}: {}", path.display(), e))?;
    use std::io::Read;
    let n = f.read(&mut head).map_err(|e| e.to_string())?;

    if n >= 4 && &head[0..4] == b"NSO0" {
        return parse_nso0(path, decompress);
    }
    if n >= 0x14 && &head[0x10..0x14] == b"NRO0" {
        return parse_nro0(path, decompress);
    }
    if n >= 4 && &head[0..4] == b"\x7fELF" {
        return parse_elf_summary(path);
    }

    Err(format!(
        "{}: Unsupported binary format (expected NSO0, NRO0, or ELF)",
        path.display()
    ))
}

pub fn scan_exefs_folder(folder: &Path) -> ExeFSScanResult {
    let mut result = ExeFSScanResult {
        root_dir: folder.to_string_lossy().into_owned(),
        ..Default::default()
    };

    if !folder.exists() {
        result
            .errors
            .push(format!("Path does not exist: {}", folder.display()));
        return result;
    }

    if folder.is_file() {
        match inspect_binary(folder, false) {
            Ok(info) => result.binaries.push(info),
            Err(e) => result.errors.push(e),
        }
        return result;
    }

    let mut exefs_dir: Option<PathBuf> = None;
    let mut romfs_dir: Option<PathBuf> = None;

    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    match name.to_lowercase().as_str() {
                        "exefs" => exefs_dir = Some(p),
                        "romfs" => romfs_dir = Some(p),
                        _ => {}
                    }
                }
            }
        }
    }

    let scan_dir = exefs_dir.unwrap_or_else(|| folder.to_path_buf());
    result.exefs_dir = Some(scan_dir.to_string_lossy().into_owned());
    if let Some(r) = romfs_dir {
        result.romfs_dir = Some(r.to_string_lossy().into_owned());
    }

    let npdm_path = scan_dir.join("main.npdm");
    if npdm_path.is_file() {
        match parse_npdm(&npdm_path) {
            Ok(npdm) => result.npdm = Some(npdm),
            Err(e) => result.errors.push(e),
        }
    }

    let mut files: Vec<PathBuf> = fs::read_dir(&scan_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();

    files.sort_by_key(|p| {
        let low = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        let prio = match low.as_str() {
            "main" => 0,
            "rtld" => 1,
            "sdk" => 2,
            s if s.starts_with("subsdk") => 3,
            _ => 4,
        };
        (prio, low)
    });

    for f in files {
        if f.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.eq_ignore_ascii_case("main.npdm"))
            .unwrap_or(false)
        {
            continue;
        }
        if let Ok(info) = inspect_binary(&f, false) {
            result.binaries.push(info);
        }
    }

    if result.binaries.is_empty() && result.errors.is_empty() {
        result.errors.push(format!(
            "No Switch binaries (NSO0/NRO0/ELF) found in {}",
            scan_dir.display()
        ));
    }

    result
}

fn align_up(val: usize, align: usize) -> usize {
    (val + align - 1) & !(align - 1)
}

fn push_phdr(
    buf: &mut Vec<u8>,
    p_type: u32,
    p_flags: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
) {
    buf.extend_from_slice(&p_type.to_le_bytes());
    buf.extend_from_slice(&p_flags.to_le_bytes());
    buf.extend_from_slice(&p_offset.to_le_bytes());
    buf.extend_from_slice(&p_vaddr.to_le_bytes());
    buf.extend_from_slice(&p_vaddr.to_le_bytes());
    buf.extend_from_slice(&p_filesz.to_le_bytes());
    buf.extend_from_slice(&p_memsz.to_le_bytes());
    buf.extend_from_slice(&p_align.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn make_shdr(
    sh_name: u32,
    sh_type: u32,
    sh_flags: u64,
    sh_addr: u64,
    sh_offset: u64,
    sh_size: u64,
    sh_addralign: u64,
) -> Vec<u8> {
    let mut s = Vec::with_capacity(64);
    s.extend_from_slice(&sh_name.to_le_bytes());
    s.extend_from_slice(&sh_type.to_le_bytes());
    s.extend_from_slice(&sh_flags.to_le_bytes());
    s.extend_from_slice(&sh_addr.to_le_bytes());
    s.extend_from_slice(&sh_offset.to_le_bytes());
    s.extend_from_slice(&sh_size.to_le_bytes());
    s.extend_from_slice(&0u32.to_le_bytes()); // sh_link
    s.extend_from_slice(&0u32.to_le_bytes()); // sh_info
    s.extend_from_slice(&sh_addralign.to_le_bytes());
    s.extend_from_slice(&0u64.to_le_bytes()); // sh_entsize
    s
}

/// Convert an NSO0 or NRO0 Switch binary into a clean AArch64 ELF64 file for Ghidra.
pub fn convert_to_elf64(
    binary_path: &Path,
    output_elf_path: &Path,
    base_address: u64,
) -> Result<(PathBuf, SwitchBinaryInfo), String> {
    let info = inspect_binary(binary_path, true)?;

    if let Some(parent) = output_elf_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    if info.format_type == "ELF64" || info.format_type == "ELF32" {
        let same = fs::canonicalize(binary_path).ok() == fs::canonicalize(output_elf_path).ok();
        if !same {
            fs::copy(binary_path, output_elf_path).map_err(|e| e.to_string())?;
        }
        return Ok((output_elf_path.to_path_buf(), info));
    }

    let loadable: Vec<&SegmentInfo> = info
        .segments
        .iter()
        .filter(|s| s.decompressed_size > 0 && !s.data.is_empty())
        .collect();

    if loadable.is_empty() {
        return Err(format!("{}: No non-empty segments to emit", info.filename));
    }

    let ehdr_size = 64usize;
    let phdr_size = 56usize;
    let shdr_size = 64usize;
    let num_phdrs = loadable.len();

    let mut cur_off = align_up(ehdr_size + num_phdrs * phdr_size, 0x1000);
    let mut seg_file_offsets: HashMap<&str, usize> = HashMap::new();
    let mut body_chunks: Vec<(usize, &[u8])> = Vec::new();

    for seg in &loadable {
        seg_file_offsets.insert(seg.name.as_str(), cur_off);
        body_chunks.push((cur_off, &seg.data));
        cur_off = align_up(cur_off + seg.data.len(), 0x1000);
    }

    let shstr_names = ["", ".text", ".rodata", ".data", ".bss", ".shstrtab"];
    let mut shstrtab = Vec::new();
    let mut name_offsets: HashMap<&str, u32> = HashMap::new();
    for nm in shstr_names {
        name_offsets.insert(nm, shstrtab.len() as u32);
        shstrtab.extend_from_slice(nm.as_bytes());
        shstrtab.push(0);
    }

    let shstrtab_off = cur_off;
    let shoff = align_up(shstrtab_off + shstrtab.len(), 16);

    let mut phdrs = Vec::with_capacity(num_phdrs * phdr_size);
    for seg in &loadable {
        let p_flags = match seg.name.as_str() {
            ".text" => 5,
            ".rodata" => 4,
            ".data" => 6,
            _ => 4,
        };
        let p_offset = seg_file_offsets[seg.name.as_str()] as u64;
        let p_vaddr = base_address + seg.memory_offset as u64;
        let p_filesz = seg.data.len() as u64;
        let p_memsz = p_filesz + if seg.name == ".data" { info.bss_size as u64 } else { 0 };
        push_phdr(&mut phdrs, 1, p_flags, p_offset, p_vaddr, p_filesz, p_memsz, 0x1000);
    }

    let mut shdrs: Vec<Vec<u8>> = Vec::new();
    shdrs.push(make_shdr(0, 0, 0, 0, 0, 0, 0));

    for seg in &loadable {
        let sh_flags = match seg.name.as_str() {
            ".text" => 0x6,
            ".rodata" => 0x2,
            ".data" => 0x3,
            _ => 0x2,
        };
        shdrs.push(make_shdr(
            name_offsets[seg.name.as_str()],
            1, // SHT_PROGBITS
            sh_flags,
            base_address + seg.memory_offset as u64,
            seg_file_offsets[seg.name.as_str()] as u64,
            seg.data.len() as u64,
            0x1000,
        ));
    }

    if info.bss_size > 0 {
        if let Some(data_seg) = info.segments.iter().find(|s| s.name == ".data") {
            let bss_vaddr =
                base_address + data_seg.memory_offset as u64 + data_seg.decompressed_size as u64;
            shdrs.push(make_shdr(
                name_offsets[".bss"],
                8, // SHT_NOBITS
                0x3,
                bss_vaddr,
                shstrtab_off as u64,
                info.bss_size as u64,
                0x10,
            ));
        }
    }

    let shstrndx = shdrs.len() as u16;
    shdrs.push(make_shdr(
        name_offsets[".shstrtab"],
        3, // SHT_STRTAB
        0,
        0,
        shstrtab_off as u64,
        shstrtab.len() as u64,
        1,
    ));

    let text_moff = info
        .segments
        .iter()
        .find(|s| s.name == ".text")
        .map(|s| s.memory_offset as u64)
        .unwrap_or(info.entry_offset);
    let e_entry = base_address + text_moff;

    let mut ehdr = Vec::with_capacity(ehdr_size);
    ehdr.extend_from_slice(b"\x7fELF");
    ehdr.push(2); // ELFCLASS64
    ehdr.push(1); // ELFDATA2LSB
    ehdr.push(1); // EV_CURRENT
    ehdr.push(0); // ELFOSABI_NONE
    ehdr.extend_from_slice(&[0u8; 8]);
    ehdr.extend_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    ehdr.extend_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    ehdr.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    ehdr.extend_from_slice(&e_entry.to_le_bytes());
    ehdr.extend_from_slice(&(ehdr_size as u64).to_le_bytes());
    ehdr.extend_from_slice(&(shoff as u64).to_le_bytes());
    ehdr.extend_from_slice(&0u32.to_le_bytes());
    ehdr.extend_from_slice(&(ehdr_size as u16).to_le_bytes());
    ehdr.extend_from_slice(&(phdr_size as u16).to_le_bytes());
    ehdr.extend_from_slice(&(num_phdrs as u16).to_le_bytes());
    ehdr.extend_from_slice(&(shdr_size as u16).to_le_bytes());
    ehdr.extend_from_slice(&(shdrs.len() as u16).to_le_bytes());
    ehdr.extend_from_slice(&shstrndx.to_le_bytes());

    let total_size = shoff + shdrs.len() * shdr_size;
    let mut buf = vec![0u8; total_size];
    buf[0..ehdr_size].copy_from_slice(&ehdr);
    buf[ehdr_size..ehdr_size + phdrs.len()].copy_from_slice(&phdrs);
    for (off, chunk) in body_chunks {
        buf[off..off + chunk.len()].copy_from_slice(chunk);
    }
    buf[shstrtab_off..shstrtab_off + shstrtab.len()].copy_from_slice(&shstrtab);
    for (idx, sh) in shdrs.iter().enumerate() {
        let pos = shoff + idx * shdr_size;
        buf[pos..pos + shdr_size].copy_from_slice(sh);
    }

    fs::write(output_elf_path, &buf).map_err(|e| e.to_string())?;
    Ok((output_elf_path.to_path_buf(), info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lz4_roundtrip_and_rle() {
        let sample = b"Hello Nintendo Switch AArch64!".repeat(8);
        let comp = lz4_compress_block_simple(&sample);
        let decomp = lz4_decompress_block(&comp, sample.len()).unwrap();
        assert_eq!(decomp, sample);

        // Overlapping RLE match: "AB" + match(offset=2, len=10) -> "AB" * 6
        let rle = [0x26u8, b'A', b'B', 2, 0];
        let out = lz4_decompress_block(&rle, 12).unwrap();
        assert_eq!(out, b"ABABABABABAB");
    }

    #[test]
    fn test_nso0_parse_and_elf64_emit() {
        let tmp = std::env::temp_dir().join("switch_studio_rs_nso_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let nso_path = tmp.join("main");
        let elf_path = tmp.join("main.elf");

        // AArch64: add w0, w0, w1; add w0, w0, #42; ret
        let mut text = Vec::new();
        text.extend_from_slice(&0x0B010000u32.to_le_bytes());
        text.extend_from_slice(&0x1100A800u32.to_le_bytes());
        text.extend_from_slice(&0xD65F03C0u32.to_le_bytes());
        let ro = b"SwitchRustTest\0\0".to_vec();
        let data = 0x1122334455667788u64.to_le_bytes().to_vec();

        let tc = lz4_compress_block_simple(&text);
        let rc = lz4_compress_block_simple(&ro);
        let dc = lz4_compress_block_simple(&data);

        let t_off = 0x100u32;
        let r_off = t_off + tc.len() as u32;
        let d_off = r_off + rc.len() as u32;

        let mut hdr = vec![0u8; 0x100];
        hdr[0..4].copy_from_slice(b"NSO0");
        hdr[0x0C..0x10].copy_from_slice(&0x3Fu32.to_le_bytes());
        hdr[0x10..0x14].copy_from_slice(&t_off.to_le_bytes());
        hdr[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
        hdr[0x18..0x1C].copy_from_slice(&(text.len() as u32).to_le_bytes());
        hdr[0x20..0x24].copy_from_slice(&r_off.to_le_bytes());
        hdr[0x24..0x28].copy_from_slice(&0x1000u32.to_le_bytes());
        hdr[0x28..0x2C].copy_from_slice(&(ro.len() as u32).to_le_bytes());
        hdr[0x30..0x34].copy_from_slice(&d_off.to_le_bytes());
        hdr[0x34..0x38].copy_from_slice(&0x2000u32.to_le_bytes());
        hdr[0x38..0x3C].copy_from_slice(&(data.len() as u32).to_le_bytes());
        hdr[0x3C..0x40].copy_from_slice(&0x200u32.to_le_bytes());
        hdr[0x60..0x64].copy_from_slice(&(tc.len() as u32).to_le_bytes());
        hdr[0x64..0x68].copy_from_slice(&(rc.len() as u32).to_le_bytes());
        hdr[0x68..0x6C].copy_from_slice(&(dc.len() as u32).to_le_bytes());
        hdr[0xA0..0xC0].copy_from_slice(&Sha256::digest(&text));
        hdr[0xC0..0xE0].copy_from_slice(&Sha256::digest(&ro));
        hdr[0xE0..0x100].copy_from_slice(&Sha256::digest(&data));

        let mut blob = hdr;
        blob.extend_from_slice(&tc);
        blob.extend_from_slice(&rc);
        blob.extend_from_slice(&dc);
        fs::write(&nso_path, &blob).unwrap();

        let parsed = parse_nso0(&nso_path, true).unwrap();
        assert!(parsed.segments.iter().all(|s| s.hash_valid == Some(true)));

        let (_, _) = convert_to_elf64(&nso_path, &elf_path, 0x7100000000).unwrap();
        let elf = fs::read(&elf_path).unwrap();
        assert_eq!(&elf[0..4], b"\x7fELF");
        assert_eq!(elf[4], 2);
        assert_eq!(read_u16_le(&elf, 0x12), 183);
        assert_eq!(read_u64_le(&elf, 0x18), 0x7100000000);
        let _ = fs::remove_dir_all(&tmp);
    }
}
