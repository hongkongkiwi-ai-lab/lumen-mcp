//! Lumen note text utilities: ID generation, preview/info/links extraction, tags, and tasks.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::OnceLock;

const ID_ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
pub const PREVIEW_VERSION: u32 = 6;

pub fn new_id(len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; len];
    getrandom::getrandom(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(buf
        .into_iter()
        .map(|b| ID_ALPHABET[(b as usize) % ID_ALPHABET.len()] as char)
        .collect())
}

pub fn clean_title(raw: &str) -> String {
    static WS: OnceLock<Regex> = OnceLock::new();
    let re = WS.get_or_init(|| Regex::new(r"[\r\n\t]+").unwrap());
    re.replace_all(raw, " ").trim().chars().take(300).collect()
}

pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in tags {
        let mut t = raw.trim().trim_start_matches('#').to_lowercase();
        t = t.split_whitespace().collect::<Vec<_>>().join("-");
        let t = t.trim_matches('-').chars().take(48).collect::<String>();
        if !t.is_empty() && seen.insert(t.clone()) {
            out.push(t);
            if out.len() >= 32 {
                break;
            }
        }
    }
    out
}

pub fn strip_fenced_and_inline_code(md: &str) -> String {
    static FENCE_RE: OnceLock<Regex> = OnceLock::new();
    static INLINE_RE: OnceLock<Regex> = OnceLock::new();
    let fence = FENCE_RE.get_or_init(|| Regex::new(r"(?ms)```.*?```|~~~.*?~~~").unwrap());
    let inline = INLINE_RE.get_or_init(|| Regex::new(r"`[^`\n]+`").unwrap());
    let no_fences = fence.replace_all(md, "\n");
    inline.replace_all(&no_fences, "").into_owned()
}

pub fn make_links(md: &str) -> Value {
    static NOTE_LINK_RE: OnceLock<Regex> = OnceLock::new();
    static WIKI_RE: OnceLock<Regex> = OnceLock::new();
    let note_re = NOTE_LINK_RE.get_or_init(|| Regex::new(r"/note/([A-Za-z0-9_-]{6,64})").unwrap());
    let wiki_re =
        WIKI_RE.get_or_init(|| Regex::new(r"\[\[([^\]|#\n]{1,300})(?:[#|][^\]\n]*)?\]\]").unwrap());

    let prose = strip_fenced_and_inline_code(md);
    let mut ids = BTreeSet::new();
    for cap in note_re.captures_iter(&prose) {
        if let Some(m) = cap.get(1) {
            ids.insert(m.as_str().to_string());
            if ids.len() >= 500 {
                break;
            }
        }
    }

    let mut titles = BTreeSet::new();
    let mut chars = 0usize;
    for cap in wiki_re.captures_iter(&prose) {
        if let Some(m) = cap.get(1) {
            let t = m.as_str().trim().to_lowercase();
            if !t.is_empty() && !titles.contains(&t) {
                chars += t.len();
                if titles.len() >= 500 || chars > 40_000 {
                    break;
                }
                titles.insert(t);
            }
        }
    }

    json!({
        "n": ids.into_iter().collect::<Vec<_>>(),
        "w": titles.into_iter().collect::<Vec<_>>(),
    })
}

pub fn make_excerpt(md: &str) -> String {
    static HEAD_RE: OnceLock<Regex> = OnceLock::new();
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    static IMG_RE: OnceLock<Regex> = OnceLock::new();
    static WS_RE: OnceLock<Regex> = OnceLock::new();
    let img_re = IMG_RE.get_or_init(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").unwrap());
    let link_re = LINK_RE.get_or_init(|| Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap());
    let head_re = HEAD_RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*(?:#{1,6}\s+|>\s*|[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+\.\s+)").unwrap()
    });
    let ws_re = WS_RE.get_or_init(|| Regex::new(r"\s+").unwrap());

    let slice: String = md.chars().take(6000).collect();
    let s = strip_fenced_and_inline_code(&slice);
    let s = img_re.replace_all(&s, "");
    let s = link_re.replace_all(&s, "$1");
    let s = head_re.replace_all(&s, "");
    let s = s
        .replace("**", "")
        .replace("__", "")
        .replace('*', "")
        .replace("~~", "");
    let s = ws_re.replace_all(&s, " ");
    let trimmed = s.trim();
    let mut out = String::new();
    for ch in trimmed.chars().take(240) {
        out.push(ch);
    }
    out
}

pub fn make_info(md: &str) -> String {
    static TASK_RE: OnceLock<Regex> = OnceLock::new();
    static MERMAID_RE: OnceLock<Regex> = OnceLock::new();
    static DRAWING_RE: OnceLock<Regex> = OnceLock::new();
    static THUMB_RE: OnceLock<Regex> = OnceLock::new();
    let task_re = TASK_RE.get_or_init(|| {
        Regex::new(
            r"(?m)^(?:[ \t]*>[ \t]?)*[ \t]*(?:[-*+]|\d{1,9}[.)])[ \t]+\[([ xX])\][ \t]+(.+)$",
        )
        .unwrap()
    });
    let mermaid_re = MERMAID_RE
        .get_or_init(|| Regex::new(r"(?mi)^[ \t]*(?:```+|~~~+)[ \t]*mermaid(?:\s|$)").unwrap());
    let drawing_re =
        DRAWING_RE.get_or_init(|| Regex::new(r"/api/drawings/[A-Za-z0-9_-]+\.svg").unwrap());
    let thumb_re = THUMB_RE.get_or_init(|| Regex::new(r"!\[[^\[\]]*\]\((/api/(?:files/[A-Za-z0-9_-]+(?:/[^\s)/]*)?|drawings/[A-Za-z0-9_-]+\.svg))\)").unwrap());

    let mut obj = serde_json::Map::new();
    let prose = strip_fenced_and_inline_code(md);

    let mut done = 0u32;
    let mut total = 0u32;
    for cap in task_re.captures_iter(&prose) {
        let text = cap.get(2).map(|m| m.as_str().trim()).unwrap_or("");
        if !text.is_empty() {
            total += 1;
            if cap.get(1).map(|m| m.as_str()) != Some(" ") {
                done += 1;
            }
        }
    }
    if total > 0 {
        obj.insert("t".to_string(), json!([done, total]));
    }

    let diagrams = mermaid_re.find_iter(md).count();
    if diagrams > 0 {
        obj.insert("d".to_string(), json!(diagrams));
    }

    let drawings = drawing_re.find_iter(md).count();
    if drawings > 0 {
        obj.insert("dr".to_string(), json!(drawings));
    }

    if let Some(cap) = thumb_re.captures(md) {
        if let Some(m) = cap.get(1) {
            obj.insert("th".to_string(), json!(m.as_str()));
        }
    }

    serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_string())
}

pub fn make_preview(md: &str) -> Value {
    json!({
        "pv": PREVIEW_VERSION,
        "e": make_excerpt(md),
        "i": make_info(md),
        "l": make_links(md),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskItem {
    pub index: usize,
    pub line: usize,
    pub completed: bool,
    pub text: String,
    pub raw_line: String,
}

pub fn parse_tasks(md: &str) -> Vec<TaskItem> {
    static TASK_LINE_RE: OnceLock<Regex> = OnceLock::new();
    let re = TASK_LINE_RE.get_or_init(|| {
        Regex::new(r"^((?:[ \t]*>[ \t]?)*[ \t]*(?:[-*+]|\d{1,9}[.)])[ \t]+)\[([ xX])\]([ \t]+.*)?$")
            .unwrap()
    });

    let mut tasks = Vec::new();
    let mut in_fence: Option<char> = None;
    for (line_idx, line) in md.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = if in_fence == Some('`') {
                None
            } else if in_fence.is_none() {
                Some('`')
            } else {
                in_fence
            };
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = if in_fence == Some('~') {
                None
            } else if in_fence.is_none() {
                Some('~')
            } else {
                in_fence
            };
            continue;
        }
        if in_fence.is_some() {
            continue;
        }
        if let Some(cap) = re.captures(line) {
            let text = cap
                .get(3)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            if !text.is_empty() {
                let completed = cap.get(2).map(|m| m.as_str()) != Some(" ");
                tasks.push(TaskItem {
                    index: tasks.len(),
                    line: line_idx,
                    completed,
                    text,
                    raw_line: line.to_string(),
                });
            }
        }
    }
    tasks
}

pub fn update_task_line(
    md: &str,
    line_num: usize,
    new_completed: Option<bool>,
    new_text: Option<&str>,
) -> Result<String, String> {
    static TASK_LINE_RE: OnceLock<Regex> = OnceLock::new();
    let re = TASK_LINE_RE.get_or_init(|| {
        Regex::new(
            r"^((?:[ \t]*>[ \t]?)*[ \t]*(?:[-*+]|\d{1,9}[.)])[ \t]+)\[([ xX])\](?:[ \t]+(.*))?$",
        )
        .unwrap()
    });

    let mut lines: Vec<String> = md.split('\n').map(|s| s.to_string()).collect();
    if line_num >= lines.len() {
        return Err(format!("Task line {line_num} out of range"));
    }
    let line = &lines[line_num];
    let cap = re
        .captures(line)
        .ok_or_else(|| format!("Line {line_num} is not a task"))?;
    let prefix = cap.get(1).unwrap().as_str();
    let current_done = cap.get(2).unwrap().as_str() != " ";
    let current_text = cap.get(3).map(|m| m.as_str()).unwrap_or("");
    let done = new_completed.unwrap_or(current_done);
    let text = new_text.map(str::trim).unwrap_or(current_text);
    let mark = if done { "x" } else { " " };
    lines[line_num] = format!("{prefix}[{mark}] {text}");
    Ok(lines.join("\n"))
}

pub fn delete_task_line(md: &str, line_num: usize) -> Result<String, String> {
    let mut lines: Vec<String> = md.split('\n').map(|s| s.to_string()).collect();
    if line_num >= lines.len() {
        return Err(format!("Task line {line_num} out of range"));
    }
    lines.remove(line_num);
    Ok(lines.join("\n"))
}

pub fn append_task(md: &str, text: &str, completed: bool, section: Option<&str>) -> String {
    let mark = if completed { "x" } else { " " };
    let task_line = format!("- [{mark}] {}", text.trim());
    if let Some(sec) = section.map(str::trim).filter(|s| !s.is_empty()) {
        let target = sec.to_lowercase();
        let mut lines: Vec<String> = md.split('\n').map(|s| s.to_string()).collect();
        let mut found_idx = None;
        let mut found_level = 0usize;
        for (i, line) in lines.iter().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                let level = trimmed.chars().take_while(|&c| c == '#').count();
                let heading = trimmed[level..].trim().to_lowercase();
                if heading == target {
                    found_idx = Some(i);
                    found_level = level;
                    break;
                }
            }
        }
        if let Some(idx) = found_idx {
            let mut insert_at = lines.len();
            for (i, line) in lines.iter().enumerate().skip(idx + 1) {
                let trimmed = line.trim_start();
                if trimmed.starts_with('#') {
                    let level = trimmed.chars().take_while(|&c| c == '#').count();
                    if level <= found_level {
                        insert_at = i;
                        break;
                    }
                }
            }
            while insert_at > idx + 1 && lines[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            lines.insert(insert_at, task_line);
            return lines.join("\n");
        }
        let sep = if md.is_empty() || md.ends_with("\n\n") {
            ""
        } else if md.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        return format!("{md}{sep}## {sec}\n{task_line}");
    }

    if md.trim().is_empty() {
        task_line
    } else if md.ends_with('\n') {
        format!("{md}{task_line}")
    } else {
        format!("{md}\n{task_line}")
    }
}
