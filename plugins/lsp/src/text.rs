//! Positions, paths and edits, between Arrow's terms and LSP's.
//!
//! Arrow counts characters from the start of the buffer. LSP counts lines,
//! and within a line UTF-16 code units by default, or characters when the
//! server agrees to `utf-32` (asked for at startup; rust-analyzer does).
//! Paths are relative to the working directory in Arrow, `file://` URIs in
//! LSP.

use serde_json::{Value, json};

/// The character index each line starts at.
pub fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (n, c) in text.chars().enumerate() {
        if c == '\n' {
            starts.push(n + 1);
        }
    }
    starts
}

/// Turns character indices into LSP positions and back, for one text.
pub struct Lines<'a> {
    chars: Vec<char>,
    starts: Vec<usize>,
    /// Columns are UTF-16 code units rather than characters.
    utf16: bool,
    _text: std::marker::PhantomData<&'a str>,
}

impl<'a> Lines<'a> {
    pub fn new(text: &'a str, utf16: bool) -> Self {
        Self {
            chars: text.chars().collect(),
            starts: line_starts(text),
            utf16,
            _text: std::marker::PhantomData,
        }
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// The line a character is on.
    pub fn line_of(&self, index: usize) -> usize {
        match self.starts.binary_search(&index) {
            Ok(line) => line,
            Err(next) => next - 1,
        }
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.starts.get(line).copied().unwrap_or(self.chars.len())
    }

    /// The text of a line, without its newline.
    pub fn line_text(&self, line: usize) -> String {
        let start = self.line_start(line);
        let end = self.starts.get(line + 1).map_or(self.chars.len(), |next| next - 1);
        self.chars[start.min(end)..end].iter().collect()
    }

    /// A character index as an LSP position.
    pub fn position(&self, index: usize) -> Value {
        let index = index.min(self.chars.len());
        let line = self.line_of(index);
        let start = self.line_start(line);
        let column = if self.utf16 {
            self.chars[start..index].iter().map(|c| c.len_utf16()).sum()
        } else {
            index - start
        };
        json!({"line": line, "character": column})
    }

    /// An LSP position as a character index, kept inside the text.
    pub fn index(&self, position: &Value) -> usize {
        let line = position["line"].as_u64().unwrap_or(0) as usize;
        let column = position["character"].as_u64().unwrap_or(0) as usize;
        if line >= self.starts.len() {
            return self.chars.len();
        }
        let start = self.line_start(line);
        let end = self.starts.get(line + 1).map_or(self.chars.len(), |next| next - 1);
        if !self.utf16 {
            return (start + column).min(end);
        }
        let mut units = 0;
        for (n, c) in self.chars[start..end].iter().enumerate() {
            if units >= column {
                return start + n;
            }
            units += c.len_utf16();
        }
        end
    }

    /// An LSP range as character indices.
    pub fn range(&self, range: &Value) -> (usize, usize) {
        let (start, end) = (self.index(&range["start"]), self.index(&range["end"]));
        (start.min(end), start.max(end))
    }
}

/// A path relative to `root` (as buffers are named) as a `file://` URI.
pub fn uri(root: &str, path: &str) -> String {
    let full = if root.is_empty() { path.to_string() } else { format!("{}/{path}", root.trim_end_matches(['/', '\\'])) };
    let full = full.replace('\\', "/");
    let mut out = String::from("file://");
    if !full.starts_with('/') {
        out.push('/');
    }
    for byte in full.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A `file://` URI as a path relative to `root` if it's inside it, or else
/// the absolute path (with forward slashes).
pub fn path(root: &str, uri: &str) -> String {
    let encoded = uri.strip_prefix("file://").unwrap_or(uri);
    let mut bytes = Vec::new();
    let raw = encoded.as_bytes();
    let mut n = 0;
    while n < raw.len() {
        if raw[n] == b'%' && n + 2 < raw.len() {
            if let Ok(byte) = u8::from_str_radix(&encoded[n + 1..n + 3], 16) {
                bytes.push(byte);
                n += 3;
                continue;
            }
        }
        bytes.push(raw[n]);
        n += 1;
    }
    let mut full = String::from_utf8_lossy(&bytes).into_owned();
    // "/c:/Users/…" is "c:/Users/…" on Windows.
    if full.len() > 2 && full.as_bytes()[0] == b'/' && full.as_bytes()[2] == b':' {
        full.remove(0);
    }
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    let same = |a: &str, b: &str| if cfg!(windows) || a.as_bytes().get(1) == Some(&b':') { a.eq_ignore_ascii_case(b) } else { a == b };
    if full.len() > root.len() && same(&full[..root.len()], root) && full.as_bytes()[root.len()] == b'/' {
        full[root.len() + 1..].to_string()
    } else {
        full
    }
}

/// One replacement, in character indices.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// LSP `TextEdit`s (`range` and `newText`, or a completion's `insert`) as
/// character edits on `lines`.
pub fn edits(lines: &Lines, edits: &[Value]) -> Vec<Edit> {
    edits
        .iter()
        .map(|edit| {
            let range = if edit["range"].is_object() { &edit["range"] } else { &edit["insert"] };
            let (start, end) = lines.range(range);
            Edit { start, end, text: edit["newText"].as_str().unwrap_or_default().to_string() }
        })
        .collect()
}

/// Edits sorted from the end of the text back, so applying each leaves the
/// positions of those still to come alone. Returns them with how far an edit
/// at `index` ends up having moved, for placing the cursor.
pub fn last_first(mut edits: Vec<Edit>) -> Vec<Edit> {
    edits.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));
    edits
}

/// Where `index` ends up after `edits` (all before or after it, none across).
pub fn moved(index: usize, edits: &[Edit]) -> usize {
    let mut at = index as isize;
    for edit in edits.iter().filter(|e| e.end <= index) {
        at += edit.text.chars().count() as isize - (edit.end - edit.start) as isize;
    }
    at.max(0) as usize
}

/// Snippet syntax (`$1`, `${2:name}`, `$0`) turned into plain text.
pub fn strip_snippet(snippet: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = snippet.chars().collect();
    let mut n = 0;
    while n < chars.len() {
        match chars[n] {
            '\\' if n + 1 < chars.len() => {
                out.push(chars[n + 1]);
                n += 2;
            }
            '$' if n + 1 < chars.len() && chars[n + 1].is_ascii_digit() => {
                n += 1;
                while n < chars.len() && chars[n].is_ascii_digit() {
                    n += 1;
                }
            }
            '$' if n + 1 < chars.len() && chars[n + 1] == '{' => {
                // ${1:default} keeps the default; ${1|a,b|} keeps the first.
                let mut depth = 0;
                let mut inner = String::new();
                n += 2;
                while n < chars.len() {
                    match chars[n] {
                        '{' => depth += 1,
                        '}' if depth == 0 => break,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    inner.push(chars[n]);
                    n += 1;
                }
                n += 1;
                let body = inner.split_once(':').map(|(_, rest)| rest.to_string()).unwrap_or_default();
                let body = match inner.split_once('|') {
                    Some((_, choices)) => choices.trim_end_matches('|').split(',').next().unwrap_or_default().to_string(),
                    None => body,
                };
                out.push_str(&strip_snippet(&body));
            }
            c => {
                out.push(c);
                n += 1;
            }
        }
    }
    out
}

/// The identifier ending at `index` (where completion replaces from).
pub fn word_start(lines: &Lines, index: usize) -> usize {
    let mut start = index.min(lines.len());
    while start > 0 {
        let c = lines.chars[start - 1];
        if c.is_alphanumeric() || c == '_' {
            start -= 1;
        } else {
            break;
        }
    }
    start
}

/// The identifier around `index`, if it's on one.
pub fn word_at(lines: &Lines, index: usize) -> String {
    let start = word_start(lines, index);
    let mut end = index.min(lines.len());
    while end < lines.len() && (lines.chars[end].is_alphanumeric() || lines.chars[end] == '_') {
        end += 1;
    }
    lines.chars[start..end].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_in_characters_and_utf16() {
        let text = "fn é𝄞x() {}\nlet a = 1;\n";
        let chars = Lines::new(text, false);
        assert_eq!(chars.position(5), json!({"line": 0, "character": 5}));
        assert_eq!(chars.index(&json!({"line": 1, "character": 4})), 16);
        let units = Lines::new(text, true);
        // 𝄞 is two UTF-16 units: x is at unit 6, character 5.
        assert_eq!(units.position(5), json!({"line": 0, "character": 6}));
        assert_eq!(units.index(&json!({"line": 0, "character": 6})), 5);
        assert_eq!(units.index(&json!({"line": 9, "character": 0})), text.chars().count(), "past the end");
    }

    #[test]
    fn uris_and_paths() {
        let root = "C:\\Users\\me\\arrow";
        assert_eq!(uri(root, "src/a b.rs"), "file:///C:/Users/me/arrow/src/a%20b.rs");
        assert_eq!(path(root, "file:///c%3A/Users/me/arrow/src/a%20b.rs"), "src/a b.rs");
        assert_eq!(path(root, "file:///C:/elsewhere/x.rs"), "C:/elsewhere/x.rs");
        assert_eq!(path("/home/me/p", "file:///home/me/p/src/lib.rs"), "src/lib.rs");
    }

    #[test]
    fn snippets_become_text() {
        assert_eq!(strip_snippet("push(${1:value})$0"), "push(value)");
        assert_eq!(strip_snippet("match $1 {\n\t$0\n}"), "match  {\n\t\n}");
        assert_eq!(strip_snippet("${1|a,b|}"), "a");
        assert_eq!(strip_snippet("a\\$b"), "a$b");
    }

    #[test]
    fn edits_apply_from_the_end_and_cursors_follow() {
        let edits = last_first(vec![
            Edit { start: 0, end: 0, text: "use x;\n".into() },
            Edit { start: 10, end: 12, text: "hello".into() },
        ]);
        assert_eq!(edits[0].start, 10, "the later edit first");
        // The cursor after "hello" (12 + 3) also moves by the import.
        assert_eq!(moved(15, &edits), 15 + 7 + 3);
    }

    #[test]
    fn words() {
        let lines = Lines::new("let foo_bar = x.ba", false);
        assert_eq!(word_start(&lines, 18), 16);
        assert_eq!(word_at(&lines, 6), "foo_bar");
    }
}
