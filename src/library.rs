//! The loaded photos and everything slow about them.
//!
//! - Worker threads take jobs from three queues: full images > thumbnails
//!   (newest first, so a fast scroll does what is on screen now) > EXIF scan.
//! - Thumbnails are cached on disk by path + size + mtime (the Python
//!   version's keys, so its cache is reused); EXIF too, in one JSON-lines file.
//! - Thumbnail textures and decoded full images are capped in memory (LRU);
//!   full images on screen are pinned.
//! - Changing the source bumps a generation: results from before are dropped.

use crate::exif::Info;
use crate::store::{read_json, write_json};
use crate::{imaging, paths};
use eframe::egui;
use image::RgbaImage;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const THUMB_EDGE: u32 = 384;
/// ~400 KB of GPU memory each: a few screens' worth
const MAX_THUMBS: usize = 360;
/// decoded large images kept for fast paging (a 24 MP original is 96 MB)
const FULL_BUDGET: usize = 320 << 20;
const MAX_DEPTH: usize = 6;

/// Natural sort: DSC_9 before DSC_10.
pub fn nat_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = vec![];
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        let mut part = String::new();
        let digit = c.is_ascii_digit();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() != digit {
                break;
            }
            part.push(c);
            chars.next();
        }
        if digit {
            out.push((0, part.parse().unwrap_or(u64::MAX), String::new()));
        } else {
            out.push((1, 0, part.to_lowercase()));
        }
    }
    out
}

pub fn cache_key(path: &str, size: u64, mtime: f64) -> String {
    paths::sha1_hex(&format!("{}|{}|{}", paths::normcase(path), size, mtime as i64))
}

fn thumb_path(key: &str) -> std::path::PathBuf {
    paths::thumbs().join(&key[..2]).join(format!("{key}.jpg"))
}

pub fn marks_path(root: &str) -> std::path::PathBuf {
    paths::marks().join(format!("{}.json", &paths::sha1_hex(&paths::normcase(root))[..20]))
}

/// Difference hash: 9×8 grey, each row compares neighbours. Bits apart = how unalike.
pub fn dhash(img: &RgbaImage) -> u64 {
    let small = image::imageops::resize(img, 9, 8, image::imageops::FilterType::Triangle);
    let grey = |x: u32, y: u32| {
        let p = small.get_pixel(x, y);
        p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114
    };
    let mut bits = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            bits = (bits << 1) | (grey(x, y) > grey(x + 1, y)) as u64;
        }
    }
    bits
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Load {
    Idle,
    Loading,
    Done,
    Error,
}

#[derive(Clone, Debug)]
pub struct Organized {
    pub folder: String,
    pub action: String,
}

#[derive(Clone, Debug)]
pub struct Photo {
    pub id: u64,
    pub path: String,
    pub name: String,
    pub rel_path: String,
    pub size: u64,
    pub mtime: f64,
    pub info: Option<Info>,
    pub info_state: Load,
    pub thumb_state: Load,
    pub cat_id: Option<String>,
    pub organized: Option<Organized>,
    pub dhash: Option<u64>,
}

impl Photo {
    pub fn ext(&self) -> String {
        imaging::ext(&self.name).to_uppercase()
    }

    pub fn folder(&self) -> &str {
        self.rel_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
    }

    pub fn field(&self, key: &str) -> Option<String> {
        self.info.as_ref().and_then(|i| i.field(key))
    }
}

fn stat(path: &str) -> Option<(u64, f64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
    Some((m.len(), mtime))
}

// ---------------------------------------------------------------- EXIF cache

struct InfoCache {
    map: Option<HashMap<String, Option<Info>>>,
    pending: Vec<(String, Option<Info>)>,
}

impl InfoCache {
    fn path() -> std::path::PathBuf {
        paths::cache().join("exif.jsonl")
    }

    fn map(&mut self) -> &mut HashMap<String, Option<Info>> {
        self.map.get_or_insert_with(|| {
            let mut map = HashMap::new();
            if let Ok(text) = std::fs::read_to_string(Self::path()) {
                for line in text.lines() {
                    if let Ok(v) = serde_json::from_str::<Value>(line) {
                        if let Some(k) = v.get("k").and_then(Value::as_str) {
                            map.insert(k.to_string(), serde_json::from_value(v["v"].clone()).ok());
                        }
                    }
                }
            }
            map
        })
    }

    fn put(&mut self, key: String, info: Option<Info>) {
        self.map().insert(key.clone(), info.clone());
        self.pending.push((key, info));
        if self.pending.len() >= 64 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let _ = std::fs::create_dir_all(paths::cache());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(Self::path()) {
            let mut text = String::new();
            for (k, v) in self.pending.drain(..) {
                text.push_str(&json!({"k": k, "v": v}).to_string());
                text.push('\n');
            }
            let _ = f.write_all(text.as_bytes());
        }
    }
}

// ---------------------------------------------------------------- workers

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queues {
    full: VecDeque<Job>,
    thumb: VecDeque<Job>,
    scan: VecDeque<Job>,
}

impl Queues {
    fn take(&mut self) -> Option<Job> {
        self.full.pop_front().or_else(|| self.thumb.pop_back()).or_else(|| self.scan.pop_front())
    }
}

#[derive(Clone)]
struct Pool(Arc<(Mutex<Queues>, Condvar)>);

#[derive(Clone, Copy)]
enum Queue {
    Full,
    Thumb,
    Scan,
}

impl Pool {
    fn new(workers: usize) -> Pool {
        let pool = Pool(Arc::new((Mutex::new(Queues::default()), Condvar::new())));
        for i in 0..workers {
            let p = pool.clone();
            let _ = std::thread::Builder::new().name(format!("pm-worker-{i}")).spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*p.0;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(job) = q.take() {
                                break job;
                            }
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    // one broken photo must not take the worker down
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            });
        }
        pool
    }

    fn push(&self, queue: Queue, job: Job, front: bool) {
        let (lock, cv) = &*self.0;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        let list = match queue {
            Queue::Full => &mut q.full,
            Queue::Thumb => &mut q.thumb,
            Queue::Scan => &mut q.scan,
        };
        if front { list.push_front(job) } else { list.push_back(job) }
        cv.notify_one();
    }

    fn clear(&self, queue: Option<Queue>) {
        let mut q = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        match queue {
            Some(Queue::Full) => q.full.clear(),
            Some(Queue::Thumb) => q.thumb.clear(),
            Some(Queue::Scan) => q.scan.clear(),
            None => *q = Queues::default(),
        }
    }
}

enum Msg {
    Thumb { epoch: u64, id: u64, img: Option<RgbaImage>, info: Option<Option<Info>>, stat: Option<(u64, f64)>, dhash: Option<u64> },
    Info { epoch: u64, id: u64, info: Option<Info>, stat: Option<(u64, f64)> },
    Hash { epoch: u64, id: u64, dhash: u64 },
    Full { epoch: u64, id: u64, edge: u32, img: Option<Arc<RgbaImage>> },
    Scanned { root: String, recursive: bool, photos: Vec<Photo> },
    ScanCount(usize),
}

/// What a background task is doing, for the status bar.
#[derive(Clone, Debug)]
pub struct Progress {
    pub label: String,
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    None,
    Folder,
    Files,
}

pub struct FullImage {
    pub image: Arc<RgbaImage>,
    pub texture: Option<egui::TextureHandle>,
}

pub struct Library {
    pub mode: Mode,
    pub root: Option<String>,
    pub root_name: String,
    pub photos: Vec<Photo>,
    index: HashMap<u64, usize>,
    seq: u64,
    epoch: Arc<AtomicU64>,
    pool: Pool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    cache: Arc<Mutex<InfoCache>>,
    thumbs: HashMap<u64, egui::TextureHandle>,
    thumb_order: VecDeque<u64>,
    thumb_wanted: HashSet<u64>,
    full: Vec<((u64, u32), FullImage)>,
    full_bytes: usize,
    full_wanted: HashSet<(u64, u32)>,
    pinned: HashSet<u64>,
    marks_dirty: Option<Instant>,
    /// running EXIF scan / similarity pass: (label, done, total)
    pub progress: Option<Progress>,
    scan_total: usize,
    scan_done: usize,
    hash_total: usize,
    hash_done: usize,
    pub scanning_folder: bool,
    /// bumped when photos, marks or EXIF change (pages recompute on it)
    pub version: u64,
    /// a folder scan finished: (root, count restored marks) for the app to report
    pub opened: Option<(String, usize, usize)>,
}

impl Library {
    pub fn new(ctx: &egui::Context) -> Library {
        let (tx, rx) = channel();
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).saturating_sub(1).clamp(2, 6);
        Library {
            mode: Mode::None,
            root: None,
            root_name: String::new(),
            photos: vec![],
            index: HashMap::new(),
            seq: 0,
            epoch: Arc::new(AtomicU64::new(0)),
            pool: Pool::new(workers),
            tx,
            rx,
            ctx: ctx.clone(),
            cache: Arc::new(Mutex::new(InfoCache { map: None, pending: vec![] })),
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumb_wanted: HashSet::new(),
            full: vec![],
            full_bytes: 0,
            full_wanted: HashSet::new(),
            pinned: HashSet::new(),
            marks_dirty: None,
            progress: None,
            scan_total: 0,
            scan_done: 0,
            hash_total: 0,
            hash_done: 0,
            scanning_folder: false,
            version: 0,
            opened: None,
        }
    }

    pub fn by_id(&self, id: u64) -> Option<&Photo> {
        self.index.get(&id).and_then(|i| self.photos.get(*i))
    }

    pub fn by_id_mut(&mut self, id: u64) -> Option<&mut Photo> {
        let i = *self.index.get(&id)?;
        self.photos.get_mut(i)
    }

    fn reindex(&mut self) {
        self.index = self.photos.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
    }

    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Relaxed)
    }

    fn make(&mut self, path: &str, rel: &str, st: Option<(u64, f64)>) -> Photo {
        self.seq += 1;
        Photo {
            id: self.seq,
            path: path.to_string(),
            name: std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            rel_path: rel.replace('\\', "/"),
            size: st.map(|s| s.0).unwrap_or(0),
            mtime: st.map(|s| s.1).unwrap_or(0.0),
            info: None,
            info_state: Load::Idle,
            thumb_state: Load::Idle,
            cat_id: None,
            organized: None,
            dhash: None,
        }
    }

    pub fn stats(&self) -> (usize, usize, usize, usize, u64) {
        let mut s = (self.photos.len(), 0, 0, 0, 0u64);
        for p in &self.photos {
            s.1 += (p.info_state != Load::Idle) as usize;
            s.2 += p.cat_id.is_some() as usize;
            s.3 += p.organized.is_some() as usize;
            s.4 += p.size;
        }
        s
    }

    pub fn clear(&mut self) {
        self.save_marks_now();
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.pool.clear(None);
        self.photos.clear();
        self.index.clear();
        self.thumbs.clear();
        self.thumb_order.clear();
        self.thumb_wanted.clear();
        self.full.clear();
        self.full_bytes = 0;
        self.full_wanted.clear();
        self.pinned.clear();
        self.progress = None;
        self.scan_total = 0;
        self.hash_total = 0;
        self.mode = Mode::None;
        self.root = None;
        self.root_name.clear();
        self.version += 1;
    }

    // ------------------------------------------------------------ sources

    /// List a folder in the background (names and sizes only). `skip`: category folders.
    pub fn scan_folder(&mut self, root: &str, recursive: bool, skip: HashSet<String>) {
        if self.scanning_folder {
            return;
        }
        self.scanning_folder = true;
        self.progress = Some(Progress { label: "讀取資料夾".into(), done: 0, total: 0 });
        let (tx, ctx, root) = (self.tx.clone(), self.ctx.clone(), std::path::absolute(root).map(|p| p.to_string_lossy().to_string()).unwrap_or(root.to_string()));
        let mut seq = self.seq + 1_000_000;
        std::thread::spawn(move || {
            let mut out = vec![];
            fn walk(dir: &std::path::Path, prefix: &str, depth: usize, skip: &HashSet<String>, out: &mut Vec<(String, String, Option<(u64, f64)>)>, tx: &Sender<Msg>) {
                let Ok(rd) = std::fs::read_dir(dir) else { return };
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_cached_key(|e| nat_key(&e.file_name().to_string_lossy()));
                for e in entries {
                    let name = e.file_name().to_string_lossy().to_string();
                    let Ok(ft) = e.file_type() else { continue };
                    if ft.is_file() {
                        if !imaging::is_library_file(&name) {
                            continue;
                        }
                        let meta = e.metadata().ok();
                        let st = meta.and_then(|m| Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64())));
                        out.push((e.path().to_string_lossy().to_string(), format!("{prefix}{name}"), st));
                        if out.len() % 250 == 0 {
                            let _ = tx.send(Msg::ScanCount(out.len()));
                        }
                    } else if ft.is_dir() && depth > 0 && !name.starts_with('.') && !skip.contains(&name) {
                        walk(&e.path(), &format!("{prefix}{name}/"), depth - 1, skip, out, tx);
                    }
                }
            }
            walk(std::path::Path::new(&root), "", if recursive { MAX_DEPTH } else { 0 }, &skip, &mut out, &tx);
            let mut photos: Vec<Photo> = out
                .into_iter()
                .map(|(path, rel, st)| {
                    seq += 1;
                    Photo {
                        id: seq,
                        name: std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                        path,
                        rel_path: rel,
                        size: st.map(|s| s.0).unwrap_or(0),
                        mtime: st.map(|s| s.1).unwrap_or(0.0),
                        info: None,
                        info_state: Load::Idle,
                        thumb_state: Load::Idle,
                        cat_id: None,
                        organized: None,
                        dhash: None,
                    }
                })
                .collect();
            photos.sort_by_cached_key(|p| nat_key(&p.rel_path));
            let _ = tx.send(Msg::Scanned { root, recursive, photos });
            ctx.request_repaint();
        });
    }

    fn set_folder(&mut self, root: String, photos: Vec<Photo>, categories: &crate::categories::Categories) -> usize {
        self.clear();
        self.mode = Mode::Folder;
        self.root_name = std::path::Path::new(&root).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.clone());
        self.root = Some(root);
        self.seq = self.seq.max(photos.iter().map(|p| p.id).max().unwrap_or(0));
        self.photos = photos;
        self.reindex();
        self.hydrate(None);
        let restored = self.restore_marks(categories);
        self.version += 1;
        restored
    }

    /// Add picked files (files mode). Returns how many were new.
    pub fn add_files(&mut self, paths: &[String]) -> usize {
        let accepted: Vec<String> = paths
            .iter()
            .filter(|p| imaging::is_library_file(p) && std::path::Path::new(p).is_file())
            .map(|p| std::path::absolute(p).map(|a| a.to_string_lossy().to_string()).unwrap_or(p.clone()))
            .collect();
        if accepted.is_empty() {
            return 0;
        }
        if self.mode != Mode::Files {
            self.clear();
            self.mode = Mode::Files;
            self.root_name = "已選擇的檔案".into();
        }
        let known: HashSet<String> = self.photos.iter().map(|p| p.path.to_lowercase()).collect();
        let mut added = vec![];
        for path in accepted {
            if known.contains(&path.to_lowercase()) {
                continue;
            }
            let Some(st) = stat(&path) else { continue };
            let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            added.push(self.make(&path, &name, Some(st)));
        }
        let ids: HashSet<u64> = added.iter().map(|p| p.id).collect();
        let n = added.len();
        self.photos.extend(added);
        self.photos.sort_by_cached_key(|p| nat_key(&p.rel_path));
        self.reindex();
        self.hydrate(Some(&ids));
        self.version += 1;
        n
    }

    /// EXIF already read on an earlier run, from the disk cache.
    fn hydrate(&mut self, only: Option<&HashSet<u64>>) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let map = cache.map();
        for p in self.photos.iter_mut().filter(|p| only.is_none_or(|o| o.contains(&p.id))) {
            if let Some(info) = map.get(&cache_key(&p.path, p.size, p.mtime)) {
                p.info_state = if info.is_some() { Load::Done } else { Load::Error };
                p.info = info.clone();
            }
        }
    }

    // ------------------------------------------------------------ marks

    fn restore_marks(&mut self, categories: &crate::categories::Categories) -> usize {
        let (Mode::Folder, Some(root)) = (self.mode, &self.root) else { return 0 };
        let Some(Value::Object(data)) = read_json(&marks_path(root)) else { return 0 };
        let mut n = 0;
        for p in &mut self.photos {
            if let Some(id) = data.get(&p.rel_path).and_then(Value::as_str) {
                if categories.by_id(id).is_some() {
                    p.cat_id = Some(id.to_string());
                    n += 1;
                }
            }
        }
        n
    }

    pub fn save_marks_now(&mut self) {
        self.marks_dirty = None;
        let (Mode::Folder, Some(root)) = (self.mode, &self.root) else { return };
        let data: serde_json::Map<String, Value> =
            self.photos.iter().filter(|p| p.organized.is_none()).filter_map(|p| Some((p.rel_path.clone(), json!(p.cat_id.as_ref()?)))).collect();
        let path = marks_path(root);
        if data.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            write_json(&path, &Value::Object(data));
        }
    }

    pub fn set_mark(&mut self, id: u64, cat: Option<String>) {
        if let Some(p) = self.by_id_mut(id) {
            p.cat_id = cat;
            self.marks_dirty = Some(Instant::now());
            self.version += 1;
        }
    }

    pub fn drop_missing_categories(&mut self, categories: &crate::categories::Categories) {
        let mut dropped = false;
        for p in &mut self.photos {
            if p.cat_id.as_deref().is_some_and(|c| categories.by_id(c).is_none()) {
                p.cat_id = None;
                dropped = true;
            }
        }
        if dropped {
            self.marks_dirty = Some(Instant::now());
            self.version += 1;
        }
    }

    // ------------------------------------------------------------ EXIF

    fn read_info_job(&self, p: &Photo, queue: Queue) {
        let (epoch, cur, tx, ctx, cache, id, path) = (self.epoch(), self.epoch.clone(), self.tx.clone(), self.ctx.clone(), self.cache.clone(), p.id, p.path.clone());
        self.pool.push(
            queue,
            Box::new(move || {
                if cur.load(Ordering::Relaxed) != epoch {
                    return;
                }
                let st = stat(&path);
                let info = crate::exif::read(&path);
                if let Some((size, mtime)) = st {
                    cache.lock().unwrap_or_else(|e| e.into_inner()).put(cache_key(&path, size, mtime), info.clone());
                }
                let _ = tx.send(Msg::Info { epoch, id, info, stat: st });
                ctx.request_repaint_after(Duration::from_millis(60));
            }),
            false,
        );
    }

    /// Read every photo's EXIF not read yet. Returns false if there is nothing to do.
    pub fn scan_all_info(&mut self) -> bool {
        if self.scan_total > 0 {
            return false;
        }
        let todo: Vec<Photo> = self.photos.iter().filter(|p| p.info_state == Load::Idle).cloned().collect();
        if todo.is_empty() {
            return false;
        }
        self.scan_total = todo.len();
        self.scan_done = 0;
        for p in &todo {
            self.read_info_job(p, Queue::Scan);
        }
        self.progress = Some(Progress { label: "分析 EXIF".into(), done: 0, total: self.scan_total });
        true
    }

    pub fn scanning(&self) -> bool {
        self.scan_total > 0 || self.hash_total > 0
    }

    pub fn cancel_scan(&mut self) {
        self.pool.clear(Some(Queue::Scan));
        self.scan_total = 0;
        self.hash_total = 0;
        self.progress = None;
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).flush();
        self.version += 1;
    }

    /// Similarity hashes for photos without one (from the thumbnail cache when there).
    pub fn scan_hashes(&mut self) -> bool {
        if self.hash_total > 0 {
            return true;
        }
        let todo: Vec<(u64, String)> = self.photos.iter().filter(|p| p.dhash.is_none()).map(|p| (p.id, p.path.clone())).collect();
        if todo.is_empty() {
            return false;
        }
        self.hash_total = todo.len();
        self.hash_done = 0;
        for (id, path) in todo {
            let (epoch, cur, tx, ctx) = (self.epoch(), self.epoch.clone(), self.tx.clone(), self.ctx.clone());
            self.pool.push(
                Queue::Scan,
                Box::new(move || {
                    if cur.load(Ordering::Relaxed) != epoch {
                        return;
                    }
                    let cached = stat(&path).map(|(s, m)| thumb_path(&cache_key(&path, s, m)));
                    let img = cached.and_then(|c| image::open(c).ok()).map(|i| i.to_rgba8()).or_else(|| imaging::decode(&path, Some(64)).ok());
                    let _ = tx.send(Msg::Hash { epoch, id, dhash: img.map(|i| dhash(&i)).unwrap_or(0) });
                    ctx.request_repaint_after(Duration::from_millis(60));
                }),
                false,
            );
        }
        self.progress = Some(Progress { label: "比對相似照片".into(), done: 0, total: self.hash_total });
        true
    }

    /// Read now, with raw tags (the full-info dialog).
    pub fn read_info_now(&mut self, id: u64) -> Option<crate::exif::Extracted> {
        let path = self.by_id(id)?.path.clone();
        let ex = crate::exif::extract(&path, true, false);
        if let (Some(ex), Some(p)) = (&ex, self.by_id_mut(id)) {
            if p.info_state != Load::Done {
                p.info = Some(ex.info.clone());
                p.info_state = Load::Done;
            }
        }
        ex
    }

    // ------------------------------------------------------------ thumbnails

    pub fn thumb(&mut self, id: u64) -> Option<egui::TextureHandle> {
        self.thumbs.get(&id).cloned()
    }

    /// The screen needs this thumbnail; queued once.
    pub fn request_thumb(&mut self, id: u64) {
        let Some(p) = self.by_id(id) else { return };
        if self.thumbs.contains_key(&id) || self.thumb_wanted.contains(&id) || p.thumb_state == Load::Error {
            return;
        }
        let (epoch, cur, tx, ctx, cache, path, read_info, orientation) =
            (self.epoch(), self.epoch.clone(), self.tx.clone(), self.ctx.clone(), self.cache.clone(), p.path.clone(), p.info_state == Load::Idle, p.info.as_ref().and_then(|i| i.orientation));
        self.thumb_wanted.insert(id);
        if let Some(p) = self.by_id_mut(id) {
            p.thumb_state = Load::Loading;
        }
        self.pool.push(
            Queue::Thumb,
            Box::new(move || {
                if cur.load(Ordering::Relaxed) != epoch {
                    return;
                }
                let st = stat(&path);
                let Some((size, mtime)) = st else {
                    let _ = tx.send(Msg::Thumb { epoch, id, img: None, info: None, stat: None, dhash: None });
                    return;
                };
                let key = cache_key(&path, size, mtime);
                let info = read_info.then(|| {
                    let info = crate::exif::read(&path);
                    cache.lock().unwrap_or_else(|e| e.into_inner()).put(key.clone(), info.clone());
                    info
                });
                let cached = thumb_path(&key);
                let mut img = image::open(&cached).ok().map(|i| i.to_rgba8());
                if img.is_none() {
                    img = imaging::decode(&path, Some(THUMB_EDGE)).ok().or_else(|| {
                        // no decoder for this one: the camera's embedded thumbnail
                        let o = orientation.or_else(|| info.as_ref().and_then(|i| i.as_ref()).and_then(|i| i.orientation)).unwrap_or(1);
                        let bytes = crate::exif::extract(&path, false, true)?.thumb?;
                        Some(imaging::orient(image::load_from_memory(&bytes).ok()?.to_rgba8(), o))
                    });
                    if let Some(i) = &img {
                        let _ = std::fs::create_dir_all(cached.parent().unwrap_or(&cached));
                        let _ = std::fs::write(&cached, imaging::jpeg_bytes(i, 82));
                    }
                }
                let dh = img.as_ref().map(dhash);
                let _ = tx.send(Msg::Thumb { epoch, id, img, info, stat: st, dhash: dh });
                ctx.request_repaint();
            }),
            false,
        );
    }

    /// Paging or a big scroll: forget thumbnail requests not started yet.
    pub fn drop_thumb_queue(&mut self) {
        self.pool.clear(Some(Queue::Thumb));
        for id in std::mem::take(&mut self.thumb_wanted) {
            if let Some(p) = self.by_id_mut(id) {
                if p.thumb_state == Load::Loading {
                    p.thumb_state = Load::Idle;
                }
            }
        }
    }

    // ------------------------------------------------------------ full images

    /// A decoded image at least `edge` long (0 = original size), with its texture.
    pub fn full(&mut self, id: u64, edge: u32) -> Option<(Arc<RgbaImage>, egui::TextureHandle)> {
        let pos = self
            .full
            .iter()
            .enumerate()
            .filter(|(_, ((pid, e), _))| *pid == id && (*e == 0 || (edge != 0 && *e >= edge)))
            .min_by_key(|(_, ((_, e), _))| if *e == 0 { u32::MAX } else { *e })
            .map(|(i, _)| i)?;
        let item = self.full.remove(pos);
        self.full.push(item);
        let (key, entry) = self.full.last_mut()?;
        let texture = entry
            .texture
            .get_or_insert_with(|| self.ctx.load_texture(format!("full-{}-{}", key.0, key.1), to_color_image(&entry.image), egui::TextureOptions::LINEAR))
            .clone();
        Some((entry.image.clone(), texture))
    }

    /// The largest image there is for `id`, big enough or not (to show meanwhile).
    pub fn full_any(&mut self, id: u64) -> Option<(Arc<RgbaImage>, egui::TextureHandle)> {
        let best = self.full.iter().filter(|((pid, _), _)| *pid == id).map(|((_, e), _)| *e).max_by_key(|e| if *e == 0 { u32::MAX } else { *e })?;
        self.full(id, best)
    }

    pub fn request_full(&mut self, id: u64, edge: u32, front: bool) {
        let key = (id, edge);
        if self.full_wanted.contains(&key) || self.full.iter().any(|((pid, e), _)| *pid == id && (*e == 0 || (edge != 0 && *e >= edge))) {
            return;
        }
        let Some(path) = self.by_id(id).map(|p| p.path.clone()) else { return };
        self.full_wanted.insert(key);
        let (epoch, cur, tx, ctx) = (self.epoch(), self.epoch.clone(), self.tx.clone(), self.ctx.clone());
        self.pool.push(
            Queue::Full,
            Box::new(move || {
                if cur.load(Ordering::Relaxed) != epoch {
                    return;
                }
                let img = imaging::decode(&path, (edge > 0).then_some(edge)).ok().map(Arc::new);
                let _ = tx.send(Msg::Full { epoch, id, edge, img });
                ctx.request_repaint();
            }),
            front,
        );
    }

    pub fn pin_full(&mut self, ids: &[u64]) {
        self.pinned = ids.iter().copied().collect();
        self.evict_full();
    }

    fn evict_full(&mut self) {
        while self.full_bytes > FULL_BUDGET {
            let Some(i) = self.full.iter().position(|((id, _), _)| !self.pinned.contains(id)) else { break };
            let (_, f) = self.full.remove(i);
            self.full_bytes -= f.image.as_raw().len();
        }
    }

    pub fn preload_around(&mut self, order: &[u64], index: usize, ahead: usize, behind: usize, edge: u32) {
        for d in (1..=ahead as isize).chain((1..=behind as isize).map(|i| -i)) {
            let i = index as isize + d;
            if i >= 0 && (i as usize) < order.len() {
                self.request_full(order[i as usize], edge, false);
            }
        }
    }

    /// A file was moved or renamed: new path, same pixels.
    pub fn relocated(&mut self, id: u64, new_path: &str, new_rel: &str) {
        if let Some(p) = self.by_id_mut(id) {
            p.path = new_path.to_string();
            p.name = std::path::Path::new(new_path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            p.rel_path = new_rel.to_string();
        }
        self.version += 1;
    }

    pub fn shutdown(&mut self) {
        self.save_marks_now();
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).flush();
    }

    // ------------------------------------------------------------ results

    /// Take what the workers finished. Call once a frame.
    pub fn poll(&mut self, categories: &crate::categories::Categories, settings: &mut crate::store::Settings) {
        let epoch = self.epoch();
        let mut changed = false;
        let mut finished_scan = false;
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::ScanCount(n) => self.progress = Some(Progress { label: format!("讀取資料夾（{n}）"), done: 0, total: 0 }),
                Msg::Scanned { root, recursive: _, photos } => {
                    self.scanning_folder = false;
                    self.progress = None;
                    let count = photos.len();
                    let restored = self.set_folder(root.clone(), photos, categories);
                    settings.remember_folder(&root);
                    self.opened = Some((root, count, restored));
                    changed = true;
                }
                Msg::Thumb { epoch: g, id, img, info, stat, dhash } if g == epoch => {
                    self.thumb_wanted.remove(&id);
                    let texture = img.as_ref().map(|i| self.ctx.load_texture(format!("thumb-{id}"), to_color_image(i), egui::TextureOptions::LINEAR));
                    let Some(p) = self.by_id_mut(id) else { continue };
                    if let Some((s, m)) = stat {
                        (p.size, p.mtime) = (s, m);
                    }
                    // a picture alone changes nothing the pages compute from; new EXIF does
                    if let Some(info) = info {
                        p.info_state = if info.is_some() { Load::Done } else { Load::Error };
                        p.info = info;
                        changed = true;
                    }
                    if p.dhash.is_none() {
                        p.dhash = dhash;
                    }
                    match texture {
                        Some(t) => {
                            p.thumb_state = Load::Done;
                            self.thumbs.insert(id, t);
                            self.thumb_order.push_back(id);
                            while self.thumbs.len() > MAX_THUMBS {
                                let Some(old) = self.thumb_order.pop_front() else { break };
                                if self.thumbs.remove(&old).is_some() {
                                    if let Some(q) = self.by_id_mut(old) {
                                        q.thumb_state = Load::Idle;
                                    }
                                }
                            }
                        }
                        None => p.thumb_state = Load::Error,
                    }
                }
                Msg::Info { epoch: g, id, info, stat } if g == epoch => {
                    if let Some(p) = self.by_id_mut(id) {
                        if let Some((s, m)) = stat {
                            (p.size, p.mtime) = (s, m);
                        }
                        if p.info_state == Load::Idle {
                            p.info_state = if info.is_some() { Load::Done } else { Load::Error };
                            p.info = info;
                        }
                    }
                    if self.scan_total > 0 {
                        self.scan_done += 1;
                        if self.scan_done >= self.scan_total {
                            self.scan_total = 0;
                            finished_scan = true;
                        }
                    }
                    changed = true;
                }
                Msg::Hash { epoch: g, id, dhash } if g == epoch => {
                    if let Some(p) = self.by_id_mut(id) {
                        p.dhash.get_or_insert(dhash);
                    }
                    if self.hash_total > 0 {
                        self.hash_done += 1;
                        if self.hash_done >= self.hash_total {
                            self.hash_total = 0;
                            finished_scan = true;
                        }
                    }
                    changed = true;
                }
                Msg::Full { epoch: g, id, edge, img } if g == epoch => {
                    self.full_wanted.remove(&(id, edge));
                    if let Some(image) = img {
                        self.full_bytes += image.as_raw().len();
                        self.full.push(((id, edge), FullImage { image, texture: None }));
                        self.evict_full();
                    }
                }
                _ => {}
            }
        }
        if self.scan_total > 0 {
            self.progress = Some(Progress { label: "分析 EXIF".into(), done: self.scan_done, total: self.scan_total });
        } else if self.hash_total > 0 {
            self.progress = Some(Progress { label: "比對相似照片".into(), done: self.hash_done, total: self.hash_total });
        } else if finished_scan {
            self.progress = None;
            self.cache.lock().unwrap_or_else(|e| e.into_inner()).flush();
        }
        if changed {
            self.version += 1;
        }
        if self.marks_dirty.is_some_and(|t| t.elapsed() > Duration::from_millis(300)) {
            self.save_marks_now();
        } else if self.marks_dirty.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(320));
        }
    }
}

pub fn to_color_image(img: &RgbaImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["DSC_10.jpg", "dsc_9.jpg", "a/DSC_1.jpg"];
        v.sort_by_key(|s| nat_key(s));
        assert_eq!(v, vec!["a/DSC_1.jpg", "dsc_9.jpg", "DSC_10.jpg"]);
        assert_eq!(cache_key("C:\\x.jpg", 1, 2.5).len(), 40);
    }
}
