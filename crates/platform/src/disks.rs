//! Every file on the disks of this computer, by name. The list is read once and then kept fresh from the journal in which
//! NTFS writes down each change. An administrator reads the table of the disk; anybody else walks through the folders and sees
//! what they may see. Nothing but names is read, nothing is written, and no disk is held open.
use crate::files::Hit;
use smooth_core::names::{fits, Names};
use smooth_core::search::other_layout;
use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::IO::DeviceIoControl;

/// The journal of a busy disk goes back some hours, so a look now and then is enough, and a search always looks.
const LOOK: Duration = Duration::from_secs(30 * 60);
/// A disk without a journal is read again when somebody searches, but not more often than this.
const AGAIN: Duration = Duration::from_secs(3600);
/// Not everything at once when Windows starts.
const CALM: Duration = Duration::from_secs(5);
const ROOT: u64 = 5 << 48 | 5;
/// Created, deleted, renamed.
const REASONS: u32 = USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME | USN_REASON_RENAME_NEW_NAME;

struct Disk {
    letter: char,
    names: Names,
    /// Which journal, and how far it has been read.
    journal: Option<(u64, i64)>,
    read: Instant,
    stale: bool,
}
struct Keeper {
    disks: Vec<Disk>,
    on: bool,
    runs: bool,
}
static KEEPER: Mutex<Keeper> = Mutex::new(Keeper { disks: vec![], on: false, runs: false });
static WAKE: Condvar = Condvar::new();

fn keeper() -> MutexGuard<'static, Keeper> {
    KEEPER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Begin to keep the names, or forget them.
pub fn keep(on: bool) {
    let mut k = keeper();
    k.on = on;
    if on && !k.runs {
        k.runs = true;
        crate::util::thread("disks", run);
    }
    WAKE.notify_all();
}
fn run() {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
    let mut k = WAKE.wait_timeout_while(keeper(), CALM, |k| k.on).unwrap_or_else(|e| e.into_inner()).0;
    while k.on {
        let there = crate::stats::fixed();
        k.disks.retain_mut(|d| there.contains(&d.letter) && (d.journal.is_none() || d.look()) && !d.stale);
        let new: Vec<char> = there.into_iter().filter(|l| !k.disks.iter().any(|d| d.letter == *l)).collect();
        // The rest can be searched while one is read.
        drop(k);
        for letter in new {
            let d = Disk::read(letter);
            let mut k = keeper();
            if k.on {
                k.disks.extend(d);
            }
        }
        crate::util::give_back();
        k = WAKE.wait_timeout_while(keeper(), LOOK, |k| k.on && !k.disks.iter().any(|d| d.stale)).unwrap_or_else(|e| e.into_inner()).0;
    }
    k.disks = vec![];
    k.runs = false;
}

/// The best files and folders for a query, `None` while nothing has been read. Ends early when `wanted` says no.
pub fn find(query: &str, max: usize, wanted: &dyn Fn() -> bool) -> Option<Vec<Hit>> {
    let mut k = keeper();
    if k.disks.is_empty() || !wanted() {
        return None;
    }
    for d in &mut k.disks {
        if d.journal.is_some() && !d.look() || d.journal.is_none() && d.read.elapsed() > AGAIN {
            d.stale = true;
            WAKE.notify_all();
        }
    }
    // Some may be gone or of no use, so there are more than asked for.
    let all = |q: &str| k.disks.iter().flat_map(|d| d.names.find(q, max * 4).into_iter().map(|(id, s)| (d.letter, id, s))).collect::<Vec<_>>();
    let (mut q, mut v) = (query.to_string(), all(query));
    if v.is_empty() && query.chars().count() >= 3 {
        q = other_layout(query).unwrap_or_default();
        v = all(&q);
    }
    drop(k);
    let mut roots = HashMap::new();
    let mut hits: Vec<(i32, Hit)> = v
        .into_iter()
        .filter_map(|(letter, id, s)| {
            let root = roots.entry(letter).or_insert_with(|| Handle::open(&format!("{letter}:\\"), 0).ok()).as_ref()?;
            let (path, folder, days) = root.by_id(id)?;
            let name = path.rsplit('\\').next()?.to_string();
            let use_ = fits(&q, &name) && !OF_NO_USE.iter().any(|p| path.contains(p));
            use_.then(|| (s + if days < 30 { 240 - days * 4 } else { 0 }, Hit { name, path, folder, score: 0 }))
        })
        .collect();
    hits.sort_by_key(|h| -h.0);
    // Below everything else that can be found, the search in the web and what is alike but for a slip too.
    Some(hits.into_iter().zip((-40..0).rev()).take(max).map(|((_, h), score)| Hit { score, ..h }).collect())
}
/// Shortcuts to apps are found as apps, and nobody means the wastebasket.
const OF_NO_USE: [&str; 4] = [r"\Start Menu\", r":\$Recycle.Bin\", r":\$Extend\", r":\System Volume Information\"];

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
const SHARE: FILE_SHARE_MODE = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
impl Handle {
    fn open(path: &str, access: u32) -> Result<Handle> {
        unsafe { CreateFileW(&HSTRING::from(path), access, SHARE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, None) }.map(Handle)
    }
    /// The disk itself for an administrator, or else its topmost folder, which is enough for less.
    fn volume(letter: char) -> Result<(Handle, bool)> {
        match Handle::open(&format!("\\\\.\\{letter}:"), GENERIC_READ.0) {
            Ok(h) => Ok((h, true)),
            Err(_) => Ok((Handle::open(&format!("{letter}:\\"), 0)?, false)),
        }
    }
    fn ask<T>(&self, code: u32, question: Option<&T>, answer: &mut [u64]) -> Result<usize> {
        let mut got = 0;
        let size = question.map_or(0, |_| size_of::<T>() as u32);
        unsafe { DeviceIoControl(self.0, code, question.map(|q| q as *const T as _), size, Some(answer.as_mut_ptr() as _), size_of_val(answer) as u32, Some(&mut got), None)? };
        Ok(got as usize)
    }
    /// The number of the journal and its end; `None` if this disk keeps none. Fails if it is not NTFS.
    fn journal(&self) -> Result<Option<(u64, i64)>> {
        let mut b = [0u64; 10];
        match self.ask::<()>(FSCTL_QUERY_USN_JOURNAL, None, &mut b) {
            Ok(_) => Ok(Some((b[0], b[2] as i64))),
            Err(e) if e.code() == ERROR_JOURNAL_NOT_ACTIVE.to_hresult() => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// Where a file is, whether it is a folder, and how many days ago it was changed.
    fn by_id(&self, id: u64) -> Option<(String, bool, i32)> {
        let what = FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: FileIdType, Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 } };
        unsafe {
            let h = Handle(OpenFileById(self.0, &what, FILE_READ_ATTRIBUTES.0, SHARE, None, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).ok()?);
            let mut b = vec![0u16; 1024];
            let mut n = GetFinalPathNameByHandleW(h.0, &mut b, FILE_NAME_NORMALIZED) as usize;
            if n > b.len() {
                b.resize(n, 0);
                n = GetFinalPathNameByHandleW(h.0, &mut b, FILE_NAME_NORMALIZED) as usize;
            }
            let path = String::from_utf16_lossy(b.get(..n)?);
            let mut i = BY_HANDLE_FILE_INFORMATION::default();
            GetFileInformationByHandle(h.0, &mut i).ok()?;
            let ticks = |t: FILETIME| (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64;
            let now = ticks(windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime());
            let days = ((now - ticks(i.ftLastWriteTime)) / 864_000_000_000).clamp(0, 100_000) as i32;
            Some((path.strip_prefix(r"\\?\")?.to_string(), i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0, days))
        }
    }
}

/// The records in an answer of `n` bytes. The first eight say where to go on.
fn records(b: &[u64], n: usize, mut each: impl FnMut(&USN_RECORD_V2, &[u16])) {
    let base = b.as_ptr() as *const u8;
    let mut at = 8;
    while at + size_of::<USN_RECORD_V2>() <= n {
        let r = unsafe { &*(base.add(at) as *const USN_RECORD_V2) };
        let (from, long) = (at + r.FileNameOffset as usize, r.FileNameLength as usize);
        if r.RecordLength == 0 || at + r.RecordLength as usize > n || from + long > n {
            return;
        }
        if r.MajorVersion == 2 {
            each(r, unsafe { std::slice::from_raw_parts(base.add(from) as *const u16, long / 2) });
        }
        at += r.RecordLength as usize;
    }
}

impl Disk {
    /// `None` for anything but NTFS.
    fn read(letter: char) -> Option<Disk> {
        // Others number their files in other ways, and a drive in the cloud must not be walked through.
        let mut kind = [0u16; 16];
        unsafe { GetVolumeInformationW(&HSTRING::from(format!("{letter}:\\")), None, None, None, None, Some(&mut kind)).ok()? };
        if crate::util::text(&kind) != "NTFS" {
            return None;
        }
        let (vol, table) = Handle::volume(letter).ok()?;
        // Asked first, so that what changes in the meantime is not missed.
        let journal = vol.journal().ok()?;
        let mut names = Names::default();
        if !table || !from_table(&vol, &mut names) {
            names = from_folders(letter);
        }
        names.read();
        Some(Disk { letter, names, journal, read: Instant::now(), stale: false })
    }
    /// Read what has changed. `false` if that is no longer possible, or not worth it.
    fn look(&mut self) -> bool {
        self.changes().is_some() && !self.names.worn()
    }
    fn changes(&mut self) -> Option<()> {
        let (vol, table) = Handle::volume(self.letter).ok()?;
        let (id, next) = self.journal?;
        let (now, end) = vol.journal().ok()??;
        if now != id {
            return None;
        }
        if next == end {
            return Some(());
        }
        let code = if table { FSCTL_READ_USN_JOURNAL } else { FSCTL_READ_UNPRIVILEGED_USN_JOURNAL };
        let mut from = READ_USN_JOURNAL_DATA_V0 { StartUsn: next, ReasonMask: REASONS, ReturnOnlyOnClose: 0, Timeout: 0, BytesToWaitFor: 0, UsnJournalID: id };
        let mut b = vec![0u64; 1 << 15];
        // Most of what is created is deleted a moment later, so only the last word on each file counts.
        let mut last: HashMap<u64, (u64, Option<String>, bool)> = HashMap::new();
        while from.StartUsn < end {
            let n = vol.ask(code, Some(&from), &mut b).ok()?;
            records(&b, n, |r, name| {
                let (gone, old) = (r.Reason & USN_REASON_FILE_DELETE != 0, r.Reason & USN_REASON_RENAME_OLD_NAME != 0 && r.Reason & USN_REASON_RENAME_NEW_NAME == 0);
                if gone || !old {
                    let name = (!gone).then(|| String::from_utf16_lossy(name));
                    last.insert(r.FileReferenceNumber, (r.ParentFileReferenceNumber, name, r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0));
                }
            });
            if b[0] as i64 <= from.StartUsn {
                break;
            }
            from.StartUsn = b[0] as i64;
        }
        // The place of a deleted file may belong to another one by now, so those go first.
        last.iter().filter(|l| l.1 .1.is_none()).for_each(|l| self.names.remove(*l.0));
        for (id, (parent, name, dir)) in last {
            match name {
                None => {}
                // Without the rights of an administrator the journal leaves out the names.
                Some(n) if n.is_empty() => match vol.by_id(id) {
                    Some((path, dir, _)) => self.names.put(id, parent, path.rsplit('\\').next().unwrap_or_default(), dir),
                    None => self.names.remove(id),
                },
                Some(n) => self.names.put(id, parent, &n, dir),
            }
        }
        self.journal = Some((id, from.StartUsn));
        Some(())
    }
}

/// `false` if the disk does not let us.
fn from_table(vol: &Handle, names: &mut Names) -> bool {
    let mut from = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: i64::MAX };
    let mut b = vec![0u64; 1 << 15];
    loop {
        match vol.ask(FSCTL_ENUM_USN_DATA, Some(&from), &mut b) {
            Ok(n) => records(&b, n, |r, name| names.put(r.FileReferenceNumber, r.ParentFileReferenceNumber, &String::from_utf16_lossy(name), r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0)),
            Err(e) => return e.code() == ERROR_HANDLE_EOF.to_hresult(),
        }
        from.StartFileReferenceNumber = b[0];
    }
}

/// Folders still to be looked into, how many are being looked into, and the names so far.
type Walk = (Vec<(String, u64)>, usize, Names);
fn from_folders(letter: char) -> Names {
    let walk: Mutex<Walk> = Mutex::new((vec![(format!("\\\\?\\{letter}:\\"), ROOT)], 0, Names::default()));
    let more = Condvar::new();
    let work = || {
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
        let mut b = vec![0u64; 1 << 13];
        let mut w = walk.lock().unwrap();
        loop {
            let Some((dir, id)) = w.0.pop() else {
                if w.1 == 0 {
                    more.notify_all();
                    return;
                }
                w = more.wait(w).unwrap();
                continue;
            };
            w.1 += 1;
            drop(w);
            let found = list(&dir, &mut b);
            w = walk.lock().unwrap();
            for (child, name, attributes) in found {
                let folder = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
                w.2.put(child, id, &name, folder);
                // A link leads elsewhere, maybe back here.
                if folder && attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
                    w.0.push((format!("{dir}{name}\\"), child));
                }
            }
            w.1 -= 1;
            more.notify_all();
        }
    };
    std::thread::scope(|s| (0..4).for_each(|_| drop(s.spawn(work))));
    walk.into_inner().unwrap().2
}
/// What is in a folder: number, name, attributes.
fn list(dir: &str, b: &mut [u64]) -> Vec<(u64, String, u32)> {
    let mut v = vec![];
    let Ok(h) = Handle::open(dir, FILE_LIST_DIRECTORY.0) else { return v };
    while unsafe { GetFileInformationByHandleEx(h.0, FileIdBothDirectoryInfo, b.as_mut_ptr() as _, size_of_val(b) as u32) }.is_ok() {
        let mut at = 0;
        loop {
            let r = unsafe { &*((b.as_ptr() as *const u8).add(at) as *const FILE_ID_BOTH_DIR_INFO) };
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(r.FileName.as_ptr(), r.FileNameLength as usize / 2) });
            if name != "." && name != ".." {
                v.push((r.FileId as u64, name, r.FileAttributes));
            }
            if r.NextEntryOffset == 0 {
                break;
            }
            at += r.NextEntryOffset as usize;
        }
    }
    v
}

/// For measuring: the disks that have been read, how many names, and how many bytes they take.
pub fn known() -> Vec<(char, usize, usize)> {
    keeper().disks.iter().map(|d| (d.letter, d.names.len(), d.names.bytes())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Real files on the real disk, but only their own folder is read, not the whole disk.
    #[test]
    fn follows_the_journal() {
        let dir = std::env::temp_dir().join(format!("smooth-disks-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Папка")).unwrap();
        let letter = dir.to_string_lossy().chars().next().unwrap();
        let Ok((vol, _)) = Handle::volume(letter) else { return };
        let Ok(Some(journal)) = vol.journal() else { return };
        let mut names = Names::default();
        names.read();
        let mut d = Disk { letter, names, journal: Some(journal), read: Instant::now(), stale: false };
        let look = |d: &mut Disk, q: &str| {
            assert!(d.look());
            let v: Vec<String> = d.names.find(q, 9).iter().filter_map(|f| vol.by_id(f.0)).map(|f| f.0).collect();
            v
        };
        let (a, b, c) = (dir.join("Ёлка smoothtest.txt"), dir.join("Сосна smoothtest.txt"), dir.join("Папка").join("Сосна smoothtest.txt"));
        let end = |v: Vec<String>, p: &std::path::Path| v.len() == 1 && v[0].ends_with(&p.to_string_lossy()[p.to_string_lossy().rfind("smooth-disks").unwrap()..]);
        std::fs::write(&a, "").unwrap();
        assert!(end(look(&mut d, "ЕЛКА smoothtest"), &a));
        std::fs::rename(&a, &b).unwrap();
        assert!(look(&mut d, "елка smoothtest").is_empty());
        assert!(end(look(&mut d, "сосна smoothtest"), &b));
        std::fs::rename(&b, &c).unwrap();
        assert!(end(look(&mut d, "сосна smoothtest"), &c));
        std::fs::remove_file(&c).unwrap();
        assert!(look(&mut d, "smoothtest").is_empty());
        // A list of a folder has the same numbers as the journal.
        let l = list(&format!("\\\\?\\{}\\", dir.display()), &mut vec![0; 1 << 13]);
        assert!(l.len() == 1 && l[0].1 == "Папка" && vol.by_id(l[0].0).unwrap().1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    /// Compares the table with the folders themselves: `SMOOTH_DISK=D cargo test --release -p smooth-platform agree -- --ignored --nocapture`,
    /// as administrator. What changes in the meantime and second names of the same file make a small difference.
    #[test]
    #[ignore]
    fn the_table_and_the_folders_agree() {
        let letter = std::env::var("SMOOTH_DISK").map_or('C', |d| d.chars().next().unwrap());
        let mut d = Disk::read(letter).unwrap();
        let (mut all, mut other, mut missing) = (0, 0, 0);
        let mut left = vec![(format!("\\\\?\\{letter}:\\"), ROOT)];
        let mut b = vec![0; 1 << 13];
        let mut unsure = vec![];
        let since = Instant::now();
        while let Some((dir, up)) = left.pop().filter(|_| since.elapsed().as_secs() < 40) {
            for (id, name, a) in list(&dir, &mut b) {
                all += 1;
                let folded: String = name.chars().map(smooth_core::search::fold).collect();
                match d.names.get(id) {
                    Some((n, p)) if n == folded && p as u64 == up & 0xffff_ffff_ffff => {}
                    _ => unsure.push((id, folded)),
                }
                if a & 16 != 0 && a & 1024 == 0 {
                    left.push((format!("{dir}{name}\\"), id));
                }
            }
        }
        // New since the table was read? Then the journal knows.
        assert!(d.look());
        for (id, name) in unsure {
            match d.names.get(id) {
                Some((n, _)) if n == name => {}
                Some(_) => other += 1,
                None => missing += 1,
            }
        }
        println!("{letter}: {all} in the folders, {other} under another name, {missing} missing, {} in the list, folders left: {}", d.names.len(), left.len());
        assert!(missing * 1000 <= all);
    }
}
