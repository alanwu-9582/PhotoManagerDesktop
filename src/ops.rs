//! File operations: organizing into category folders and batch renaming.
//! Nothing is ever overwritten: a taken name gets _1, _2 …. A move on the
//! same disk is one rename; across disks it falls back to copy + delete.
//! These run on a background thread and report what changed, for the UI
//! thread to apply to the library.

use crate::categories::Categories;
use crate::library::{Library, Mode, Photo};
use regex_lite::Regex;
use std::path::Path;

pub fn unique_name(dir: &Path, name: &str) -> Result<String, String> {
    if !dir.join(name).exists() {
        return Ok(name.to_string());
    }
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..10000).map(|i| format!("{base}_{i}{ext}")).find(|c| !dir.join(c).exists()).ok_or_else(|| format!("找不到可用的檔名: {name}"))
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to).or_else(|_| {
        std::fs::copy(from, to)?;
        std::fs::remove_file(from)
    })
}

// ---------------------------------------------------------------- organize

#[derive(Clone)]
pub struct OrganizeItem {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub folder: String,
    pub action: String,
    pub root: String,
}

#[derive(Clone)]
pub struct Plan {
    pub items: Vec<OrganizeItem>,
    /// (folder, action, count), biggest first
    pub by_folder: Vec<(String, String, usize)>,
}

/// What "apply" would do, to show before doing it.
pub fn plan(lib: &Library, cats: &Categories) -> Plan {
    let mut items = vec![];
    let mut by_folder: Vec<(String, String, usize)> = vec![];
    for p in &lib.photos {
        if p.organized.is_some() {
            continue;
        }
        let Some(cat) = p.cat_id.as_deref().and_then(|id| cats.by_id(id)) else { continue };
        if cat.action == "keep" {
            continue;
        }
        let root = match (&lib.mode, &lib.root) {
            (Mode::Folder, Some(r)) => r.clone(),
            _ => Path::new(&p.path).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
        };
        let here = Path::new(&p.path).parent().map(|d| d.to_string_lossy().to_lowercase());
        // already in its folder
        if here == Some(Path::new(&root).join(&cat.folder).to_string_lossy().to_lowercase()) {
            continue;
        }
        items.push(OrganizeItem { id: p.id, name: p.name.clone(), path: p.path.clone(), folder: cat.folder.clone(), action: cat.action.clone(), root });
        match by_folder.iter_mut().find(|b| b.0 == cat.folder) {
            Some(b) => b.2 += 1,
            None => by_folder.push((cat.folder.clone(), cat.action.clone(), 1)),
        }
    }
    by_folder.sort_by(|a, b| b.2.cmp(&a.2));
    Plan { items, by_folder }
}

/// One photo done: its id, the new path when it moved, and where it went.
pub struct Done {
    pub id: u64,
    pub moved_to: Option<String>,
    pub folder: String,
    pub action: String,
    pub old_name: String,
    pub text: String,
}

pub struct Outcome {
    pub done: Vec<Done>,
    pub failed: Vec<(String, String)>,
}

pub fn run(items: Vec<OrganizeItem>, progress: &dyn Fn(usize, usize)) -> Outcome {
    let (mut done, mut failed) = (vec![], vec![]);
    let total = items.len();
    for (i, it) in items.into_iter().enumerate() {
        progress(i, total);
        let dest_dir = Path::new(&it.root).join(&it.folder);
        let result = (|| -> Result<Done, String> {
            std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
            let target = unique_name(&dest_dir, &it.name)?;
            let dest = dest_dir.join(&target);
            if it.action == "copy" {
                std::fs::copy(&it.path, &dest).map_err(|e| e.to_string())?;
                return Ok(Done { id: it.id, moved_to: None, folder: it.folder.clone(), action: "copy".into(), old_name: it.name.clone(), text: format!("複製到 {}/{target}", it.folder) });
            }
            move_file(Path::new(&it.path), &dest).map_err(|e| e.to_string())?;
            Ok(Done {
                id: it.id,
                moved_to: Some(dest.to_string_lossy().to_string()),
                folder: it.folder.clone(),
                action: "move".into(),
                old_name: it.name.clone(),
                text: format!("移動到 {}/{target}", it.folder),
            })
        })();
        match result {
            Ok(d) => done.push(d),
            Err(e) => failed.push((it.name, e)),
        }
    }
    progress(total, total);
    Outcome { done, failed }
}

// ---------------------------------------------------------------- rename

pub const TOKENS: [(&str, &str); 11] = [
    ("date", "20260923"),
    ("time", "174218"),
    ("camera", "ILCE-6400"),
    ("lens", "E 18-135mm"),
    ("focal", "35mm"),
    ("iso", "ISO100"),
    ("fnumber", "f5.6"),
    ("shutter", "1-250s"),
    ("folder", "DCIM"),
    ("original", "DSC01234"),
    ("index", "001"),
];

pub const BUILTIN_PRESETS: [(&str, &str); 5] = [
    ("日期_相機_流水號", "{date}_{camera}_{index}"),
    ("日期_時間", "{date}_{time}"),
    ("資料夾_流水號", "{folder}_{index}"),
    ("日期_原檔名", "{date}_{original}"),
    ("相機_焦段_光圈_快門", "{camera}_{focal}_{fnumber}_{shutter}_{index}"),
];

#[derive(Clone, PartialEq)]
pub struct RenameOptions {
    pub pattern: String,
    pub start: u32,
    pub pad: usize,
    /// "keep" | "lower" | "upper" (the extension)
    pub case: String,
    pub find: String,
    pub replace: String,
}

pub fn base_name(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

pub fn ext_name(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => "",
    }
}

fn sanitize(v: &str) -> String {
    let s: String = v.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shot_date(p: &Photo) -> (String, String) {
    if let Some(dt) = p.field("dateTimeOriginal").and_then(|r| crate::filters::exif_datetime(&r)) {
        return (dt.format("%Y%m%d").to_string(), dt.format("%H%M%S").to_string());
    }
    match crate::filters::local_time(p.mtime).filter(|_| p.mtime > 0.0) {
        Some(d) => (d.format("%Y%m%d").to_string(), d.format("%H%M%S").to_string()),
        None => (String::new(), String::new()),
    }
}

fn token(p: &Photo, key: &str, index: u32, pad: usize, root_name: &str) -> Option<String> {
    let nospace = |s: String| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    Some(match key {
        "date" => shot_date(p).0,
        "time" => shot_date(p).1,
        "camera" => sanitize(&p.field("model").unwrap_or_default()),
        "lens" => sanitize(&p.field("lensModel").unwrap_or_default()),
        "focal" => nospace(p.field("focalLength").unwrap_or_default()),
        "iso" => p.field("iso").map(|v| format!("ISO{v}")).unwrap_or_default(),
        "fnumber" => p.field("fNumber").unwrap_or_default().replace('/', ""),
        // no slashes in a file name: 1/250 s becomes 1-250s
        "shutter" => nospace(p.field("exposureTime").unwrap_or_default().replace('/', "-")),
        "folder" => sanitize(p.folder().rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(root_name)),
        "original" => base_name(&p.name).to_string(),
        "index" => format!("{index:0pad$}"),
        _ => return None,
    })
}

/// "/DSC_(\d+)/i" or a bare pattern. Err = written wrong; Ok(None) = empty.
pub fn parse_regex(text: &str) -> Result<Option<Regex>, ()> {
    let raw = text.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let (body, flags) = match (raw.strip_prefix('/'), raw.rfind('/')) {
        (Some(_), Some(end)) if end > 0 => (&raw[1..end], &raw[end + 1..]),
        _ => (raw, ""),
    };
    if !flags.chars().all(|c| "gimsuy".contains(c)) {
        return Regex::new(raw).map(Some).map_err(|_| ());
    }
    let mut prefix = String::new();
    for (f, inline) in [('i', "i"), ('m', "m"), ('s', "s")] {
        if flags.contains(f) {
            prefix.push_str(inline);
        }
    }
    let body = if prefix.is_empty() { body.to_string() } else { format!("(?{prefix}){body}") };
    Regex::new(&body).map(Some).map_err(|_| ())
}

/// JavaScript replacement ($1, $&, $$) → regex-lite (${1}, ${0}, $$).
fn js_replacement(rep: &str) -> String {
    let mut out = String::new();
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('&') => {
                chars.next();
                out.push_str("${0}");
            }
            Some('$') => {
                chars.next();
                out.push_str("$$");
            }
            Some(d) if d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                    n.push(*d);
                    chars.next();
                }
                out.push_str(&format!("${{{n}}}"));
            }
            _ => out.push_str("$$"),
        }
    }
    out
}

pub fn build_name(p: &Photo, index: u32, o: &RenameOptions, regex: Option<&Regex>, root_name: &str) -> String {
    let braces = Regex::new(r"\{(\w+)\}").expect("static pattern");
    let mut name = braces.replace_all(&o.pattern, |c: &regex_lite::Captures| token(p, &c[1], index, o.pad, root_name).unwrap_or_else(|| c[0].to_string())).to_string();
    if let Some(re) = regex {
        name = re.replace_all(&name, js_replacement(&o.replace).as_str()).to_string();
    }
    // runs of separators come from tokens without a value: tidy them
    let name = sanitize(&name);
    let runs = Regex::new(r"[_\-.]{2,}").expect("static pattern");
    let name = runs.replace_all(&name, "_").trim_matches(['_', '-', '.']).to_string();
    let name = if name.is_empty() { base_name(&p.name).to_string() } else { name };
    let ext = match o.case.as_str() {
        "lower" => ext_name(&p.name).to_lowercase(),
        "upper" => ext_name(&p.name).to_uppercase(),
        _ => ext_name(&p.name).to_string(),
    };
    if ext.is_empty() { name } else { format!("{name}.{ext}") }
}

pub struct Row {
    pub id: u64,
    pub old: String,
    pub new: String,
    pub duplicate: bool,
    pub changed: bool,
}

pub fn build_plan(photos: &[&Photo], o: &RenameOptions, regex: Option<&Regex>, root_name: &str) -> Vec<Row> {
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    photos
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let name = build_name(p, o.start + i as u32, o, regex, root_name);
            let n = seen.entry(name.to_lowercase()).or_default();
            *n += 1;
            Row { id: p.id, old: p.name.clone(), changed: name != p.name, duplicate: *n > 1, new: name }
        })
        .collect()
}

pub struct Renamed {
    pub id: u64,
    pub new_path: String,
    pub old: String,
    pub new: String,
}

/// Rename in place: (id, current path, new name).
pub fn rename(items: Vec<(u64, String, String)>, progress: &dyn Fn(usize, usize)) -> (Vec<Renamed>, Vec<(String, String)>) {
    let (mut done, mut failed) = (vec![], vec![]);
    let total = items.len();
    for (i, (id, path, new_name)) in items.into_iter().enumerate() {
        let p = Path::new(&path);
        let old = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !new_name.is_empty() && new_name != old {
            let dir = p.parent().unwrap_or(Path::new("."));
            // only the case differs: Windows says the name is taken, but it is this file
            let target = if new_name.to_lowercase() == old.to_lowercase() { Ok(new_name.clone()) } else { unique_name(dir, &new_name) };
            let result = target.and_then(|t| {
                let dest = dir.join(&t);
                std::fs::rename(p, &dest).map_err(|e| e.to_string())?;
                Ok(Renamed { id, new_path: dest.to_string_lossy().to_string(), old: old.clone(), new: t })
            });
            match result {
                Ok(r) => done.push(r),
                Err(e) => failed.push((old, e)),
            }
        }
        progress(i + 1, total);
    }
    (done, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Load;

    fn photo(name: &str) -> Photo {
        Photo {
            id: 1,
            path: format!("C:/x/{name}"),
            name: name.into(),
            rel_path: format!("trip/{name}"),
            size: 0,
            mtime: 0.0,
            info: Some(crate::exif::Info { model: Some("ILCE-6400".into()), date_time_original: Some("2026:09:23 17:42:18".into()), exposure_time: Some("1/250 s".into()), ..Default::default() }),
            info_state: Load::Done,
            thumb_state: Load::Idle,
            cat_id: None,
            organized: None,
            dhash: None,
        }
    }

    #[test]
    fn builds_names() {
        let o = RenameOptions { pattern: "{date}_{camera}_{lens}_{index}".into(), start: 7, pad: 3, case: "lower".into(), find: String::new(), replace: String::new() };
        assert_eq!(build_name(&photo("DSC1.JPG"), 7, &o, None, ""), "20260923_ILCE-6400_007.jpg");
        let o2 = RenameOptions { pattern: "{folder}-{shutter}".into(), ..o.clone() };
        assert_eq!(build_name(&photo("a.JPG"), 1, &o2, None, ""), "trip-1-250s.jpg");
        let re = parse_regex("/ilce-(\\d+)/i").unwrap();
        let o3 = RenameOptions { pattern: "{camera}".into(), replace: "A$1".into(), ..o };
        assert_eq!(build_name(&photo("a.JPG"), 1, &o3, re.as_ref(), ""), "A6400.jpg");
        assert!(parse_regex("(").is_err());
    }
}
