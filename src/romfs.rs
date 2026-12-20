//! Read-only Switch RomFS reader for plain images, homebrew NRO assets and game dumps (.xci / .nsp, decrypted
//! on the fly with the user's keys).
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};
type Result<T> = io::Result<T>;
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s.into())
}
fn u32_at(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], p: usize) -> u64 {
    u64::from_le_bytes(b[p..p + 8].try_into().unwrap())
}
const END: u32 = u32::MAX;

/// Where the image's bytes come from: a plain file, or a dump's RomFS decrypted on the fly
pub trait Src: Send + Sync {
    fn pread(&self, buf: &mut [u8], off: u64) -> Result<()>;
}
impl Src for File {
    fn pread(&self, buf: &mut [u8], off: u64) -> Result<()> {
        crate::plat::read_exact_at(self, buf, off)
    }
}
impl Src for crate::nx_container::RomfsReader {
    fn pread(&self, buf: &mut [u8], off: u64) -> Result<()> {
        self.read_at(buf, off)
    }
}
fn is_dump(path: &Path) -> bool {
    crate::nx_container::is_container(path)
}

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub bytes: AtomicU64,
    pub files: AtomicU64,
}
impl Progress {
    fn check(&self) -> Result<()> {
        if self.cancel.load(Relaxed) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Extraction cancelled.",
            ))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
struct Region {
    start: u64,
    len: u64,
}
impl Region {
    fn part(self, off: u64, len: u64) -> Result<Self> {
        if off > self.len || len > self.len - off {
            return Err(bad("Truncated image or invalid RomFS offset."));
        }
        Ok(Self {
            start: self.start + off,
            len,
        })
    }
    fn read<const N: usize>(self, f: &dyn Src, off: u64) -> Result<[u8; N]> {
        let mut buf = [0; N];
        f.pread(&mut buf, self.part(off, N as u64)?.start)?;
        Ok(buf)
    }
    fn intersects(self, b: Self) -> bool {
        self.len != 0
            && b.len != 0
            && self.start < b.start + b.len
            && b.start < self.start + self.len
    }
    fn name(self, f: &dyn Src, off: u64, len: u32) -> Result<String> {
        if len == 0 || len > 255 {
            return Err(bad("Invalid RomFS name length."));
        }
        let mut bytes = vec![0; len as usize];
        f.pread(&mut bytes, self.part(off, len as u64)?.start)?;
        let name = String::from_utf8(bytes).map_err(|_| bad("Invalid UTF-8 filename."))?;
        if name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            return Err(bad("Unsafe path component in RomFS."));
        }
        Ok(name)
    }
}

fn locate(f: &File, path: &Path) -> Result<(Region, &'static str)> {
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(bad("Choose a regular RomFS image or homebrew NRO."));
    }
    let whole = Region {
        start: 0,
        len: meta.len(),
    };
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "nca" | "nsz" | "xcz") {
        return Err(bad("Compressed dumps and loose NCAs are not supported: choose the .xci / .nsp, or a plain RomFS image."));
    }
    let h = whole.read::<0x20>(f, 0)?;
    if u64_at(&h, 0) == 0x50 {
        return Ok((whole, "Switch RomFS"));
    }
    if &h[16..20] == b"NRO0" {
        let n = u32_at(&h, 0x18) as u64;
        if n < 0x80 || n > whole.len {
            return Err(bad("Invalid NRO size."));
        }
        let assets = whole.part(n, whole.len - n)?;
        let missing = || bad("This homebrew NRO has no embedded RomFS.");
        if assets.len < 0x38 {
            return Err(missing());
        }
        let a = assets.read::<0x38>(f, 0)?;
        if &a[..4] != b"ASET" || u64_at(&a, 0x30) == 0 {
            return Err(missing());
        }
        let offset = u64_at(&a, 0x28);
        if offset < 0x38 {
            return Err(bad("Invalid NRO asset offset."));
        }
        return Ok((
            assets.part(offset, u64_at(&a, 0x30))?,
            "NRO · embedded RomFS",
        ));
    }
    if &h[..4] == b"NSO0" {
        return Err(bad(
            "This is ExeFS code. Game assets require a separate RomFS.",
        ));
    }
    Err(bad(
        "Unsupported input. Select a plain Switch RomFS image or an NRO with embedded RomFS.",
    ))
}

struct Entry {
    path: PathBuf,
    data: Option<Region>,
}
pub struct Image {
    file: File, // the input as chosen: checked for changes before extracting
    src: Box<dyn Src>,
    meta: fs::Metadata,
    entries: Vec<Entry>,
    pub kind: &'static str,
    pub files: u64,
    pub bytes: u64,
}
impl Image {
    pub fn pack_names(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| {
                e.data.is_some_and(|r| r.len >= 20) && e.path.parent() == Some(Path::new("Pack"))
            })
            .filter_map(|e| Some(e.path.file_name()?.to_str()?.to_owned()))
            .collect()
    }
    pub fn dirs(&self) -> u64 {
        self.entries.len() as u64 - self.files
    }
    pub fn sample(&self) -> impl Iterator<Item = &Path> {
        self.entries.iter().take(6).map(|e| e.path.as_path())
    }
    pub fn open(path: &Path, p: &Progress) -> Result<Self> {
        if !path.is_file() {
            return Err(bad("Choose a regular file."));
        }
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let (src, image, kind): (Box<dyn Src>, Region, &'static str) = if is_dump(path) {
            let r = crate::nx_container::open_romfs_with_settings(path).map_err(bad)?;
            let len = r.size;
            (Box::new(r), Region { start: 0, len }, "Game dump · RomFS decrypted with your keys")
        } else {
            let (image, kind) = locate(&file, path)?;
            (Box::new(file.try_clone()?), image, kind)
        };
        Self::parse(file, meta, src, image, kind, p)
    }

    /// a dump's control data (control.nacp, icon_*.dat): the game's title, publisher, version and icons
    pub fn open_control(path: &Path, keys: &crate::nx_container::Keys) -> Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let r = crate::nx_container::open_romfs_of(path, keys, 2).map_err(bad)?;
        let len = r.size;
        Self::parse(file, meta, Box::new(r), Region { start: 0, len }, "Game dump · control data", &Progress::default())
    }

    /// one file's bytes (small files: the whole file is read)
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let r = self.entries.iter().find(|e| e.path == Path::new(name))?.data?;
        if r.len > 64 << 20 {
            return None;
        }
        let mut b = vec![0; r.len as usize];
        self.src.pread(&mut b, r.start).ok()?;
        Some(b)
    }

    pub fn names(&self) -> impl Iterator<Item = &Path> {
        self.entries.iter().filter(|e| e.data.is_some()).map(|e| e.path.as_path())
    }

    fn parse(file: File, meta: fs::Metadata, src: Box<dyn Src>, image: Region, kind: &'static str, p: &Progress) -> Result<Self> {
        let src_ref: &dyn Src = &*src;
        let h = image.read::<0x50>(src_ref, 0)?;
        if u64_at(&h, 0) != 80 {
            return Err(bad("Invalid RomFS header."));
        }
        let mut tables = vec![image.part(0, 80)?];
        for i in [8, 24, 40, 56] {
            let table = image.part(u64_at(&h, i), u64_at(&h, i + 8))?;
            if tables.iter().any(|t| t.intersects(table)) {
                return Err(bad("Overlapping RomFS tables."));
            }
            tables.push(table);
        }
        let (dirs, files) = (tables[2], tables[4]);
        let origin = u64_at(&h, 72);
        if origin < 80 || origin > image.len {
            return Err(bad("Invalid RomFS data offset."));
        }
        let data = image.part(origin, image.len - origin)?;
        let root = dirs.read::<24>(src_ref, 0)?;
        if u32_at(&root, 20) != 0 || u32_at(&root, 4) != END {
            return Err(bad("Invalid RomFS root."));
        }
        let mut pending = vec![(0, PathBuf::new(), u32_at(&root, 8), u32_at(&root, 12))];
        let mut visited = HashSet::new();
        let mut names = HashSet::new();
        let mut entries = Vec::new();
        let mut count = 0;
        let mut total = 0u64;
        let mut paths = 0usize;
        while let Some((parent, base, child, first)) = pending.pop() {
            for (is_file, table, mut index) in [(false, dirs, child), (true, files, first)] {
                while index != END {
                    p.check()?;
                    if !index.is_multiple_of(4)
                        || (!is_file && index == 0)
                        || !visited.insert((is_file, index))
                    {
                        return Err(bad("Invalid or cyclic RomFS entry."));
                    }
                    let off = index as u64;
                    let common = table.read::<8>(src_ref, off)?;
                    if u32_at(&common, 0) != parent {
                        return Err(bad("Incorrect RomFS parent."));
                    }
                    let (name, region, children) = if is_file {
                        let e = table.read::<32>(src_ref, off)?;
                        let r = data.part(u64_at(&e, 8), u64_at(&e, 16))?;
                        if tables.iter().any(|t| t.intersects(r)) || r.len > image.len - total {
                            return Err(bad("Invalid RomFS file extent."));
                        }
                        count += 1;
                        total += r.len;
                        (table.name(src_ref, off + 32, u32_at(&e, 28))?, Some(r), None)
                    } else {
                        let e = table.read::<24>(src_ref, off)?;
                        (
                            table.name(src_ref, off + 24, u32_at(&e, 20))?,
                            None,
                            Some((u32_at(&e, 8), u32_at(&e, 12))),
                        )
                    };
                    let path = base.join(name);
                    paths += path.as_os_str().len();
                    if entries.len() >= 1_000_000
                        || paths > 128 * 1024 * 1024
                        || path.as_os_str().len() > 3950
                    {
                        return Err(bad("RomFS file list exceeds the extractor limits."));
                    }
                    if !names.insert(path.clone()) {
                        return Err(bad("Duplicate RomFS path."));
                    }
                    if let Some((d, f)) = children {
                        pending.push((index, path.clone(), d, f));
                    }
                    entries.push(Entry { path, data: region });
                    index = u32_at(&common, 4);
                }
            }
        }
        if count == 0 {
            return Err(bad("No files found in this RomFS."));
        }
        Ok(Self {
            file,
            src,
            meta,
            entries,
            kind,
            bytes: total,
            files: count,
        })
    }
    fn unchanged(&self) -> Result<()> {
        let now = self.file.metadata()?;
        if now.len() != self.meta.len() || now.modified()? != self.meta.modified()? {
            return Err(bad("The input changed. Open it again."));
        }
        Ok(())
    }
    pub fn extract(&self, dest: &Path, p: &Progress) -> Result<()> {
        self.unchanged()?;
        p.check()?;
        if dest.symlink_metadata().is_ok() {
            return Err(bad(format!(
                "{} already exists. Choose another destination.",
                dest.display()
            )));
        }
        let parent = dest
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if dest.file_name().is_none() {
            return Err(bad("Choose a new output folder."));
        }
        fs::create_dir_all(parent)?;
        let staging = tempfile::Builder::new()
            .prefix(".romfs-")
            .tempdir_in(parent)?;
        let mut buf = vec![0; 1024 * 1024];
        for entry in &self.entries {
            p.check()?;
            let path = staging.path().join(&entry.path);
            let Some(r) = entry.data else {
                fs::create_dir(path)?;
                continue;
            };
            let mut out = File::create_new(&path)?;
            let mut cursor = 0;
            while cursor < r.len {
                p.check()?;
                let n = (r.len - cursor).min(buf.len() as u64) as usize;
                self.src.pread(&mut buf[..n], r.start + cursor)?;
                out.write_all(&buf[..n])?;
                cursor += n as u64;
                p.bytes.fetch_add(n as u64, Relaxed);
            }
            out.flush()?;
            p.files.fetch_add(1, Relaxed);
        }
        self.unchanged()?;
        p.check()?;
        #[cfg(unix)]
        {
            use rustix::fs::{renameat_with, RenameFlags, CWD};
            renameat_with(CWD, staging.path(), CWD, dest, RenameFlags::NOREPLACE)?;
        }
        #[cfg(not(unix))]
        {
            if dest.exists() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(staging.path(), dest)?;
        }
        let _ = staging.keep();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> Vec<u8> {
        // Header, hash buckets, one directory, one file, and a 5-byte payload.
        let mut b = vec![0u8; 517];
        for (out, x) in b
            .chunks_mut(8)
            .zip([80u64, 80, 12, 92, 24, 116, 12, 128, 36, 512])
        {
            out.copy_from_slice(&x.to_le_bytes());
        }
        b[80..92].fill(255);
        b[116..128].fill(255);
        b[96..104].fill(255);
        b[108..112].fill(255);
        b[132..136].fill(255);
        b[144] = 5;
        b[152..156].fill(255);
        b[156] = 4;
        b[160..164].copy_from_slice(b"test");
        b[512..].copy_from_slice(b"hello");
        b
    }
    #[test]
    fn raw_and_embedded_preserve_existing_output() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("image");
        let dest = root.path().join("romfs");
        let mut nro = vec![0; 192];
        nro[16..20].copy_from_slice(b"NRO0");
        nro[24] = 128;
        nro[128..132].copy_from_slice(b"ASET");
        nro[168] = 64;
        nro[176..184].copy_from_slice(&517u64.to_le_bytes());
        nro.extend(image());
        for (i, b) in [image(), nro].iter().enumerate() {
            fs::write(&p, b).unwrap();
            let progress = Progress::default();
            let img = Image::open(&p, &progress).unwrap();
            assert_eq!((img.files, img.bytes), (1, 5));
            let out = dest.join(i.to_string());
            img.extract(&out, &progress).unwrap();
            assert_eq!(fs::read(out.join("test")).unwrap(), b"hello");
            assert_eq!(progress.bytes.load(Relaxed), 5);
            assert!(img.extract(&out, &progress).is_err());
        }
    }
    #[test]
    fn rejects_bad_offsets_names_and_cycles() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("image");
        for (pos, value) in [
            (160, *b"../a"),
            (132, [0; 4]),
            (136, [255; 4]),
            (156, [255; 4]),
        ] {
            let mut b = image();
            b[pos..pos + 4].copy_from_slice(&value);
            fs::write(&p, b).unwrap();
            assert!(Image::open(&p, &Progress::default()).is_err());
        }
    }
    #[test]
    fn cancel_or_changed_source_never_publishes() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("image");
        let out = root.path().join("dest");
        fs::write(&p, image()).unwrap();
        let progress = Progress::default();
        let img = Image::open(&p, &progress).unwrap();
        progress.cancel.store(true, Relaxed);
        assert!(img.extract(&out, &progress).is_err());
        progress.cancel.store(false, Relaxed);
        fs::write(&p, b"short").unwrap();
        assert!(img.extract(&out, &progress).is_err());
        assert!(!out.exists());
    }
}
