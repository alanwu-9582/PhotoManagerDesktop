//! What this session did (moves, copies, marks, renames, exports, settings),
//! in memory only. Marks in a row merge into one entry until two quiet minutes.

use std::time::{Instant, SystemTime};

const MERGE_SECONDS: u64 = 120;

pub struct Entry {
    pub kind: &'static str,
    pub title: String,
    pub items: Vec<(String, String)>,
    pub failed: Vec<(String, String)>,
    pub at: SystemTime,
    updated: Instant,
}

impl Entry {
    pub fn label(&self) -> &'static str {
        match self.kind {
            "organize" => "整理",
            "mark" => "標記",
            "rename" => "改名",
            "export" => "輸出",
            "settings" => "設定",
            other => other,
        }
    }
}

#[derive(Default)]
pub struct History {
    pub entries: Vec<Entry>,
}

pub fn clock(t: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%H:%M:%S").to_string()
}

impl History {
    pub fn add(&mut self, kind: &'static str, title: impl Into<String>, items: Vec<(String, String)>, failed: Vec<(String, String)>) {
        self.entries.push(Entry { kind, title: title.into(), items, failed, at: SystemTime::now(), updated: Instant::now() });
    }

    /// One photo marked (`None`: cleared). The same photo marked again keeps only the last.
    pub fn mark(&mut self, name: &str, category: Option<&str>) {
        let text = category.map(|c| format!("→ {c}")).unwrap_or_else(|| "清除標記".into());
        if let Some(last) = self.entries.last_mut().filter(|e| e.kind == "mark" && e.updated.elapsed().as_secs() < MERGE_SECONDS) {
            last.items.retain(|(n, _)| n != name);
            last.items.push((name.to_string(), text));
            last.updated = Instant::now();
            last.title = format!("標記 {} 張", last.items.len());
            return;
        }
        self.add("mark", "標記 1 張", vec![(name.to_string(), text)], vec![]);
    }

    pub fn as_text(&self) -> String {
        let mut lines = vec![];
        for e in &self.entries {
            lines.push(format!("{}  [{}]  {}", clock(e.at), e.label(), e.title));
            lines.extend(e.items.iter().map(|(a, b)| format!("    {a}  {b}")));
            lines.extend(e.failed.iter().map(|(a, b)| format!("    ✕ {a}  {b}")));
        }
        lines.join("\n")
    }
}
