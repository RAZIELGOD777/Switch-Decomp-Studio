//! Reading game dumps: .xci (game card) and .nsp (eShop package) files.
//!
//! A dump holds NCA archives encrypted with the console's keys. With the user's own prod.keys we decrypt the
//! program NCA's ExeFS (main, main.npdm, rtld, sdk, subsdk*) to a folder the rest of the studio already reads.
//! No keys ship with the studio: it looks for the user's prod.keys (and title.keys for eShop titles).
//! The program NCA's RomFS (the game's data) is read in place: `RomfsReader` decrypts any range on demand.

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit, KeyIvInit, StreamCipher};
use aes::Aes128;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use xts_mode::Xts128;

type Aes128Ctr = ctr::Ctr128BE<Aes128>;

pub fn is_container(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("xci") | Some("nsp") | Some("nsz") | Some("xcz")
    )
}

// ---------------------------------------------------------------- keys

#[derive(Default)]
pub struct Keys {
    map: HashMap<String, Vec<u8>>,
    title: HashMap<[u8; 16], [u8; 16]>, // rights id -> encrypted title key (title.keys)
    #[allow(dead_code)]
    pub source: PathBuf,
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Where prod.keys usually lives, the user's choice first.
pub fn key_candidates(configured: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if !configured.trim().is_empty() {
        v.push(PathBuf::from(configured.trim()));
    }
    if let Some(h) = dirs_next::home_dir() {
        for rel in [
            ".switch/prod.keys",
            ".local/share/yuzu/keys/prod.keys",
            ".local/share/suyu/keys/prod.keys",
            ".local/share/sudachi/keys/prod.keys",
            ".local/share/citron/keys/prod.keys",
            ".local/share/eden/keys/prod.keys",
            ".config/Ryujinx/system/prod.keys",
            ".var/app/org.yuzu_emu.yuzu/data/yuzu/keys/prod.keys",
            ".var/app/org.ryujinx.Ryujinx/config/Ryujinx/system/prod.keys",
        ] {
            v.push(h.join(rel));
        }
    }
    for p in ["/mnt/6TB/Bios/SWTICH/prod.keys", "/mnt/6TB/Bios/SWITCH/prod.keys"] {
        v.push(PathBuf::from(p));
    }
    v
}

pub fn find_keys(configured: &str) -> Option<PathBuf> {
    key_candidates(configured).into_iter().find(|p| p.is_file())
}

impl Keys {
    pub fn load(prod: &Path) -> Result<Keys, String> {
        let text = fs::read_to_string(prod).map_err(|e| format!("Cannot read {}: {}", prod.display(), e))?;
        let mut k = Keys { source: prod.to_path_buf(), ..Default::default() };
        for line in text.lines() {
            if let Some((name, val)) = line.split_once('=') {
                if let Some(b) = hex_bytes(val) {
                    k.map.insert(name.trim().to_ascii_lowercase(), b);
                }
            }
        }
        if !k.map.contains_key("header_key") {
            return Err(format!("{} has no header_key: is it a prod.keys file?", prod.display()));
        }
        // title.keys next to prod.keys: eShop titles' keys
        if let Ok(t) = fs::read_to_string(prod.with_file_name("title.keys")) {
            for line in t.lines() {
                if let Some((rid, key)) = line.split_once('=') {
                    if let (Some(r), Some(kk)) = (hex_bytes(rid), hex_bytes(key)) {
                        if r.len() == 16 && kk.len() == 16 {
                            k.title.insert(r.try_into().unwrap(), kk.try_into().unwrap());
                        }
                    }
                }
            }
        }
        Ok(k)
    }

    fn get16(&self, name: &str) -> Result<[u8; 16], String> {
        self.map
            .get(name)
            .filter(|v| v.len() == 16)
            .map(|v| v.clone().try_into().unwrap())
            .ok_or_else(|| format!("prod.keys lacks {} (dump keys from a console on newer firmware)", name))
    }
}

fn ecb_decrypt(key: &[u8; 16], data: &[u8; 16]) -> [u8; 16] {
    let c = Aes128::new(GenericArray::from_slice(key));
    let mut b = GenericArray::clone_from_slice(data);
    c.decrypt_block(&mut b);
    b.into()
}

// ---------------------------------------------------------------- file systems (PFS0 / HFS0)

struct Entry {
    name: String,
    offset: u64, // absolute in the dump
    size: u64,
}

fn rd<R: Read + Seek>(f: &mut R, off: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; len];
    f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
    f.read_exact(&mut b).map_err(|e| format!("read at {:#x}: {}", off, e))?;
    Ok(b)
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// PFS0 (NSP, ExeFS) or HFS0 (game card) at `base`, from a header already in memory or read from `f`.
fn parse_fs(hdr: &[u8], base: u64) -> Result<Vec<Entry>, String> {
    let magic = &hdr[0..4];
    let esz = match magic {
        b"PFS0" => 0x18,
        b"HFS0" => 0x40,
        _ => return Err("not a PFS0/HFS0 file system".into()),
    };
    let n = u32le(hdr, 4) as usize;
    let strsz = u32le(hdr, 8) as usize;
    let str_at = 0x10 + n * esz;
    let data_at = (str_at + strsz) as u64;
    if hdr.len() < str_at + strsz {
        return Err("file system header truncated".into());
    }
    let mut v = Vec::new();
    for i in 0..n {
        let e = 0x10 + i * esz;
        let no = str_at + u32le(hdr, e + 16) as usize;
        let end = hdr[no..str_at + strsz].iter().position(|&c| c == 0).map(|p| no + p).unwrap_or(str_at + strsz);
        v.push(Entry {
            name: String::from_utf8_lossy(&hdr[no..end]).into_owned(),
            offset: base + data_at + u64le(hdr, e),
            size: u64le(hdr, e + 8),
        });
    }
    Ok(v)
}

fn read_fs(f: &mut File, base: u64) -> Result<Vec<Entry>, String> {
    let h = rd(f, base, 0x10)?;
    let esz = match &h[0..4] {
        b"PFS0" => 0x18,
        b"HFS0" => 0x40,
        _ => return Err(format!("no PFS0/HFS0 at {:#x}", base)),
    };
    let len = 0x10 + u32le(&h, 4) as usize * esz + u32le(&h, 8) as usize;
    parse_fs(&rd(f, base, len)?, base)
}

// ---------------------------------------------------------------- NCA

struct Section {
    start: u64, // absolute in the dump
    end: u64,
    fs_type: u8, // 0 RomFS, 1 PFS0
    crypt: u8,   // 1 none, 2 XTS, 3 CTR, 4 BKTR
    ctr_hi: [u8; 8],
    pfs0_offset: u64, // within the section
    romfs: Option<(u64, u64)>, // RomFS (IVFC): the data level's offset within the section, and its size
}

struct Nca {
    content_type: u8, // 0 program, 1 meta, 2 control ...
    title_id: u64,
    key: [u8; 16], // section CTR key
    sections: Vec<Section>,
}

fn open_nca(f: &mut File, at: u64, keys: &Keys, tickets: &HashMap<[u8; 16], [u8; 16]>) -> Result<Nca, String> {
    let hk = keys.map.get("header_key").filter(|k| k.len() == 32).ok_or("prod.keys header_key is not 32 bytes")?;
    let mut hdr = rd(f, at, 0xC00)?;
    let xts = Xts128::new(
        Aes128::new(GenericArray::from_slice(&hk[..16])),
        Aes128::new(GenericArray::from_slice(&hk[16..])),
    );
    // Nintendo's XTS: sector numbers as big-endian tweaks
    xts.decrypt_area(&mut hdr, 0x200, 0, |s| (s as u128).to_be_bytes());
    if &hdr[0x200..0x204] != b"NCA3" && &hdr[0x200..0x204] != b"NCA2" {
        return Err("NCA header did not decrypt (wrong header_key, or not an NCA)".into());
    }
    let content_type = hdr[0x205];
    let kgen = hdr[0x206].max(hdr[0x220]);
    let rev = kgen.saturating_sub(1);
    let rights: [u8; 16] = hdr[0x230..0x240].try_into().unwrap();
    let key = if rights.iter().any(|&b| b != 0) {
        let enc = tickets
            .get(&rights)
            .or_else(|| keys.title.get(&rights))
            .ok_or_else(|| format!("no title key for rights ID {} (add its ticket or title.keys)", hex(&rights)))?;
        ecb_decrypt(&keys.get16(&format!("titlekek_{:02x}", rev))?, enc)
    } else {
        let kak_name = ["key_area_key_application", "key_area_key_ocean", "key_area_key_system"]
            [hdr[0x207].min(2) as usize];
        let kak = keys.get16(&format!("{}_{:02x}", kak_name, rev))?;
        ecb_decrypt(&kak, hdr[0x320..0x330].try_into().unwrap()) // key area slot 2: the CTR key
    };
    let mut sections = Vec::new();
    for i in 0..4 {
        let e = 0x240 + i * 0x10;
        let (s, en) = (u32le(&hdr, e) as u64 * 0x200, u32le(&hdr, e + 4) as u64 * 0x200);
        if en <= s {
            continue;
        }
        let fh = &hdr[0x400 + i * 0x200..0x600 + i * 0x200];
        let mut ctr_hi = [0u8; 8];
        for j in 0..8 {
            ctr_hi[j] = fh[0x140 + 7 - j];
        }
        // hierarchical SHA-256 (PFS0): the data layer's offset follows the hash table
        let pfs0_offset = if fh[3] == 2 { u64le(fh, 0x08 + 0x28 + 0x10) } else { 0 };
        // hierarchical integrity (RomFS): IVFC header at 0x08, six levels of 0x18 bytes from 0x18; the last is the data
        let romfs = (fh[2] == 0 && fh[3] == 3 && &fh[0x08..0x0C] == b"IVFC")
            .then(|| (u64le(fh, 0x18 + 5 * 0x18), u64le(fh, 0x18 + 5 * 0x18 + 8)))
            .filter(|&(o, n)| n > 0 && o + n <= en - s);
        sections.push(Section { start: at + s, end: at + en, fs_type: fh[2], crypt: fh[4], ctr_hi, pfs0_offset, romfs });
    }
    Ok(Nca { content_type, title_id: u64le(&hdr, 0x210), key, sections })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

// ---------------------------------------------------------------- dumps

pub struct Extracted {
    pub exefs_dir: PathBuf,
    pub title_id: String,
    pub files: Vec<String>,
}

/// The NCAs (absolute offset, size, name) and tickets in an XCI or NSP.
fn list_ncas(f: &mut File, path: &Path) -> Result<(Vec<Entry>, HashMap<[u8; 16], [u8; 16]>), String> {
    let head = rd(f, 0, 0x200)?;
    let mut tickets = HashMap::new();
    let entries = if &head[0..4] == b"PFS0" {
        let all = read_fs(f, 0)?;
        for t in all.iter().filter(|e| e.name.ends_with(".tik")) {
            let tik = rd(f, t.offset, 0x2C0.min(t.size as usize))?;
            if tik.len() >= 0x2B0 && u32le(&tik, 0) == 0x10004 {
                tickets.insert(tik[0x2A0..0x2B0].try_into().unwrap(), tik[0x180..0x190].try_into().unwrap());
            }
        }
        all
    } else if &head[0x100..0x104] == b"HEAD" {
        let root = read_fs(f, u64le(&head, 0x130))?;
        let secure = root.iter().find(|e| e.name == "secure").ok_or("game card has no secure partition")?;
        read_fs(f, secure.offset)?
    } else {
        return Err(format!(
            "{} is not a readable XCI/NSP (compressed .nsz/.xcz need decompressing first)",
            path.display()
        ));
    };
    let ncas = entries.into_iter().filter(|e| e.name.ends_with(".nca") || e.name.ends_with(".ncz")).collect();
    Ok((ncas, tickets))
}

/// Extract the game's ExeFS from an XCI/NSP into `out_root/<name>/exefs`. Returns where it went.
pub fn extract_exefs(dump: &Path, keys: &Keys, out_root: &Path) -> Result<Extracted, String> {
    let mut f = File::open(dump).map_err(|e| format!("Cannot open {}: {}", dump.display(), e))?;
    let (ncas, tickets) = list_ncas(&mut f, dump)?;
    let mut errors = Vec::new();
    let mut best: Option<(u64, u64, Nca, Vec<Entry>)> = None; // size of main, NCA offset, NCA, ExeFS
    for e in &ncas {
        if e.name.ends_with(".ncz") {
            errors.push(format!("{}: compressed NCZ is not supported", e.name));
            continue;
        }
        let nca = match open_nca(&mut f, e.offset, keys, &tickets) {
            Ok(n) => n,
            Err(err) => {
                errors.push(format!("{}: {}", e.name, err));
                continue;
            }
        };
        if nca.content_type != 0 {
            continue;
        }
        let Some(sec) = nca.sections.iter().find(|s| s.fs_type == 1) else { continue };
        let r = (|| -> Result<Vec<Entry>, String> {
            let h = read_sec(&nca, &mut f, e.offset, sec, sec.pfs0_offset, 0x10)?;
            if &h[0..4] != b"PFS0" {
                return Err("program section is not a PFS0 (wrong key?)".into());
            }
            let len = 0x10 + u32le(&h, 4) as usize * 0x18 + u32le(&h, 8) as usize;
            let hdr = read_sec(&nca, &mut f, e.offset, sec, sec.pfs0_offset, len)?;
            parse_fs(&hdr, sec.pfs0_offset) // offsets relative to the section start
        })();
        match r {
            Ok(list) => {
                if let Some(m) = list.iter().find(|x| x.name == "main") {
                    if best.as_ref().map(|b| m.size > b.0).unwrap_or(true) {
                        best = Some((m.size, e.offset, nca, list));
                    }
                }
            }
            Err(err) => errors.push(format!("{}: {}", e.name, err)),
        }
    }
    let Some((_, base, nca, list)) = best else {
        return Err(if errors.is_empty() {
            "No program NCA with an ExeFS found in this dump".into()
        } else {
            errors.join("\n")
        });
    };
    let title_id = format!("{:016X}", nca.title_id);
    let stem = dump.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let clean: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let dir = out_root.join(format!("{}_{}", clean.trim_matches('_'), title_id)).join("exefs");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let sec = nca.sections.iter().find(|s| s.fs_type == 1).unwrap();
    let mut files = Vec::new();
    for e in &list {
        let mut data = Vec::with_capacity(e.size as usize);
        let mut done = 0u64;
        while done < e.size {
            let chunk = (e.size - done).min(8 << 20) as usize;
            data.extend(read_sec(&nca, &mut f, base, sec, e.offset + done, chunk)?);
            done += chunk as u64;
        }
        fs::write(dir.join(&e.name), &data).map_err(|err| err.to_string())?;
        files.push(e.name.clone());
    }
    Ok(Extracted { exefs_dir: dir, title_id, files })
}

// ---------------------------------------------------------------- RomFS

/// The game's RomFS inside a dump, decrypted on the fly: reads are positional, like a plain image file.
pub struct RomfsReader {
    file: File,
    key: [u8; 16],
    ctr_hi: [u8; 8],
    crypt: u8,
    nca_start: u64,
    data_start: u64, // absolute in the dump
    file_len: u64,
    pub size: u64,
}

impl RomfsReader {
    pub fn read_at(&self, buf: &mut [u8], off: u64) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        if off.checked_add(buf.len() as u64).is_none_or(|e| e > self.size) {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "read past the end of the RomFS"));
        }
        let at = self.data_start + off;
        let a = at & !0xF;
        let pad = (at - a) as usize;
        let n = (pad + buf.len() + 15) & !15;
        let mut b = vec![0u8; n];
        // the 16-byte rounding may pass the end of the file (a trimmed dump): only the asked bytes must exist
        let have = self.file_len.saturating_sub(a).min(n as u64) as usize;
        if have < pad + buf.len() {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the dump is shorter than its RomFS (bad trim?)"));
        }
        self.file.read_exact_at(&mut b[..have], a)?;
        if self.crypt != 1 {
            let mut iv = [0u8; 16];
            iv[..8].copy_from_slice(&self.ctr_hi);
            iv[8..].copy_from_slice(&((a - self.nca_start) >> 4).to_be_bytes());
            let mut c = Aes128Ctr::new(GenericArray::from_slice(&self.key), GenericArray::from_slice(&iv));
            c.apply_keystream(&mut b);
        }
        buf.copy_from_slice(&b[pad..pad + buf.len()]);
        Ok(())
    }
}

/// The largest RomFS of the dump's program NCAs (the game's own data), ready to read.
pub fn open_romfs(dump: &Path, keys: &Keys) -> Result<RomfsReader, String> {
    open_romfs_of(dump, keys, 0)
}

/// The largest RomFS of the dump's NCAs of one content type: 0 program (the game's data), 2 control (title, icons)
pub fn open_romfs_of(dump: &Path, keys: &Keys, content_type: u8) -> Result<RomfsReader, String> {
    let mut f = File::open(dump).map_err(|e| format!("Cannot open {}: {}", dump.display(), e))?;
    let (ncas, tickets) = list_ncas(&mut f, dump)?;
    let mut errors = Vec::new();
    let mut best: Option<RomfsReader> = None;
    for e in &ncas {
        if e.name.ends_with(".ncz") {
            errors.push(format!("{}: compressed NCZ is not supported", e.name));
            continue;
        }
        let nca = match open_nca(&mut f, e.offset, keys, &tickets) {
            Ok(n) => n,
            Err(err) => {
                errors.push(format!("{}: {}", e.name, err));
                continue;
            }
        };
        if nca.content_type != content_type {
            continue;
        }
        for sec in nca.sections.iter().filter(|s| s.fs_type == 0) {
            let Some((off, size)) = sec.romfs else { continue };
            if !matches!(sec.crypt, 1 | 3) {
                errors.push(format!("{}: RomFS encryption type {} is not supported (an update patch?)", e.name, sec.crypt));
                continue;
            }
            if best.as_ref().is_none_or(|b| size > b.size) {
                let file = File::open(dump).map_err(|err| err.to_string())?;
                let file_len = file.metadata().map_err(|err| err.to_string())?.len();
                best = Some(RomfsReader { file, key: nca.key, ctr_hi: sec.ctr_hi, crypt: sec.crypt, nca_start: e.offset, data_start: sec.start + off, file_len, size });
            }
        }
    }
    let r = best.ok_or_else(|| if errors.is_empty() { "This dump has no program RomFS".to_string() } else { errors.join("\n") })?;
    // a RomFS starts with its 0x50-byte header size: anything else means the key was wrong
    let mut h = [0u8; 8];
    r.read_at(&mut h, 0).map_err(|e| e.to_string())?;
    if u64::from_le_bytes(h) != 0x50 {
        return Err("The RomFS did not decrypt (wrong or missing key in prod.keys / title.keys)".into());
    }
    Ok(r)
}

/// open_romfs with the keys from Settings
pub fn open_romfs_with_settings(dump: &Path) -> Result<RomfsReader, String> {
    let settings = crate::config::StudioSettings::load();
    let k = find_keys(&settings.keys_path)
        .ok_or("prod.keys not found: set its location in Settings (your own keys, dumped from your Switch)")?;
    open_romfs(dump, &Keys::load(&k)?)
}

/// Decrypted bytes `off` into a section of the NCA starting at `nca_start`.
fn read_sec(nca: &Nca, f: &mut File, nca_start: u64, sec: &Section, off: u64, len: usize) -> Result<Vec<u8>, String> {
    let a = off & !0xF;
    let pad = (off - a) as usize;
    let n = (pad + len + 15) & !15;
    let at = sec.start + a;
    if at + n as u64 > sec.end + 16 {
        return Err("read past the end of an NCA section".into());
    }
    let mut b = rd(f, at, n)?;
    match sec.crypt {
        1 => {}
        3 | 4 => {
            let mut iv = [0u8; 16];
            iv[..8].copy_from_slice(&sec.ctr_hi);
            iv[8..].copy_from_slice(&((at - nca_start) >> 4).to_be_bytes());
            let mut c = Aes128Ctr::new(GenericArray::from_slice(&nca.key), GenericArray::from_slice(&iv));
            c.apply_keystream(&mut b);
        }
        t => return Err(format!("NCA section encryption type {} is not supported", t)),
    }
    Ok(b[pad..pad + len].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romfs_reads_any_range_of_ctr_data() {
        // an "NCA" at 0x40 in the file whose section data starts at 0x240, encrypted like a real one
        let (key, ctr_hi, nca_start, data_start) = ([7u8; 16], [1, 2, 3, 4, 5, 6, 7, 8], 0x40u64, 0x240u64);
        let plain: Vec<u8> = (0..5000u32).map(|i| (i * 31 % 251) as u8).collect();
        let mut enc = plain.clone();
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&ctr_hi);
        iv[8..].copy_from_slice(&((data_start - nca_start) >> 4).to_be_bytes());
        Aes128Ctr::new(GenericArray::from_slice(&key), GenericArray::from_slice(&iv)).apply_keystream(&mut enc);
        let mut file = vec![0xAAu8; data_start as usize];
        file.extend(&enc);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("dump");
        fs::write(&p, &file).unwrap();
        let r = RomfsReader { file: File::open(&p).unwrap(), key, ctr_hi, crypt: 3, nca_start, data_start, file_len: file.len() as u64, size: plain.len() as u64 };
        for (off, len) in [(0, 16), (3, 1), (15, 2), (17, 1000), (4093, 7), (4990, 10)] {
            let mut b = vec![0u8; len];
            r.read_at(&mut b, off as u64).unwrap();
            assert_eq!(b, plain[off..off + len], "range {off}+{len}");
        }
        assert!(r.read_at(&mut [0u8; 2], 4999).is_err());
    }
}
