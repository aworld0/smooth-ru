//! The names of everything on a disk, small enough to stay in memory: 10 bytes for a file, and each different name once.
//! Files go by the number NTFS gives them, whose lower 48 bits are the place in its table and the upper 16 count its reuse.
use crate::search::fold;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

const NONE: u32 = u32::MAX;
const DIR: u32 = 1 << 31;
/// In a folder that programs keep for themselves. It is found, but after the rest.
const DULL: u32 = 1 << 30;
const NAME: u32 = DULL - 1;
/// The folder everything is in.
const ROOT: usize = 5;

#[derive(Default)]
pub struct Names {
    /// By place in the table: the folder, the name with its two flags, and the count of reuse.
    parent: Vec<u32>,
    name: Vec<u32>,
    turn: Vec<u16>,
    /// Folded names, each with a line break after it, and where they begin.
    text: String,
    at: Vec<u32>,
    /// Which names are there already; only while the disk is read for the first time.
    seen: Vec<u32>,
    first: usize,
}

fn place(id: u64) -> usize {
    (id & 0xffff_ffff_ffff) as usize
}
/// Lists grow by a sixteenth. Doubling them, as usual, would take a hundred megabytes for one new file.
fn grow<T: Clone>(v: &mut Vec<T>, len: usize, with: T) {
    if len > v.capacity() {
        v.reserve_exact(len + len / 16 + 64 - v.len());
    }
    v.resize(len, with);
}
fn hash(s: &str) -> usize {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)).wrapping_mul(0x9e37_79b9_7f4a_7c15) as usize >> 20
}
fn dull(name: &str) -> bool {
    name.starts_with(['.', '$']) || ["windows", "program files", "program files (x86)", "programdata", "appdata", "node_modules", "system volume information", "windows.old"].contains(&name)
}

impl Names {
    fn name_of(&self, n: usize) -> &str {
        let from = self.at[n] as usize;
        let to = self.at.get(n + 1).map_or(self.text.len(), |t| *t as usize);
        &self.text[from..to - 1]
    }
    fn add(&mut self, name: &str) -> u32 {
        let (n, from, long) = (self.at.len(), self.text.len(), self.text.len() + name.len() + 1);
        grow(&mut self.at, n + 1, from as u32);
        if long > self.text.capacity() {
            self.text.reserve_exact(long / 16 + 1024 + name.len());
        }
        self.text.push_str(name);
        self.text.push('\n');
        self.at.len() as u32 - 1
    }
    /// The number of a name, which is added if it is new.
    fn number(&mut self, name: &str) -> u32 {
        if (self.at.len() + 1) * 2 > self.seen.len() {
            self.seen = vec![NONE; (self.seen.len() * 2).max(1 << 12)];
            for n in 0..self.at.len() {
                let i = self.slot(self.name_of(n));
                self.seen[i] = n as u32;
            }
        }
        let i = self.slot(name);
        if self.seen[i] == NONE {
            self.seen[i] = self.add(name);
        }
        self.seen[i]
    }
    fn slot(&self, name: &str) -> usize {
        let mut i = hash(name) & (self.seen.len() - 1);
        while self.seen[i] != NONE && self.name_of(self.seen[i] as usize) != name {
            i = (i + 1) & (self.seen.len() - 1);
        }
        i
    }

    /// A file or folder is there, is called something else now, or is somewhere else.
    pub fn put(&mut self, id: u64, parent: u64, name: &str, dir: bool) {
        let (i, up) = (place(id), place(parent));
        // Nothing real is that big.
        if i.max(up) >= NONE as usize || self.text.len() > NONE as usize - 4096 || self.at.len() >= NAME as usize {
            return;
        }
        if i >= self.parent.len() {
            grow(&mut self.parent, i + 1, NONE);
            grow(&mut self.name, i + 1, 0);
            grow(&mut self.turn, i + 1, 0);
        }
        let name: String = name.chars().map(|c| if c == '\n' { ' ' } else { fold(c) }).collect();
        let old = self.name[i] & NAME;
        let n = if self.first == 0 {
            self.number(&name)
        } else if self.parent[i] != NONE && self.name_of(old as usize) == name {
            old
        } else {
            self.add(&name)
        };
        let dull = self.first > 0 && (dull(&name) || self.name.get(up).is_some_and(|f| f & DULL != 0 && up != ROOT));
        (self.parent[i], self.turn[i]) = (up as u32, (id >> 48) as u16);
        self.name[i] = n | if dir { DIR } else { 0 } | if dull { DULL } else { 0 };
    }
    pub fn remove(&mut self, id: u64) {
        if let Some(p) = self.parent.get_mut(place(id)) {
            *p = NONE;
        }
    }
    /// Everything has been read once. What comes now are changes.
    pub fn read(&mut self) {
        self.seen = vec![];
        self.first = self.at.len().max(1);
        // 0 not known, 1 no, 2 yes
        let mut known = vec![0u8; self.parent.len()];
        let own: Vec<bool> = (0..self.at.len()).map(|n| dull(self.name_of(n))).collect();
        let mut way = vec![];
        for i in 0..self.parent.len() {
            let mut at = i;
            let is = loop {
                if at == ROOT || at >= known.len() || self.parent[at] == NONE || way.len() > 1000 {
                    break 1;
                }
                if known[at] > 0 {
                    break known[at];
                }
                way.push(at);
                if own[(self.name[at] & NAME) as usize] {
                    break 2;
                }
                at = self.parent[at] as usize;
            };
            for w in way.drain(..) {
                known[w] = is;
                if is == 2 {
                    self.name[w] |= DULL;
                }
            }
        }
    }
    /// The folded name of a file and the place of its folder.
    pub fn get(&self, id: u64) -> Option<(&str, u32)> {
        let up = *self.parent.get(place(id)).filter(|p| **p != NONE)?;
        (self.turn[place(id)] == (id >> 48) as u16).then(|| (self.name_of((self.name[place(id)] & NAME) as usize), up))
    }
    pub fn len(&self) -> usize {
        self.parent.iter().filter(|p| **p != NONE).count()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// So many names have changed that it is better to begin again.
    pub fn worn(&self) -> bool {
        self.at.len() > self.first + self.first / 4 + 50_000
    }
    pub fn bytes(&self) -> usize {
        (self.parent.capacity() + self.name.capacity() + self.at.capacity() + self.seen.capacity()) * 4 + self.turn.capacity() * 2 + self.text.capacity()
    }

    /// The best of what has every word of the query in its name, with a number to compare them by.
    pub fn find(&self, query: &str, max: usize) -> Vec<(u64, i32)> {
        let mut words: Vec<String> = query.split_whitespace().map(|w| w.chars().map(fold).collect()).collect();
        // The longest is the rarest, more or less.
        words.sort_by_key(|w| Reverse(w.len()));
        let Some(rare) = words.first() else { return vec![] };
        let mut good = vec![0u8; self.at.len()];
        let (mut from, mut n, mut any) = (0, 0, false);
        while let Some(p) = self.text[from..].find(rare.as_str()) {
            let hit = (from + p) as u32;
            // The names lie in order, so the right one is ahead, and mostly close.
            let mut step = 1;
            while n + step < self.at.len() && self.at[n + step] <= hit {
                step *= 2;
            }
            let end = (n + step).min(self.at.len());
            n += self.at[n..end].partition_point(|a| *a <= hit) - 1;
            let name = self.name_of(n);
            if let Some(s) = words.iter().map(|w| fit(w, name)).min().filter(|s| *s > 0) {
                good[n] = s - (name.len() / 4).min(30) as u8;
                any = true;
            }
            from = self.at[n] as usize + name.len() + 1;
        }
        if !any || max == 0 {
            return vec![];
        }
        let mut best: BinaryHeap<Reverse<(i32, u32)>> = BinaryHeap::with_capacity(max + 1);
        for (i, (name, parent)) in self.name.iter().zip(&self.parent).enumerate() {
            let s = good[(name & NAME) as usize] as i32;
            if s == 0 || *parent == NONE || i == ROOT {
                continue;
            }
            let s = s * 16 + if name & DIR != 0 { 40 } else { 0 } - if name & DULL != 0 { 1200 } else { 0 };
            let worst = best.peek().filter(|_| best.len() == max).map(|b| b.0 .0);
            if worst.is_some_and(|w| s <= w) {
                continue;
            }
            // Of equals, the one that is not so deep.
            let s = s - self.depth(i) * 4;
            if worst.is_none_or(|w| s > w) {
                best.push(Reverse((s, i as u32)));
                if best.len() > max {
                    best.pop();
                }
            }
        }
        best.into_sorted_vec().into_iter().map(|Reverse((s, i))| (i as u64 | (self.turn[i as usize] as u64) << 48, s)).collect()
    }
    fn depth(&self, i: usize) -> i32 {
        let mut at = i;
        (0..30)
            .find(|_| {
                at = self.parent.get(at).map_or(ROOT, |p| *p as usize);
                at == ROOT || at == NONE as usize
            })
            .unwrap_or(30)
    }
}

/// How well a word fits a name: 0 not at all, up to 200 for the whole name.
fn fit(word: &str, name: &str) -> u8 {
    let mut best = 0;
    for (p, _) in name.match_indices(word) {
        let rest = &name[p + word.len()..];
        let s = match name[..p].chars().next_back() {
            None if rest.is_empty() || rest.starts_with('.') && !rest[1..].contains('.') => return 200,
            None => return 160,
            Some(c) if !c.is_alphanumeric() => 130,
            _ => 90,
        };
        best = best.max(s);
    }
    best
}
/// Does a real name have every word of the query?
pub fn fits(query: &str, name: &str) -> bool {
    let name: String = name.chars().map(fold).collect();
    query.split_whitespace().all(|w| name.contains(&w.chars().map(fold).collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const R: u64 = ROOT as u64;
    fn disk() -> Names {
        let mut n = Names::default();
        n.put(R, R, ".", true);
        // Children may come before their folder.
        n.put(40, 30, "Отчёт за май.docx", false);
        n.put(30, R, "Работа", true);
        n.put(31, R, "Windows", true);
        n.put(41, 31, "отчет.txt", false);
        n.put(42, 30, "Report.pdf", false);
        n.put(43, 31, "Report.pdf", false);
        n.put(7 << 48 | 44, 30, "my report 2.pdf", false);
        n.read();
        n
    }
    fn found(n: &Names, q: &str) -> Vec<u64> {
        n.find(q, 10).iter().map(|f| f.0).collect()
    }
    #[test]
    fn case_accents_and_russian_do_not_matter() {
        let n = disk();
        assert_eq!(found(&n, "ОТЧЕТ"), [40, 41]);
        assert_eq!(found(&n, "отчёт МАЙ"), [40]);
        assert_eq!(found(&n, "рабо"), [30]);
        assert_eq!(found(&n, "тчет"), [40, 41]);
        assert!(found(&n, "нет такого").is_empty() && found(&n, " ").is_empty());
        assert!(fits("май отчет", "Отчёт за май.docx") && !fits("июнь", "Отчёт за май.docx"));
    }
    #[test]
    fn better_names_and_places_come_first() {
        let n = disk();
        // The same name in the folder of Windows is last, and the count of reuse is part of the number.
        assert_eq!(found(&n, "report"), [42, 7 << 48 | 44, 43]);
        assert_eq!(n.find("report", 1).len(), 1);
        assert_eq!(n.len(), 8);
        assert!(!n.is_empty());
    }
    #[test]
    fn renamed() {
        let mut n = disk();
        n.put(42, 30, "Смета.pdf", false);
        assert_eq!(found(&n, "report"), [7 << 48 | 44, 43]);
        assert_eq!(found(&n, "смета"), [42]);
    }
    #[test]
    fn removed_and_its_place_used_again() {
        let mut n = disk();
        n.remove(42);
        assert_eq!(found(&n, "report"), [7 << 48 | 44, 43]);
        n.put(1 << 48 | 42, 30, "Новый.pdf", false);
        assert_eq!(found(&n, "новый"), [1 << 48 | 42]);
        n.remove(99_999);
    }
    #[test]
    fn moved() {
        let mut n = disk();
        let names = n.at.len();
        // Out of the folder of Windows and into it.
        n.put(43, 30, "Report.pdf", false);
        n.put(42, 31, "Report.pdf", false);
        assert_eq!(found(&n, "report"), [43, 7 << 48 | 44, 42]);
        assert_eq!(n.at.len(), names);
    }
    #[test]
    fn new_things_beyond_the_table_and_many_of_them() {
        let mut n = disk();
        for i in 0..70_000u64 {
            n.put(1000 + i, 30, &format!("снимок {i}.png"), false);
        }
        assert_eq!(found(&n, "снимок 69999"), [70_999]);
        assert!(n.worn() && !disk().worn());
    }
    #[test]
    fn names_that_repeat_are_kept_once() {
        let mut n = Names::default();
        for i in 0..30_000u64 {
            n.put(100 + i, R, &format!("file{}", i % 5000), false);
        }
        n.read();
        assert_eq!(n.at.len(), 5000);
        // One more file must not double what they take.
        let before = n.bytes();
        n.put(40_000, R, "one more", false);
        assert!(n.bytes() < before * 3 / 2, "{before} {}", n.bytes());
        assert_eq!(n.find("file77", 100).iter().filter(|f| place(f.0) % 5000 == 177).count(), 6);
    }
    #[test]
    fn a_folder_in_itself_does_not_hang() {
        let mut n = Names::default();
        n.put(50, 51, "a loop", true);
        n.put(51, 50, "b loop", true);
        n.read();
        assert_eq!(found(&n, "loop").len(), 2);
    }
}
