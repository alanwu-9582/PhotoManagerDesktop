//! JSON files: read leniently, write atomically (temp file, then rename), so
//! a crash never leaves half a file. Settings stay in memory and are written
//! when they change.

use serde_json::{Map, Value, json};
use std::path::Path;

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

pub fn write_json(path: &Path, data: &Value) -> bool {
    let Some(dir) = path.parent() else { return false };
    let _ = std::fs::create_dir_all(dir);
    let tmp = path.with_extension("json.tmp");
    let Ok(text) = serde_json::to_string_pretty(data) else { return false };
    std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

pub struct Settings {
    data: Map<String, Value>,
}

fn defaults() -> Map<String, Value> {
    let v = json!({
        "recursive": true,
        "lastFolder": null,
        "recentFolders": [],
        "fields": null,
        "columns": 4,
        "manageColumns": 3,
        "sidebarCollapsed": false,
        "theme": "system",
        "accent": "#fffa00",
        "photoGroup": "none",
        "renamePresets": null,
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        crate::paths::config().join("settings.json")
    }

    pub fn load() -> Settings {
        let mut data = defaults();
        if let Some(Value::Object(saved)) = read_json(&Self::path()) {
            for (k, v) in saved {
                // keys the Python version wrote that this one does not know are kept as they are
                data.insert(k, v);
            }
        }
        Settings { data }
    }

    pub fn get(&self, key: &str) -> &Value {
        self.data.get(key).unwrap_or(&Value::Null)
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }

    pub fn int(&self, key: &str) -> i64 {
        self.get(key).as_i64().unwrap_or(0)
    }

    pub fn text(&self, key: &str) -> String {
        self.get(key).as_str().unwrap_or("").to_string()
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if self.data.get(key) == Some(&value) {
            return;
        }
        self.data.insert(key.to_string(), value);
        write_json(&Self::path(), &Value::Object(self.data.clone()));
    }

    pub fn remember_folder(&mut self, path: &str) {
        let mut recent: Vec<Value> = self.get("recentFolders").as_array().cloned().unwrap_or_default();
        recent.retain(|p| p.as_str() != Some(path));
        recent.insert(0, json!(path));
        recent.truncate(8);
        self.data.insert("recentFolders".into(), Value::Array(recent));
        self.set("lastFolder", json!(path));
        write_json(&Self::path(), &Value::Object(self.data.clone()));
    }

    pub fn recent(&self) -> Vec<String> {
        self.get("recentFolders").as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
    }
}

/// "1.2 MB"
pub fn fmt_bytes(n: u64) -> String {
    if n == 0 {
        return "0 B".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} {}", units[i]) } else { format!("{v:.1} {}", units[i]) }
}
