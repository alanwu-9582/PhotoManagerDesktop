//! Line icons on a 24 grid (EndField rules: stroke 1.75, hard corners), drawn
//! with the painter instead of text glyphs. Paths use M L H V Z (upper case
//! absolute, lower case relative); `C cx cy r` is a circle; a leading `*`
//! fills the shape instead of stroking it.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

const ICONS: &[(&str, &[&str])] = &[
    ("play", &["*M7 4.5L19 12L7 19.5Z"]),
    ("play_outline", &["M7 4.5L19 12L7 19.5Z"]),
    ("pause", &["M8 5v14M16 5v14"]),
    ("stop", &["*M6 6h12v12H6Z"]),
    ("record", &["*C12 12 6"]),
    ("capture", &["M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"]),
    ("script", &["M4 20h4L19 9l-4-4L4 16Z"]),
    ("flow", &["M4 3.5h7v5H4ZM13 15.5h7v5h-7Z", "M7.5 8.5v4h9v3"]),
    ("schedule", &["C12 12 8.5", "M12 7v5l3.5 2.5"]),
    ("loadout", &["C12 12 8.5", "M12 3.5v5M12 15.5v5M3.5 12h5M15.5 12h5"]),
    ("images", &["M3.5 4.5h17v15h-17Z", "M3.5 16l5-5l4 4l3-3l5 5", "M15 7.5h2v2h-2Z"]),
    ("console", &["M3.5 4.5h17v15h-17Z", "M7 9l3 3l-3 3M12 15h5"]),
    ("collapse", &["M3.5 4.5h17v15h-17ZM9 4.5v15", "M16 9l-3 3l3 3"]),
    ("expand", &["M3.5 4.5h17v15h-17ZM9 4.5v15", "M13 9l3 3l-3 3"]),
    ("up", &["M12 19.5V5M6 11l6-6l6 6"]),
    ("down", &["M12 4.5V19M6 13l6 6l6-6"]),
    ("indent", &["M4.5 12H19M13 6l6 6l-6 6"]),
    ("outdent", &["M19.5 12H5M11 6l-6 6l6 6"]),
    ("duplicate", &["M3.5 3.5h12v12h-12Z", "M9.5 6.5v6M6.5 9.5h6", "M19.5 8.5v11h-11"]),
    ("copy", &["M8.5 8.5h12v12h-12Z", "M15.5 8.5v-5h-12v12h5"]),
    ("paste", &["M5 5h14v16H5Z", "M9 3h6v4H9Z"]),
    ("delete", &["M4 6.5h16M9 6.5V4h6v2.5M6 6.5l1 14h10l1-14"]),
    ("left", &["M15 6l-6 6l6 6"]),
    ("right", &["M9 6l6 6l-6 6"]),
    ("fold", &["M6 9l6 6l6-6"]),
    ("branch", &["M7 4V15H18", "M14 11L18 15L14 19"]),
    ("loop", &["M5 10V7H17", "M14 4L17 7L14 10", "M19 14V17H7", "M10 14L7 17L10 20"]),
    ("mouse", &["M7.5 4H16.5V20H7.5Z", "M12 4V10"]),
    ("keyboard", &["M3 7H21V17H3Z", "M6.5 10.5H8M11.25 10.5H12.75M16 10.5H17.5M8 14H16"]),
    ("variable", &["M9 4.5H7.5V10.5L5.5 12L7.5 13.5V19.5H9", "M15 4.5H16.5V10.5L18.5 12L16.5 13.5V19.5H15", "M10.5 9.5L13.5 14.5M13.5 9.5L10.5 14.5"]),
    ("call", &["M4 12H15", "M11 8L15 12L11 16", "M19 5V19"]),
    ("exit", &["M10 5H5V19H10", "M9 12H20", "M16 8L20 12L16 16"]),
    ("stop_circle", &["C12 12 8", "M8.5 12H15.5"]),
    ("blank", &["M5 5H8.5M11 5H13M15.5 5H19V8.5M19 11V13M19 15.5V19H15.5M13 19H11M8.5 19H5V15.5M5 13V11M5 8.5V5"]),
    ("note", &["M5 5H19V19H5Z", "M8 9H16M8 12H16M8 15H13"]),
    ("layers", &["M12 4L20 8L12 12L4 8Z", "M4 12L12 16L20 12", "M4 16L12 20L20 16"]),
    ("plus", &["M12 5v14M5 12h14"]),
    ("close", &["M6 6l12 12M18 6L6 18"]),
    ("check", &["M5 12.5l4.5 4.5L19 7.5"]),
    ("search", &["M4 4h11v11H4ZM15 15l5.5 5.5"]),
    ("target", &["M12 3v6M12 15v6M3 12h6M15 12h6"]),
    // photo manager
    ("image", &["M3.5 4.5h17v15h-17Z", "M3.5 16l5-5l4 4l3-3l5 5", "C15.5 8.5 1.5"]),
    ("chart", &["M4 4v16h16", "M8 16v-5M12 16V8M16 16v-8"]),
    ("tags", &["M4 4h8l8 8l-8 8l-8-8Z", "C8.5 8.5 1.5"]),
    ("rename", &["M4 7h16M4 12h10M4 17h6", "M15 19l5-5l-2-2l-5 5v2Z"]),
    ("crop", &["M7 3v14h14", "M3 7h14v14"]),
    ("adjust", &["M5 4v16M12 4v16M19 4v16", "M3 8h4M10 15h4M17 10h4"]),
    ("aperture", &["C12 12 8.5", "M12 3.5l3 6M20 10.5l-6.5 1.5M17 19l-4.5-5M7 19.5l2.5-6M4 10l6 2.5M12 3.5l-2.5 9"]),
    ("frame", &["M3.5 3.5h17v17h-17Z", "M7 7h10v8H7Z", "M7 18h6"]),
    ("settings", &["C12 12 3", "M12 3v4M12 17v4M3 12h4M17 12h4M5.5 5.5l3 3M15.5 15.5l3 3M18.5 5.5l-3 3M8.5 15.5l-3 3"]),
    ("folder", &["M3.5 5.5h6l2 2.5h9v11.5h-17Z"]),
    ("files", &["M6.5 3.5h9l4 4v13h-13Z", "M15.5 3.5v4h4"]),
    ("refresh", &["M19 4v5h-5", "M19 9L16 5.5H8L4.5 9v6L8 18.5h8l3-3.5"]),
    ("filter", &["M4 5h16l-6 7.5v6l-4 1.5v-7.5Z"]),
    ("grid", &["M4 4h7v7H4ZM13 4h7v7h-7ZM4 13h7v7H4ZM13 13h7v7h-7Z"]),
    ("list", &["M4 6h16M4 12h16M4 18h16"]),
    ("eye", &["M2.5 12l4.5-5.5h10l4.5 5.5l-4.5 5.5H7Z", "C12 12 2.5"]),
    ("eye_off", &["M2.5 12l4.5-5.5h10l4.5 5.5l-4.5 5.5H7Z", "M4 20L20 4"]),
    ("rotate_left", &["M4 4v5h5", "M4.5 9L8 5.5h8l3.5 3.5v6L16 18.5H9"]),
    ("rotate_right", &["M20 4v5h-5", "M19.5 9L16 5.5H8L4.5 9v6L8 18.5h7"]),
    ("flip_h", &["M12 3v18", "M9 7L4 12l5 5Z", "M15 7l5 5l-5 5Z"]),
    ("flip_v", &["M3 12h18", "M7 9l5-5l5 5Z", "M7 15l5 5l5-5Z"]),
    ("palette", &["M4 4h7v7H4ZM13 4h7v7h-7ZM4 13h7v7H4Z", "*M13 13h7v7h-7Z"]),
    ("info", &["C12 12 8.5", "M12 11v6M12 7.5v1"]),
    ("external", &["M13 4h7v7M20 4l-9 9", "M18 14v6H4V6h6"]),
    ("save", &["M4 4h13l3 3v13H4Z", "M8 4v5h7V4M7 20v-6h10v6"]),
    ("stash", &["M4 8h16v12H4Z", "M7 4h10M12 11v6M9 14l3 3l3-3"]),
    ("reset", &["M4 4v5h5", "M4.5 9L8 5.5h8l3.5 3.5v6L16 18.5H9", "M12 9v3.5l2.5 1.5"]),
    ("sun", &["C12 12 4", "M12 2.5v2.5M12 19v2.5M2.5 12H5M19 12h2.5M5.3 5.3l1.8 1.8M16.9 16.9l1.8 1.8M18.7 5.3l-1.8 1.8M7.1 16.9l-1.8 1.8"]),
    ("moon", &["M14 3.5L8.5 4.5L4.5 8.5v6l4 4h6l5-4.5l-5-1.5l-2.5-3.5Z"]),
    ("auto", &["C12 12 8.5", "*M12 3.5L12 20.5L18 18L20.5 12L18 6Z"]),
    ("download", &["M12 4v12M7 11l5 5l5-5", "M4 15v5h16v-5"]),
    ("zoom", &["C10.5 10.5 6.5", "M15.5 15.5l5 5"]),
];

/// The icon that stands for a glyph the code used to show as text.
pub fn for_glyph(glyph: &str) -> Option<&'static str> {
    // an icon's own name works too
    if let Some((name, _)) = ICONS.iter().find(|(n, _)| *n == glyph) {
        return Some(name);
    }
    Some(match glyph.trim() {
        "↑" => "up",
        "↓" => "down",
        "→" => "indent",
        "←" => "outdent",
        "⧉" => "duplicate",
        "⎘" => "copy",
        "📋" => "paste",
        "🗑" => "delete",
        "✕" => "close",
        "＋" | "+" => "plus",
        "«" => "collapse",
        "»" => "expand",
        "✎" => "script",
        "⤵" => "flow",
        "🕒" => "schedule",
        "◎" => "loadout",
        "🖼" => "images",
        "☰" => "console",
        "▶" => "play",
        "▷" => "play_outline",
        "⏸" => "pause",
        "⏹" => "stop",
        "⏺" => "record",
        "⬚" => "capture",
        "⌖" => "target",
        "▸" => "right",
        "▾" => "fold",
        "≋" => "layers",
        _ => return None,
    })
}

/// Draw `name` filling the square `rect` (the 24 grid scales to it).
pub fn paint(painter: &Painter, rect: Rect, name: &str, color: Color32) {
    let Some((_, paths)) = ICONS.iter().find(|(n, _)| *n == name) else { return };
    let scale = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - vec2(12.0, 12.0) * scale;
    let at = |x: f32, y: f32| origin + vec2(x, y) * scale;
    let stroke = Stroke::new((1.75 * scale).max(1.2), color);
    for path in *paths {
        let (fill, path) = match path.strip_prefix('*') {
            Some(rest) => (true, rest),
            None => (false, *path),
        };
        if let Some(circle) = path.strip_prefix('C') {
            let n: Vec<f32> = circle.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            let (center, radius) = (at(n[0], n[1]), n[2] * scale);
            if fill {
                painter.circle_filled(center, radius, color);
            } else {
                painter.circle_stroke(center, radius, stroke);
            }
            continue;
        }
        for (points, closed) in parse(path) {
            let points: Vec<Pos2> = points.iter().map(|p| at(p.x, p.y)).collect();
            if fill {
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            } else if closed {
                painter.add(Shape::closed_line(points, stroke));
            } else {
                painter.add(Shape::line(points, stroke));
            }
        }
    }
}

/// Sub-paths of an SVG path that only uses M L H V Z.
fn parse(path: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut tokens = vec![];
    let mut number = String::new();
    let flush = |number: &mut String, tokens: &mut Vec<Token>| {
        if !number.is_empty() {
            tokens.push(Token::Num(number.parse().unwrap_or(0.0)));
            number.clear();
        }
    };
    for c in path.chars() {
        match c {
            'M' | 'm' | 'L' | 'l' | 'H' | 'h' | 'V' | 'v' | 'Z' | 'z' => {
                flush(&mut number, &mut tokens);
                tokens.push(Token::Cmd(c));
            }
            '-' => {
                flush(&mut number, &mut tokens);
                number.push(c);
            }
            '.' if number.contains('.') => {
                flush(&mut number, &mut tokens);
                number.push(c);
            }
            ' ' | ',' => flush(&mut number, &mut tokens),
            _ => number.push(c),
        }
    }
    flush(&mut number, &mut tokens);

    let mut out: Vec<(Vec<Pos2>, bool)> = vec![];
    let mut current = vec![];
    let (mut pen, mut start) = (pos2(0.0, 0.0), pos2(0.0, 0.0));
    let mut cmd = 'M';
    let mut i = 0;
    let num = |i: &mut usize| -> f32 {
        let v = match tokens.get(*i) {
            Some(Token::Num(v)) => *v,
            _ => 0.0,
        };
        *i += 1;
        v
    };
    while i < tokens.len() {
        if let Token::Cmd(c) = tokens[i] {
            cmd = c;
            i += 1;
            if c == 'Z' || c == 'z' {
                if current.len() > 1 {
                    out.push((std::mem::take(&mut current), true));
                }
                pen = start;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pen } else { pos2(0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            'M' => {
                if current.len() > 1 {
                    out.push((std::mem::take(&mut current), false));
                }
                current.clear();
                let (x, y) = (num(&mut i), num(&mut i));
                pen = base + vec2(x, y);
                start = pen;
                current.push(pen);
                // further pairs after a move are lines
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let (x, y) = (num(&mut i), num(&mut i));
                pen = base + vec2(x, y);
                current.push(pen);
            }
            'H' => {
                let x = num(&mut i);
                pen = pos2(if rel { pen.x + x } else { x }, pen.y);
                current.push(pen);
            }
            'V' => {
                let y = num(&mut i);
                pen = pos2(pen.x, if rel { pen.y + y } else { y });
                current.push(pen);
            }
            _ => i += 1,
        }
    }
    if current.len() > 1 {
        out.push((current, false));
    }
    out
}

enum Token {
    Cmd(char),
    Num(f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths() {
        let paths = parse("M4 4h11v11H4ZM15 15l5.5 5.5");
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].0, vec![pos2(4.0, 4.0), pos2(15.0, 4.0), pos2(15.0, 15.0), pos2(4.0, 15.0)]);
        assert!(paths[0].1);
        assert_eq!(paths[1].0, vec![pos2(15.0, 15.0), pos2(20.5, 20.5)]);
        // implicit line after a move, and ".5.5" as two numbers
        assert_eq!(parse("M1 1 2 2")[0].0, vec![pos2(1.0, 1.0), pos2(2.0, 2.0)]);
        assert_eq!(parse("M0 0l.5.5")[0].0[1], pos2(0.5, 0.5));
        assert!(ICONS.iter().all(|(_, p)| !p.is_empty()));
        // every glyph maps to a drawn icon
        for glyph in ["↑", "↓", "→", "←", "⧉", "⎘", "📋", "🗑", "✕", "＋", "«", "»", "✎", "⤵", "🕒", "◎", "🖼", "☰", "▶", "▷", "⏸", "⏹", "⏺", "⬚", "⌖"] {
            let name = for_glyph(glyph).unwrap();
            assert!(ICONS.iter().any(|(n, _)| *n == name), "{name}");
        }
    }
}
