use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;
use std::time::Duration;

use purify_shared::StereoConfig;
use purify_shared::updater::{self, VERSION_FILE};

const EXE_NAME: &str = "Purify.exe";
const DLL_NAME: &str = "purify_hook.dll";
const SCRIPTS: [&str; 2] = ["update.ps1", "update.bat"];
const STAGE_DIR: &str = "update-stage";
const OLD_MARK: &str = ".old-";
const MAX_FILE: usize = 32 * 1024 * 1024;
const FIRST_CHECK: Duration = Duration::from_secs(15);
const NEXT_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

pub const AFTER_UPDATE_FLAG: &str = "--after-update";

pub fn start(dir: PathBuf) {
    if !dir.join(SCRIPTS[0]).is_file() {
        return;
    }
    remove_old_files(&dir);
    thread::spawn(move || {
        thread::sleep(FIRST_CHECK);
        loop {
            let allowed = fs::read_to_string(dir.join("purify.ini"))
                .map(|t| StereoConfig::from_ini(&t).auto_update)
                .unwrap_or(true);
            if allowed {
                if let Ok(Some(_)) = run(&dir, updater::APP_VERSION) {
                    let restarted = Command::new(dir.join(EXE_NAME))
                        .arg(AFTER_UPDATE_FLAG)
                        .current_dir(&dir)
                        .spawn();
                    if restarted.is_ok() {
                        process::exit(0);
                    }
                }
            }
            thread::sleep(NEXT_CHECK);
        }
    });
}

pub fn run(dir: &Path, current: &str) -> Result<Option<String>, String> {
    let Some((tag, zip)) = updater::download_newer_release(current)? else {
        return Ok(None);
    };
    let stage = dir.join(STAGE_DIR);
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
    let result = prepare(&zip, &stage, &tag).and_then(|names| install(&stage, dir, &names));
    let _ = fs::remove_dir_all(&stage);
    result?;
    fs::write(dir.join(VERSION_FILE), &tag).map_err(|e| e.to_string())?;
    Ok(Some(tag))
}

fn prepare(zip: &[u8], stage: &Path, tag: &str) -> Result<Vec<&'static str>, String> {
    let mut names = Vec::new();
    for name in [EXE_NAME, DLL_NAME, SCRIPTS[0], SCRIPTS[1]] {
        match unzip(zip, name)? {
            Some(data) => {
                fs::write(stage.join(name), data).map_err(|e| e.to_string())?;
                names.push(name);
            }
            None if SCRIPTS.contains(&name) => {}
            None => return Err(format!("the release does not contain {name}")),
        }
    }
    let out = Command::new(stage.join(EXE_NAME))
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())?;
    let version = String::from_utf8_lossy(&out.stdout);
    if version.split_whitespace().last() != Some(tag) {
        return Err(format!("expected {tag}, the download says {}", version.trim()));
    }
    Ok(names)
}

fn install(stage: &Path, dir: &Path, names: &[&str]) -> Result<(), String> {
    let mark = format!("{OLD_MARK}{}", process::id());
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    for name in names {
        let target = dir.join(name);
        let old = dir.join(format!("{name}{mark}"));
        let moved = !target.exists() || fs::rename(&target, &old).is_ok();
        if moved && fs::rename(stage.join(name), &target).is_ok() {
            done.push((target, old));
            continue;
        }
        if moved && old.exists() {
            let _ = fs::rename(&old, &target);
        }
        for (target, old) in done.iter().rev() {
            let _ = fs::remove_file(target);
            if old.exists() {
                let _ = fs::rename(old, target);
            }
        }
        return Err(format!("could not replace {name}"));
    }
    remove_old_files(dir);
    Ok(())
}

fn remove_old_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = [EXE_NAME, DLL_NAME, SCRIPTS[0], SCRIPTS[1]]
            .iter()
            .any(|n| name.strip_prefix(n).is_some_and(|rest| rest.starts_with(OLD_MARK)));
        if ours {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn number(b: &[u8], at: usize, len: usize) -> Result<usize, String> {
    let bytes = b.get(at..at + len).ok_or("the archive is damaged")?;
    Ok(bytes.iter().rev().fold(0, |n, &v| (n << 8) | v as usize))
}

fn unzip(zip: &[u8], wanted: &str) -> Result<Option<Vec<u8>>, String> {
    let end = (0..zip.len().saturating_sub(21))
        .rev()
        .find(|&i| zip[i..].starts_with(b"PK\x05\x06"))
        .ok_or("the download is not a zip archive")?;
    let mut at = number(zip, end + 16, 4)?;
    for _ in 0..number(zip, end + 10, 2)? {
        if !zip.get(at..).is_some_and(|b| b.starts_with(b"PK\x01\x02")) {
            return Err("the archive is damaged".to_string());
        }
        let method = number(zip, at + 10, 2)?;
        let crc = number(zip, at + 16, 4)? as u32;
        let packed = number(zip, at + 20, 4)?;
        let size = number(zip, at + 24, 4)?;
        let name_len = number(zip, at + 28, 2)?;
        let skip = number(zip, at + 30, 2)? + number(zip, at + 32, 2)?;
        let local = number(zip, at + 42, 4)?;
        let name = zip.get(at + 46..at + 46 + name_len).ok_or("the archive is damaged")?;
        let name = String::from_utf8_lossy(name);
        if name.rsplit(['/', '\\']).next() == Some(wanted) {
            let start = local + 30 + number(zip, local + 26, 2)? + number(zip, local + 28, 2)?;
            let data = zip.get(start..start + packed).ok_or("the archive is damaged")?;
            let out = match method {
                0 => data.to_vec(),
                8 if size <= MAX_FILE => inflate(data, size).ok_or("the archive is damaged")?,
                _ => return Err("the archive is not supported".to_string()),
            };
            if out.len() != size || crc32(&out) != crc {
                return Err("the archive is damaged".to_string());
            }
            return Ok(Some(out));
        }
        at += 46 + name_len + skip;
    }
    Ok(None)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut crc, &b| {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
        crc
    })
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<usize> {
        let mut value = 0;
        for i in 0..count {
            let byte = *self.data.get(self.at >> 3)?;
            value |= ((byte >> (self.at & 7)) as usize & 1) << i;
            self.at += 1;
        }
        Some(value)
    }
}

struct Codes {
    count: [u16; 16],
    symbols: Vec<u16>,
}

impl Codes {
    fn new(lengths: &[u8]) -> Self {
        let mut count = [0u16; 16];
        for &len in lengths {
            count[len as usize] += 1;
        }
        count[0] = 0;
        let mut symbols: Vec<u16> =
            (0..lengths.len() as u16).filter(|&s| lengths[s as usize] != 0).collect();
        symbols.sort_by_key(|&s| (lengths[s as usize], s));
        Self { count, symbols }
    }

    fn read(&self, bits: &mut Bits) -> Option<usize> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = self.count[len] as i32;
            if code - count < first {
                return self.symbols.get((index + code - first) as usize).map(|&s| s as usize);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    const LENGTHS: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const ORDER: [usize; 19] =
        [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    let mut bits = Bits { data, at: 0 };
    let mut out = Vec::with_capacity(size);
    loop {
        let last = bits.take(1)? == 1;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                bits.at = bits.at.next_multiple_of(8);
                let len = bits.take(16)?;
                if bits.take(16)? != len ^ 0xFFFF {
                    return None;
                }
                let start = bits.at >> 3;
                out.extend_from_slice(data.get(start..start + len)?);
                bits.at += len * 8;
                if out.len() > size {
                    return None;
                }
                if last {
                    return Some(out);
                }
                continue;
            }
            1 => {
                let mut lengths = [8u8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                (Codes::new(&lengths), Codes::new(&[5; 30]))
            }
            2 => {
                let literal_count = bits.take(5)? + 257;
                let total = literal_count + bits.take(5)? + 1;
                let mut code_lengths = [0u8; 19];
                for &slot in ORDER.iter().take(bits.take(4)? + 4) {
                    code_lengths[slot] = bits.take(3)? as u8;
                }
                let codes = Codes::new(&code_lengths);
                let mut lengths: Vec<u8> = Vec::with_capacity(total);
                while lengths.len() < total {
                    let (value, repeat) = match codes.read(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        symbol => (symbol as u8, 1),
                    };
                    lengths.resize(lengths.len() + repeat, value);
                }
                if lengths.len() != total {
                    return None;
                }
                (Codes::new(&lengths[..literal_count]), Codes::new(&lengths[literal_count..]))
            }
            _ => return None,
        };
        loop {
            let symbol = literals.read(&mut bits)?;
            if symbol == 256 {
                break;
            }
            if symbol < 256 {
                out.push(symbol as u8);
            } else {
                let i = symbol - 257;
                let extra = if (8..28).contains(&i) { (i - 4) / 4 } else { 0 };
                let len = LENGTHS.get(i)? + bits.take(extra)?;
                let d = distances.read(&mut bits)?;
                if d > 29 {
                    return None;
                }
                let distance = if d < 4 {
                    d + 1
                } else {
                    let extra = d / 2 - 1;
                    ((2 + d % 2) << extra) + 1 + bits.take(extra)?
                };
                let from = out.len().checked_sub(distance)?;
                for k in 0..len {
                    out.push(out[from + k]);
                }
            }
            if out.len() > size {
                return None;
            }
        }
        if last {
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn fixed_and_stored_blocks_unpack() {
        let fixed = [0x4B, 0x4C, 0x84, 0x01, 0x00];
        assert_eq!(inflate(&fixed, 10).unwrap(), b"aaaaaaaaaa");
        let stored = [0x01, 3, 0, 0xFC, 0xFF, b'a', b'b', b'c'];
        assert_eq!(inflate(&stored, 3).unwrap(), b"abc");
        assert!(inflate(&stored[..6], 3).is_none());
        assert!(unzip(b"not a zip", EXE_NAME).is_err());
    }

    #[test]
    fn a_failed_install_puts_the_old_files_back() {
        let root = std::env::temp_dir().join(format!("purify-install-{}", process::id()));
        let stage = root.join("stage");
        fs::create_dir_all(&stage).unwrap();
        fs::write(root.join(EXE_NAME), "old exe").unwrap();
        fs::write(root.join(DLL_NAME), "old dll").unwrap();
        fs::write(stage.join(EXE_NAME), "new exe").unwrap();
        assert!(install(&stage, &root, &[EXE_NAME, DLL_NAME]).is_err());
        assert_eq!(fs::read_to_string(root.join(EXE_NAME)).unwrap(), "old exe");
        assert_eq!(fs::read_to_string(root.join(DLL_NAME)).unwrap(), "old dll");

        fs::write(stage.join(EXE_NAME), "new exe").unwrap();
        fs::write(stage.join(DLL_NAME), "new dll").unwrap();
        install(&stage, &root, &[EXE_NAME, DLL_NAME]).unwrap();
        assert_eq!(fs::read_to_string(root.join(DLL_NAME)).unwrap(), "new dll");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn downloads_and_installs_the_published_release() {
        let Ok(dir) = std::env::var("PURIFY_LIVE_UPDATE_DIR") else { return };
        let dir = PathBuf::from(dir);
        assert_eq!(run(&dir, "99.0.0"), Ok(None));
        let tag = run(&dir, "1.4.0").unwrap().expect("a newer release");
        assert_eq!(fs::read_to_string(dir.join(VERSION_FILE)).unwrap(), tag);
        assert!(updater::installed_newer(&dir, "1.4.0").is_some());
        assert!(updater::installed_newer(&dir, &tag).is_none());
    }
}
