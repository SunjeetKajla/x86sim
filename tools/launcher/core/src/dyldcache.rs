//! The iOS simulator's arm64 dyld shared cache: the main file plus its subcaches (`.01`, ...), each with its own
//! mappings. Images (dylibs) are listed in the main file's header (imagesOffset / imagesCount at 0x1C0).
use crate::macho::{u32le, u64le, AddrSpace, Header, LoadCommand, LoadCommands, LC_DATA_IN_CODE, LC_DYLD_EXPORTS_TRIE, LC_DYLD_INFO, LC_DYLD_INFO_ONLY, LC_DYSYMTAB, LC_FUNCTION_STARTS, LC_SEGMENT_64, LC_SYMTAB, MH_DYLIB_IN_CACHE, N_INDR, N_TYPE};
use anyhow::{bail, Context, Result};
use memmap2::Mmap;
use std::fs::File;
use std::path::{Path, PathBuf};

pub const CACHE_NAME: &str = "dyld_sim_shared_cache_arm64";
/// a real device's (a retail firmware's: dev setup sdks --firmware)
pub const DEVICE_CACHE_NAME: &str = "dyld_shared_cache_arm64e";
/// where the caches of every arm64e device start
pub const DEVICE_BASE: u64 = 0x1_8000_0000;

struct Mapping {
    addr: u64,
    size: u64,
    file: usize,
    fileoff: u64,
}

pub struct Cache {
    pub uuid: [u8; 16],
    files: Vec<Mmap>,
    maps: Vec<Mapping>,
    pub images: Vec<CacheImage>,
}

#[derive(Debug, Clone)]
pub struct CacheImage {
    pub path: String,
    pub addr: u64,
    /// dyld_cache_image_info.modTime / inode: what the file had when the cache was built; 0 in caches whose dylibs
    /// are not expected on disk (Apple's iOS 27 caches, `-dylibs_removed_in_mastering`)
    pub mtime: u64,
    pub inode: u64,
}

/// Numeric subcaches (e.g. .01), excluding the map and atlas sidecars.
pub(crate) fn is_subcache(name: &str) -> bool {
    is_subcache_of(CACHE_NAME, name)
}

/// (a device's cache also has subcaches named for their mappings: .25.dylddata, .26.dyldreadonly, .NN.dyldlinkedit,
/// where the images' LINKEDIT is)
fn is_subcache_of(main: &str, name: &str) -> bool {
    let Some(rest) = name.strip_prefix(main).and_then(|s| s.strip_prefix('.')) else { return false };
    let (n, kind) = rest.split_once('.').unwrap_or((rest, "dyld"));
    !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) && kind.starts_with("dyld")
}

impl Cache {
    pub fn cache_dir(runtime_root: &Path) -> PathBuf {
        runtime_root.join("System/Library/Caches/com.apple.dyld")
    }

    /// A simulator runtime's cache, or a retail firmware's (an iPhone's is in a cryptex, a Watch's and an Apple TV's is not)
    pub fn open(runtime_root: &Path) -> Result<Cache> {
        for device in ["System/Cryptexes/OS", ""].map(|d| Self::cache_dir(&runtime_root.join(d))) {
            if device.join(DEVICE_CACHE_NAME).exists() {
                return Self::open_named(&device, DEVICE_CACHE_NAME);
            }
        }
        Self::open_dir(&Self::cache_dir(runtime_root))
    }

    /// The cache in `dir` (its main file and subcaches)
    pub fn open_dir(dir: &Path) -> Result<Cache> {
        Self::open_named(dir, CACHE_NAME)
    }

    /// The cache in `dir` whose main file is `main`
    pub fn open_named(dir: &Path, main: &str) -> Result<Cache> {
        let mut paths = vec![dir.join(main)];
        let mut subs: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| is_subcache_of(main, n)))
            .collect();
        subs.sort();
        paths.extend(subs);
        let mut files = Vec::new();
        let mut maps = Vec::new();
        for (i, p) in paths.iter().enumerate() {
            let f = File::open(p).with_context(|| format!("opening {}", p.display()))?;
            // SAFETY: read-only mapping of an immutable runtime file
            let m = unsafe { Mmap::map(&f)? };
            if m.len() < 0x200 || &m[..7] != b"dyld_v1" {
                bail!("{} is not a dyld cache", p.display());
            }
            let mo = u32le(&m, 0x10) as usize;
            let mc = u32le(&m, 0x14) as usize;
            for k in 0..mc {
                let e = mo + k * 32;
                maps.push(Mapping { addr: u64le(&m, e), size: u64le(&m, e + 8), fileoff: u64le(&m, e + 16), file: i });
            }
            files.push(m);
        }
        let m0 = &files[0];
        let uuid: [u8; 16] = m0[0x58..0x68].try_into().unwrap();
        let io = u32le(m0, 0x1c0) as usize;
        let ic = u32le(m0, 0x1c4) as usize;
        let images = (0..ic)
            .map(|k| {
                let e = io + k * 32;
                let po = u32le(m0, e + 24) as usize;
                let end = m0[po..].iter().position(|&c| c == 0).unwrap_or(0);
                CacheImage { path: String::from_utf8_lossy(&m0[po..po + end]).into_owned(), addr: u64le(m0, e), mtime: u64le(m0, e + 8), inode: u64le(m0, e + 16) }
            })
            .collect();
        Ok(Cache { uuid, files, maps, images })
    }

    pub fn uuid_hex(&self) -> String {
        crate::hex(&self.uuid)
    }

    /// The image table only lists canonical paths. The dylibs trie also contains install-name
    /// aliases. It uses the export trie encoding, with an image index in place of the flags.
    pub(crate) fn has_dylib_alias(&self, path: &str, target: &str) -> Option<bool> {
        let main = &self.files[0];
        let addr = u64le(main, 0x108); // dyld_cache_header.dylibsTrieAddr
        let size = u64le(main, 0x110);
        addr.checked_add(size)?;
        let trie = self.read(addr, size.try_into().ok()?)?;
        let paths = crate::macho::exports(trie)?;
        let Some((_, index)) = paths.iter().find(|(name, _)| name == path) else { return Some(false) };
        Some(self.images.get(usize::try_from(*index).ok()?)?.path == target)
    }

    /// Each image's __TEXT, which holds its code: (install path, start, end). A dylib's code keeps its offset from the
    /// image's start in every cache built from it, where the cache's UUID and its images' addresses need not (iOS 26.x
    /// caches are built on each machine): shipped training names blocks by image and offset (aot::shipped_texts).
    pub fn texts(&self) -> Vec<(String, u64, u64)> {
        self.images
            .iter()
            .filter_map(|i| {
                let t = self.header(i)?.segments.into_iter().find(|s| s.name == "__TEXT")?;
                Some((i.path.clone(), t.vmaddr, t.vmaddr + t.vmsize))
            })
            .collect()
    }

    pub fn header(&self, img: &CacheImage) -> Option<Header> {
        Header::parse(self.read(img.addr, 0x8000).or_else(|| self.read(img.addr, 0x1000))?)
    }

    /// `img` as a Mach-O file of its own: its segments as the cache has them (pointers in the form they have there), and a
    /// __LINKEDIT with its own symbols, exports and function starts out of the one all images share.
    pub fn extract(&self, img: &CacheImage) -> Result<Vec<u8>> {
        let h = self.header(img).with_context(|| format!("{}: no Mach-O header", img.path))?;
        anyhow::ensure!(
            h.segments.first().is_some_and(|s| s.name == "__TEXT") && h.segments.last().is_some_and(|s| s.name == "__LINKEDIT"),
            "{}: __TEXT is not its first segment, or __LINKEDIT not its last",
            img.path
        );
        let mut out = vec![];
        let mut starts = vec![];
        for s in &h.segments {
            out.resize(out.len().next_multiple_of(0x4000), 0u8);
            starts.push(out.len());
            if s.name != "__LINKEDIT" {
                out.extend_from_slice(self.read(s.vmaddr, s.filesize as usize).with_context(|| format!("{}: {} is not in the cache", img.path, s.name))?);
            }
        }
        let table = |off: u32, len: usize| h.linkedit_addr(off.into()).and_then(|a| self.read(a, len)).unwrap_or_default();
        let set = |out: &mut [u8], at: usize, v: usize| out[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        let add = |out: &mut Vec<u8>, b: &[u8]| {
            out.resize(out.len().next_multiple_of(8), 0);
            out.extend_from_slice(b);
            out.len() - b.len()
        };
        let flags = u32le(&out, 24) & !MH_DYLIB_IN_CACHE;
        set(&mut out, 24, flags as usize);
        let commands: Vec<_> = LoadCommands::new(&out).context("no load commands")?.collect();
        let mut segments = starts.iter().zip(&h.segments);
        let mut linkedit = 0;
        for LoadCommand { off, cmd, .. } in commands {
            // (where a table's offset is, its size right behind, and the size's unit)
            let tables: &[(usize, usize)] = match cmd {
                LC_SEGMENT_64 => {
                    let (&start, seg) = segments.next().context("more segments than before")?;
                    set(&mut out, off + 40, start);
                    set(&mut out, off + 44, 0);
                    for sect in (0..u32le(&out, off + 64) as usize).map(|i| off + 72 + i * 80) {
                        if u32le(&out, sect + 48) != 0 {
                            let at = start + (u64le(&out, sect + 32) - seg.vmaddr) as usize;
                            set(&mut out, sect + 48, at);
                        }
                    }
                    linkedit = off;
                    &[]
                }
                LC_SYMTAB => {
                    let [symbols, n, strings, size] = [8, 12, 16, 20].map(|o| u32le(&out, off + o));
                    let (mut symbols, strings) = (table(symbols, n as usize * 16).to_vec(), table(strings, size as usize));
                    let mut names = vec![0];
                    let mut own = |at: usize| {
                        let name = strings.get(at..).unwrap_or_default();
                        let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(0)];
                        if name.is_empty() {
                            return 0;
                        }
                        names.extend_from_slice(name);
                        names.push(0);
                        names.len() - name.len() - 1
                    };
                    for s in symbols.as_chunks_mut::<16>().0 {
                        let at = own(u32le(s, 0) as usize);
                        set(s, 0, at);
                        if s[4] & N_TYPE == N_INDR {
                            let other = own(u64le(s, 8) as usize); // (another name of the symbol named there)
                            s[8..].copy_from_slice(&(other as u64).to_le_bytes());
                        }
                    }
                    let (at, names_at) = (add(&mut out, &symbols), add(&mut out, &names));
                    for (o, v) in [(8, at), (12, symbols.len() / 16), (16, names_at), (20, names.len())] {
                        set(&mut out, off + o, v);
                    }
                    &[]
                }
                LC_DYSYMTAB => &[(56, 4)],
                LC_DYLD_INFO | LC_DYLD_INFO_ONLY => &[(8, 1), (16, 1), (24, 1), (32, 1), (40, 1)],
                LC_FUNCTION_STARTS | LC_DATA_IN_CODE | LC_DYLD_EXPORTS_TRIE => &[(8, 1)],
                _ => &[],
            };
            for &(field, unit) in tables {
                let b = table(u32le(&out, off + field), u32le(&out, off + field + 4) as usize * unit);
                let at = add(&mut out, b);
                set(&mut out, off + field, if b.is_empty() { 0 } else { at });
                set(&mut out, off + field + 4, b.len() / unit);
            }
        }
        let size = out.len() - starts[starts.len() - 1];
        out[linkedit + 32..linkedit + 40].copy_from_slice(&(size.next_multiple_of(0x4000) as u64).to_le_bytes());
        out[linkedit + 48..linkedit + 56].copy_from_slice(&(size as u64).to_le_bytes());
        Ok(out)
    }
}

impl AddrSpace for Cache {
    fn read(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let m = self.maps.iter().find(|m| addr >= m.addr && addr + len as u64 <= m.addr + m.size)?;
        let o = (m.fileoff + addr - m.addr) as usize;
        self.files[m.file].get(o..o + len)
    }
}

#[cfg(test)]
mod extract_tests {
    use super::*;

    /// A cache of one image whose tables lie in the middle of a __LINKEDIT it shares with others
    #[test]
    fn an_extracted_image_has_its_own_linkedit() {
        const BASE: u64 = 0x1_c000_0000;
        let mut b = vec![0u8; 0x3000];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        let words = |v: &[u32]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let longs = |v: &[u64]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        put(0, b"dyld_v1   arm64");
        put(0x10, &words(&[0x200, 1]));
        put(0x1c0, &words(&[0x240, 1]));
        put(0x200, &longs(&[BASE, 0x3000, 0]));
        put(0x240, &longs(&[BASE + 0x1000, 0, 0, 0x260]));
        put(0x260, b"/a.framework/a\0");
        // the image: header, __TEXT with a section, __LINKEDIT, LC_SYMTAB, LC_FUNCTION_STARTS
        let segment = |name: &[u8], sects: u32, place: [u64; 4]| [words(&[LC_SEGMENT_64, 72 + 80 * sects]), [name, &vec![0; 16 - name.len()]].concat(), longs(&place), words(&[5, 5, sects, 0])].concat();
        let section = [b"__text\0\0\0\0\0\0\0\0\0\0__TEXT\0\0\0\0\0\0\0\0\0\0".to_vec(), longs(&[BASE + 0x1800, 8]), words(&[0x1800, 2, 0, 0, 0, 0, 0, 0])].concat();
        let commands = [
            segment(b"__TEXT", 1, [BASE + 0x1000, 0x1000, 0x1000, 0x1000]),
            section,
            segment(b"__LINKEDIT", 0, [BASE + 0x2000, 0x1000, 0x2000, 0x1000]),
            words(&[LC_SYMTAB, 24, 0x2100, 2, 0x2800, 0x80]),
            words(&[LC_FUNCTION_STARTS, 16, 0x2200, 4]),
        ]
        .concat();
        put(0x1000, &words(&[crate::macho::MH_MAGIC_64, crate::macho::CPU_TYPE_ARM64, 0, 6, 4, commands.len() as u32, MH_DYLIB_IN_CACHE | 1, 0]));
        put(0x1020, &commands);
        put(0x1800, b"the code");
        put(0x2100, &[words(&[0x40, 0x010f]), longs(&[BASE + 0x1800]), words(&[0x48, 0x000b]), longs(&[0x50])].concat());
        put(0x2200, &[1, 2, 3, 0]);
        put(0x2840, b"_first\0\0_second\0_third\0");
        let dir = std::env::temp_dir().join(format!("x86sim-extract-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(CACHE_NAME), &b).unwrap();
        let cache = Cache::open_dir(&dir).unwrap();
        let out = cache.extract(&cache.images[0]).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let h = Header::parse(&out).unwrap();
        assert_eq!(u32le(&out, 24), 1);
        assert_eq!(h.segments.iter().map(|s| (s.fileoff, s.filesize)).collect::<Vec<_>>(), [(0, 0x1000), (0x4000, (out.len() - 0x4000) as u64)]);
        assert_eq!(u32le(&out, 32 + 72 + 48), 0x800);
        assert_eq!(out[0x800..0x808], *b"the code");
        let (symbols, n, strings, size) = h.symtab.unwrap();
        let name = |at: usize| out[strings as usize + at..].split(|&c| c == 0).next().unwrap();
        let symbol = |i: usize| (u32le(&out, symbols as usize + 16 * i) as usize, u64le(&out, symbols as usize + 16 * i + 8));
        assert!(n == 2 && (strings + size) as usize <= out.len());
        assert_eq!((name(symbol(0).0), symbol(0).1), (&b"_first"[..], BASE + 0x1800));
        assert_eq!((name(symbol(1).0), name(symbol(1).1 as usize)), (&b"_second"[..], &b"_third"[..]));
        let (at, len) = h.function_starts.unwrap();
        assert_eq!(out[at as usize..][..len as usize], [1, 2, 3, 0]);
    }
}
