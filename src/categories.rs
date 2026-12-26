//! Category profiles. Photos remember a category's stable id, so renaming or
//! reordering never loses a mark. Sources, in order: the user's
//! categories.json, the bundled assets/categories.json, a built-in fallback.
//! Keys follow the order (1 2 3 … w e r …); trash is always q and _廢片.

use crate::paths;
use crate::store::{read_json, write_json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const ACTIONS: [&str; 3] = ["move", "copy", "keep"];
const KEY_POOL: &str = "1234567890wertyuiopasdfghjklzxcvbnm";
pub const PALETTE: [&str; 9] = ["#87d1ff", "#7dff95", "#ffbc5e", "#ff8080", "#c9a3ff", "#5eead4", "#f0abfc", "#fde047", "#94a3b8"];
pub const DEFAULT_PROFILE: &str = "預設";
const TRASH_NAME: &str = "廢片";
const TRASH_FOLDER: &str = "_廢片";

pub const TEMPLATES: [(&str, &[(&str, &str)]); 3] = [
    ("旅遊", &[("風景", "#87d1ff"), ("人像", "#f0abfc"), ("美食", "#ffbc5e"), ("街拍", "#7dff95"), ("建築", "#c9a3ff")]),
    ("活動攝影", &[("舞台", "#87d1ff"), ("觀眾", "#7dff95"), ("合照", "#ffbc5e"), ("花絮", "#c9a3ff"), ("精選", "#fde047")]),
    ("作品整理", &[("精選", "#fde047"), ("候選", "#87d1ff"), ("待修圖", "#ffbc5e"), ("已發佈", "#7dff95")]),
];

pub fn action_label(action: &str) -> &'static str {
    match action {
        "copy" => "複製",
        "keep" => "只標記",
        _ => "移動",
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    pub key: String,
    pub name: String,
    pub folder: String,
    pub color: String,
    pub action: String,
    #[serde(default)]
    pub is_trash: bool,
}

impl Category {
    pub fn color32(&self) -> eframe::egui::Color32 {
        parse_hex(&self.color).unwrap_or(eframe::egui::Color32::GRAY)
    }
}

pub fn parse_hex(text: &str) -> Option<eframe::egui::Color32> {
    let h = text.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(eframe::egui::Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut x = nanos ^ SEQ.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let chars: Vec<char> = "abcdefghijklmnopqrstuvwxyz0123456789".chars().collect();
    let mut id = String::from("cat_");
    for _ in 0..10 {
        // xorshift: enough to keep ids apart, not a secret
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        id.push(chars[(x % 36) as usize]);
    }
    id
}

/// Characters neither Windows nor macOS allow, and trailing dots / spaces.
pub fn sanitize_folder(name: &str) -> String {
    let s: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).filter(|c| !c.is_control()).collect();
    let s = s.trim().trim_end_matches(['.', ' ']).to_string();
    let s = if s.is_empty() { "未命名".to_string() } else { s };
    s.chars().take(80).collect()
}

fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn normalize_one(raw: &Value, index: usize) -> Category {
    let s = |k: &str| raw.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let name = s("name").trim().to_string();
    let name = if name.is_empty() { format!("分類 {}", index + 1) } else { name };
    let is_trash = raw.get("isTrash") == Some(&json!(true)) || s("name") == TRASH_NAME || s("folder") == TRASH_FOLDER;
    let action = if ACTIONS.contains(&s("action").as_str()) { s("action") } else { "move".into() };
    let color = if is_hex(&s("color")) { s("color") } else { PALETTE[index % PALETTE.len()].into() };
    let id = if s("id").is_empty() { new_id() } else { s("id") };
    if is_trash {
        return Category { id, key: "q".into(), name: TRASH_NAME.into(), folder: TRASH_FOLDER.into(), color, action: "move".into(), is_trash: true };
    }
    Category { id, key: s("key").chars().take(1).collect(), folder: sanitize_folder(&name), name, color, action, is_trash: false }
}

fn apply_fixed_rules(items: Vec<Category>) -> Vec<Category> {
    let trash = items.iter().find(|c| c.is_trash).cloned();
    let mut normal: Vec<Category> = items.into_iter().filter(|c| !c.is_trash).collect();
    for (i, c) in normal.iter_mut().enumerate() {
        c.key = KEY_POOL.chars().nth(i).map(String::from).unwrap_or_default();
        c.folder = sanitize_folder(&c.name);
    }
    if let Some(mut t) = trash {
        (t.key, t.name, t.folder, t.action) = ("q".into(), TRASH_NAME.into(), TRASH_FOLDER.into(), "move".into());
        normal.push(t);
    }
    normal
}

fn normalize_list(arr: Option<&Value>) -> Vec<Category> {
    let Some(arr) = arr.and_then(Value::as_array) else { return vec![] };
    let mut used = std::collections::HashSet::new();
    let (mut normal, mut trash) = (vec![], None);
    for (i, raw) in arr.iter().take(40).enumerate() {
        let mut c = normalize_one(raw, i);
        while used.contains(&c.id) {
            c.id = new_id();
        }
        used.insert(c.id.clone());
        if c.is_trash {
            trash = trash.or(Some(c));
        } else {
            normal.push(c);
        }
    }
    let n = normal.len();
    normal.push(trash.unwrap_or_else(|| normalize_one(&json!({"isTrash": true, "color": "#ff8080"}), n)));
    apply_fixed_rules(normal)
}

fn fallback() -> Value {
    json!([
        {"name": "機器人特寫", "color": "#87d1ff"},
        {"name": "賽場動態", "color": "#7dff95"},
        {"name": "團隊合照", "color": "#ffbc5e"},
        {"isTrash": true, "color": "#ff8080"}
    ])
}

pub struct Categories {
    pub items: Vec<Category>,
    pub profiles: Vec<(String, Vec<Category>)>,
    pub active: String,
    /// bumped on every change, so pages can tell
    pub version: u64,
}

fn user_path() -> std::path::PathBuf {
    paths::config().join("categories.json")
}

fn profiles_path() -> std::path::PathBuf {
    paths::config().join("category_profiles.json")
}

impl Categories {
    pub fn load() -> Categories {
        let saved = read_json(&user_path());
        let mut items = normalize_list(saved.as_ref().and_then(|v| v.get("categories")));
        if items.is_empty() {
            items = Self::defaults();
        }
        let data = read_json(&profiles_path());
        let mut profiles = vec![];
        if let Some(map) = data.as_ref().and_then(|d| d.get("profiles")).and_then(Value::as_object) {
            for (name, list) in map {
                profiles.push((name.clone(), normalize_list(Some(list))));
            }
        }
        let active = data.as_ref().and_then(|d| d.get("active")).and_then(Value::as_str).unwrap_or("").to_string();
        let active = if profiles.iter().any(|(n, _)| *n == active) {
            active
        } else if let Some((first, _)) = profiles.first() {
            first.clone()
        } else {
            profiles.push((DEFAULT_PROFILE.into(), items.clone()));
            DEFAULT_PROFILE.into()
        };
        Categories { items, profiles, active, version: 0 }
    }

    pub fn defaults() -> Vec<Category> {
        let bundled: Option<Value> = serde_json::from_str(include_str!("../assets/categories.json")).ok();
        let parsed = normalize_list(bundled.as_ref().and_then(|v| v.get("categories")));
        if parsed.is_empty() { normalize_list(Some(&fallback())) } else { parsed }
    }

    /// Save this set, and into the active profile: editing categories edits the profile.
    pub fn save(&mut self) {
        write_json(&user_path(), &json!({"version": 2, "categories": self.items}));
        let items = self.items.clone();
        match self.profiles.iter_mut().find(|(n, _)| *n == self.active) {
            Some(p) => p.1 = items,
            None => self.profiles.push((self.active.clone(), items)),
        }
        self.save_profiles();
        self.version += 1;
    }

    fn save_profiles(&self) {
        let map: serde_json::Map<String, Value> = self.profiles.iter().map(|(n, l)| (n.clone(), json!(l))).collect();
        write_json(&profiles_path(), &json!({"version": 1, "active": self.active, "profiles": map}));
    }

    pub fn by_id(&self, id: &str) -> Option<&Category> {
        self.items.iter().find(|c| c.id == id)
    }

    pub fn by_key(&self, key: &str) -> Option<&Category> {
        let k = key.to_lowercase();
        if k.chars().count() != 1 {
            return None;
        }
        self.items.iter().find(|c| c.key.to_lowercase() == k)
    }

    pub fn switch(&mut self, name: &str) {
        if name == self.active {
            return;
        }
        let Some((_, list)) = self.profiles.iter().find(|(n, _)| n == name) else { return };
        self.items = if list.is_empty() { Self::defaults() } else { list.clone() };
        self.active = name.into();
        self.save();
    }

    fn unique(&self, name: &str) -> String {
        let name: String = name.trim().chars().take(40).collect();
        let base = if name.is_empty() { "新的設定檔".to_string() } else { name };
        let (mut out, mut n) = (base.clone(), 2);
        while self.profiles.iter().any(|(p, _)| *p == out) {
            out = format!("{base} {n}");
            n += 1;
        }
        out
    }

    /// `template`: a TEMPLATES name, or DEFAULT_PROFILE for the bundled set; `copy`: copy this set.
    pub fn create_profile(&mut self, name: &str, template: Option<&str>, copy: bool) -> String {
        let name = self.unique(name);
        let raw: Value = if copy {
            json!(self.items.iter().map(|c| { let mut c = c.clone(); c.id = new_id(); c }).collect::<Vec<_>>())
        } else if template == Some(DEFAULT_PROFILE) {
            json!(Self::defaults().into_iter().map(|mut c| { c.id = new_id(); c }).collect::<Vec<_>>())
        } else if let Some((_, list)) = TEMPLATES.iter().find(|(t, _)| Some(*t) == template) {
            json!(list.iter().map(|(n, c)| json!({"name": n, "color": c, "action": "move"})).collect::<Vec<_>>())
        } else {
            json!([])
        };
        self.profiles.push((name.clone(), normalize_list(Some(&raw))));
        self.switch(&name);
        name
    }

    pub fn rename_profile(&mut self, old: &str, new: &str) {
        let new_trim = new.trim();
        if new_trim.is_empty() || new_trim == old {
            return;
        }
        let new = self.unique(new_trim);
        if let Some(p) = self.profiles.iter_mut().find(|(n, _)| n == old) {
            p.0 = new.clone();
            if self.active == old {
                self.active = new;
            }
            self.save_profiles();
            self.version += 1;
        }
    }

    pub fn delete_profile(&mut self, name: &str) {
        if self.profiles.len() <= 1 {
            return;
        }
        self.profiles.retain(|(n, _)| n != name);
        if self.active == name {
            let first = self.profiles[0].0.clone();
            self.active.clear();
            self.switch(&first);
        } else {
            self.save_profiles();
            self.version += 1;
        }
    }

    pub fn add(&mut self) {
        let n = self.items.len();
        let cat = normalize_one(&json!({"name": "新分類", "color": PALETTE[n % PALETTE.len()]}), n);
        self.items.insert(n.saturating_sub(1), cat);
        self.items = apply_fixed_rules(std::mem::take(&mut self.items));
        self.save();
    }

    pub fn update(&mut self, id: &str, name: Option<&str>, color: Option<&str>, action: Option<&str>) {
        let Some(c) = self.items.iter_mut().find(|c| c.id == id) else { return };
        if let Some(n) = name.filter(|_| !c.is_trash) {
            c.name = n.chars().take(60).collect();
        }
        if let Some(col) = color.filter(|c| is_hex(c)) {
            c.color = col.into();
        }
        if let Some(a) = action.filter(|a| ACTIONS.contains(a) && !c.is_trash) {
            c.action = a.into();
        }
        self.items = apply_fixed_rules(std::mem::take(&mut self.items));
        self.save();
    }

    pub fn move_by(&mut self, id: &str, delta: isize) {
        let Some(i) = self.items.iter().position(|c| c.id == id) else { return };
        let j = i as isize + delta;
        if self.items[i].is_trash || j < 0 || j as usize >= self.items.len() || self.items[j as usize].is_trash {
            return;
        }
        let c = self.items.remove(i);
        self.items.insert(j as usize, c);
        self.items = apply_fixed_rules(std::mem::take(&mut self.items));
        self.save();
    }

    pub fn remove(&mut self, id: &str) {
        if self.by_id(id).is_none_or(|c| c.is_trash) {
            return;
        }
        self.items.retain(|c| c.id != id);
        self.items = apply_fixed_rules(std::mem::take(&mut self.items));
        self.save();
    }

    pub fn reset(&mut self) {
        self.items = Self::defaults().into_iter().map(|mut c| { c.id = new_id(); c }).collect();
        self.save();
    }

    pub fn to_json(&self) -> String {
        let out: Vec<Value> = self
            .items
            .iter()
            .map(|c| {
                let mut v = json!({"key": c.key, "name": c.name, "folder": c.folder, "color": c.color, "action": c.action});
                if c.is_trash {
                    v["isTrash"] = json!(true);
                }
                v
            })
            .collect();
        serde_json::to_string_pretty(&json!({"version": 2, "categories": out})).unwrap_or_default()
    }

    pub fn import_json(&mut self, text: &str) -> Result<(), String> {
        let data: Value = serde_json::from_str(text).map_err(|_| "不是合法的 JSON 檔案".to_string())?;
        let arr = if data.is_array() { Some(&data) } else { data.get("categories") };
        let parsed = normalize_list(arr);
        // a list with only the trash it adds itself has nothing in it
        if arr.and_then(Value::as_array).is_none_or(|a| a.is_empty()) {
            return Err("JSON 裡找不到任何分類（需要 categories 陣列）".into());
        }
        self.items = parsed;
        self.save();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        let list = normalize_list(Some(&json!([{"name": "A"}, {"name": "廢片"}, {"name": "B/C", "action": "copy"}])));
        assert_eq!(list.len(), 3);
        assert_eq!((list[0].key.as_str(), list[1].key.as_str()), ("1", "2"));
        assert_eq!(list[1].folder, "B_C");
        assert!(list[2].is_trash && list[2].key == "q");
        assert_eq!(sanitize_folder(" a. "), "a");
        assert_eq!(sanitize_folder(""), "未命名");
    }
}
