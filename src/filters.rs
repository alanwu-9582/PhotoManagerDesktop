//! Photo filters and grouping.
//!
//! A filter is field + value + include/exclude: several includes on one field
//! are OR, different fields are AND, an exclude always removes. The values to
//! pick from come from the photos loaded, so no choice ever matches nothing.
//!
//! Grouping maps photo → group name; "similar" sorts by shot time and joins
//! neighbours that look alike (dHash) or are a burst from the same camera.

use crate::categories::Categories;
use crate::library::{Photo, nat_key};
use chrono::{Local, NaiveDateTime, TimeZone};

pub const FILTER_FIELDS: [(&str, &str); 14] = [
    ("model", "相機型號"),
    ("lensModel", "鏡頭"),
    ("focalLength", "焦段"),
    ("fNumber", "光圈"),
    ("exposureTime", "快門"),
    ("iso", "ISO"),
    ("whiteBalance", "白平衡"),
    ("exposureProgram", "曝光模式"),
    ("creativeStyle", "創意風格"),
    ("make", "製造商"),
    ("__date", "拍攝日期"),
    ("__ext", "檔案格式"),
    ("__cat", "分類"),
    ("__dir", "資料夾"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub field: String,
    pub value: String,
    pub exclude: bool,
}

/// "2026:09:23 17:42:18" → (date, time)
pub fn exif_datetime(raw: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(raw.get(..19)?, "%Y:%m:%d %H:%M:%S").ok().or_else(|| NaiveDateTime::parse_from_str(raw.get(..19)?, "%Y:%m:%dT%H:%M:%S").ok())
}

fn date_of(p: &Photo) -> Option<String> {
    let raw = p.field("dateTimeOriginal").or_else(|| p.info.as_ref().and_then(|i| i.date_time.clone()))?;
    let (y, rest) = (raw.get(..4)?, raw.get(5..10)?);
    if !y.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("{y}-{}-{}", &rest[..2], &rest[3..5]))
}

pub fn value_of(p: &Photo, key: &str, cats: &Categories) -> Option<String> {
    match key {
        "__date" => date_of(p),
        "__ext" => Some(p.ext()).filter(|e| !e.is_empty()),
        "__cat" => match &p.cat_id {
            None => Some("未分類".into()),
            Some(id) => cats.by_id(id).map(|c| c.name.clone()),
        },
        "__dir" => Some(if p.folder().is_empty() { "（最上層）".into() } else { p.folder().to_string() }),
        "iso" => p.field("iso").map(|v| format!("ISO {v}")),
        k => p.field(k),
    }
}

/// (value, count), most common first.
pub fn options_for(key: &str, photos: &[Photo], cats: &Categories) -> Vec<(String, usize)> {
    let mut counts: std::collections::HashMap<String, usize> = Default::default();
    for p in photos {
        if let Some(v) = value_of(p, key, cats) {
            *counts.entry(v).or_default() += 1;
        }
    }
    let mut out: Vec<_> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| nat_key(&a.0).cmp(&nat_key(&b.0))));
    out
}

pub fn matches(p: &Photo, filters: &[Filter], cats: &Categories) -> bool {
    let mut includes: Vec<(&str, Vec<&str>)> = vec![];
    for f in filters.iter().filter(|f| !f.field.is_empty() && !f.value.is_empty()) {
        if f.exclude {
            if value_of(p, &f.field, cats).as_deref() == Some(f.value.as_str()) {
                return false;
            }
        } else {
            match includes.iter_mut().find(|(k, _)| *k == f.field) {
                Some((_, v)) => v.push(&f.value),
                None => includes.push((&f.field, vec![&f.value])),
            }
        }
    }
    includes.iter().all(|(k, wanted)| value_of(p, k, cats).is_some_and(|v| wanted.contains(&v.as_str())))
}

// ---------------------------------------------------------------- grouping

pub const GROUPS: [(&str, &str); 8] = [
    ("none", "不分組"),
    ("folder", "資料夾"),
    ("date", "拍攝日期"),
    ("camera", "相機型號"),
    ("lens", "鏡頭"),
    ("category", "分類"),
    ("format", "檔案格式"),
    ("similar", "相似照片"),
];
const SIMILAR_BITS: u32 = 12;
const BURST_SECONDS: f64 = 1.5;

pub fn shot_time(p: &Photo) -> f64 {
    p.field("dateTimeOriginal")
        .and_then(|raw| exif_datetime(&raw))
        .and_then(|dt| Local.from_local_datetime(&dt).single())
        .map(|t| t.timestamp() as f64)
        .unwrap_or(p.mtime)
}

pub fn local_time(secs: f64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_opt(secs as i64, 0).single()
}

fn key_of(p: &Photo, how: &str, cats: &Categories) -> String {
    match how {
        "folder" => if p.folder().is_empty() { "（最上層）".into() } else { p.folder().into() },
        "date" => date_of(p)
            .filter(|_| p.field("dateTimeOriginal").is_some())
            .or_else(|| (p.mtime > 0.0).then(|| local_time(p.mtime).map(|t| t.format("%Y-%m-%d").to_string())).flatten())
            .unwrap_or_else(|| "（不明）".into()),
        "camera" => p.field("model").unwrap_or_else(|| "（沒有 EXIF）".into()),
        "lens" => p.field("lensModel").unwrap_or_else(|| "（沒有鏡頭資訊）".into()),
        "category" => {
            if let Some(o) = &p.organized {
                return format!("已整理 · {}", o.folder);
            }
            p.cat_id.as_deref().and_then(|id| cats.by_id(id)).map(|c| c.name.clone()).unwrap_or_else(|| "未分類".into())
        }
        "format" => Some(p.ext()).filter(|e| !e.is_empty()).unwrap_or_else(|| "（其他）".into()),
        _ => String::new(),
    }
}

/// Groups as (key, title, photo indexes into `photos`).
pub fn group(photos: &[Photo], how: &str, cats: &Categories) -> Vec<(String, String, Vec<usize>)> {
    if how == "similar" {
        return similar(photos);
    }
    let mut keys: Vec<String> = vec![];
    let mut buckets: std::collections::HashMap<String, Vec<usize>> = Default::default();
    for (i, p) in photos.iter().enumerate() {
        let k = key_of(p, how, cats);
        if !buckets.contains_key(&k) {
            keys.push(k.clone());
        }
        buckets.entry(k).or_default().push(i);
    }
    let unknown = |k: &String| k.starts_with('（') || k.starts_with('(');
    match how {
        "folder" | "format" => keys.sort_by_cached_key(|k| (unknown(k), nat_key(k))),
        "date" => keys.sort_by_cached_key(|k| (unknown(k), k.clone())),
        "category" => {
            let order = |k: &String| cats.items.iter().position(|c| c.name == *k).unwrap_or(99);
            keys.sort_by_cached_key(|k| (k.starts_with("已整理"), k == "未分類", order(k), k.clone()));
        }
        _ => keys.sort_by_cached_key(|k| (usize::MAX - buckets[k].len(), nat_key(k))),
    }
    keys.into_iter().map(|k| (format!("{how}:{k}"), k.clone(), buckets.remove(&k).unwrap_or_default())).collect()
}

fn similar(photos: &[Photo]) -> Vec<(String, String, Vec<usize>)> {
    let mut order: Vec<usize> = (0..photos.len()).collect();
    let times: Vec<f64> = photos.iter().map(shot_time).collect();
    order.sort_by(|a, b| times[*a].total_cmp(&times[*b]).then_with(|| nat_key(&photos[*a].rel_path).cmp(&nat_key(&photos[*b].rel_path))));
    let mut runs: Vec<Vec<usize>> = vec![];
    let mut cur: Vec<usize> = vec![];
    for &i in &order {
        if let Some(&prev) = cur.last() {
            let (p, q) = (&photos[i], &photos[prev]);
            let close = matches!((p.dhash, q.dhash), (Some(a), Some(b)) if a != 0 && b != 0 && (a ^ b).count_ones() <= SIMILAR_BITS);
            let burst = (times[i] - times[prev]).abs() <= BURST_SECONDS && p.field("model") == q.field("model");
            if !(close || burst) {
                runs.push(std::mem::take(&mut cur));
            }
        }
        cur.push(i);
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    let (mut out, mut singles) = (vec![], vec![]);
    for run in runs {
        if run.len() < 2 {
            singles.extend(run);
            continue;
        }
        let first = &photos[run[0]];
        let t = times[run[0]];
        let when = if t > 0.0 { local_time(t).map(|d| d.format("%m/%d %H:%M:%S").to_string()).unwrap_or_default() } else { first.name.clone() };
        out.push((format!("similar:{}", first.id), format!("{when} · {}", first.name), run));
    }
    if !singles.is_empty() {
        out.push(("similar:__single".into(), "單張（沒有相似的）".into(), singles));
    }
    out
}
