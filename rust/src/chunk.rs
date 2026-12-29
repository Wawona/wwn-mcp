//! Bounded local text chunking compatible with public Python chunk.py.
//! SHA-1 is for stable legacy identifiers, not security.
use crate::config::{self, Fallible, Source};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;

const WINDOW: usize = 60;
const STEP: usize = 50;
const MAX_CHARS: usize = 4000;
pub struct Chunk {
    pub id: String,
    pub kind: &'static str,
    pub lang: Option<&'static str>,
    pub title: String,
    pub text: String,
    pub start: u32,
    pub end: u32,
    pub tags: BTreeMap<String, String>,
    pub content_hash: String,
}
fn hash(parts: &[&str]) -> String {
    let mut hasher = Sha1::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}
fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((at, c)) = iter.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            out.push(&text[start..at]);
            start = at + c.len_utf8();
            if c == '\r' && iter.peek().is_some_and(|(_, n)| *n == '\n') {
                iter.next();
                start += 1;
            }
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}
fn tags(source: &Source) -> BTreeMap<String, String> {
    let mut tags = BTreeMap::new();
    if let Some(stability) = source.stability.as_ref().filter(|s| !s.is_empty()) {
        tags.insert("stability".into(), stability.clone());
    }
    if !source.platform.is_empty() {
        tags.insert("platform".into(), source.platform.join(","));
    }
    tags
}
fn make(
    source: &Source,
    rel: &str,
    kind: &'static str,
    lang: Option<&'static str>,
    title: &str,
    text: &str,
    start: usize,
    end: usize,
) -> Chunk {
    let content_hash = hash(&[text]);
    let id = hash(&[&source.name, rel, &start.to_string(), &content_hash[..8]]);
    let title = cut(title, 200);
    Chunk {
        id,
        kind,
        lang,
        title: if title.is_empty() { rel.into() } else { title },
        text: cut(text, MAX_CHARS),
        start: start as u32,
        end: end as u32,
        tags: tags(source),
        content_hash,
    }
}
fn windows(
    source: &Source,
    rel: &str,
    kind: &'static str,
    lang: Option<&'static str>,
    lines: &[&str],
) -> Vec<Chunk> {
    let mut result = Vec::new();
    for a in (0..lines.len()).step_by(STEP) {
        let end = (a + WINDOW).min(lines.len());
        let body = lines[a..end].join("\n");
        let body = trim(&body);
        if !body.is_empty() {
            result.push(make(source, rel, kind, lang, rel, body, a + 1, end));
        }
    }
    result
}
fn markdown(source: &Source, rel: &str, lines: &[&str]) -> Vec<Chunk> {
    let mut result = Vec::new();
    let mut section = Vec::new();
    let mut title = rel;
    let mut start = 1;
    for (i, line) in lines.iter().enumerate() {
        let i = i + 1;
        if line.trim_start().starts_with('#') && !section.is_empty() {
            let body = section.join("\n");
            let body = trim(&body);
            if !body.is_empty() {
                result.push(make(
                    source,
                    rel,
                    "docs",
                    Some("markdown"),
                    title,
                    body,
                    start,
                    i - 1,
                ));
            }
            section.clear();
            let new = trim(line.trim_start_matches('#'));
            if !new.is_empty() {
                title = new;
            }
            start = i;
        } else {
            if line.trim_start().starts_with('#') && section.is_empty() {
                let new = trim(line.trim_start_matches('#'));
                if !new.is_empty() {
                    title = new;
                }
                start = i;
            }
            section.push(*line);
        }
    }
    let body = section.join("\n");
    let body = trim(&body);
    if !body.is_empty() {
        result.push(make(
            source,
            rel,
            "docs",
            Some("markdown"),
            title,
            body,
            start,
            lines.len(),
        ));
    }
    result
}
fn symbol(line: &str) -> bool {
    let mut line = line.trim_start();
    for prefix in ["pub", "async"] {
        if let Some(tail) = line
            .strip_prefix(prefix)
            .filter(|v| v.chars().next().is_some_and(char::is_whitespace))
        {
            line = tail.trim_start();
        }
    }
    [
        "fn",
        "struct",
        "enum",
        "trait",
        "impl",
        "mod",
        "class",
        "interface",
        "func",
        "object",
        "def",
        "void",
        "static",
        "public",
        "private",
        "internal",
        "extension",
        "protocol",
    ]
    .iter()
    .any(|p| {
        line.strip_prefix(p).is_some_and(|v| {
            v.chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
    })
}
fn code(source: &Source, rel: &str, lang: &'static str, lines: &[&str]) -> Vec<Chunk> {
    let starts: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| symbol(l).then_some(i))
        .collect();
    if starts.len() < 2 || lines.len() <= WINDOW {
        return windows(source, rel, "code", Some(lang), lines);
    }
    let mut result = Vec::new();
    for (j, a) in starts.iter().copied().enumerate() {
        let end = starts.get(j + 1).copied().unwrap_or(lines.len());
        let body = lines[a..end].join("\n");
        let body = trim(&body);
        if !body.is_empty() {
            result.push(make(
                source,
                rel,
                "code",
                Some(lang),
                trim(lines[a]),
                body,
                a + 1,
                end,
            ));
        }
    }
    let head = lines[..starts[0]].join("\n");
    let head = trim(&head);
    if !head.is_empty() {
        result.push(make(
            source,
            rel,
            "code",
            Some(lang),
            &format!("{rel} (header)"),
            head,
            1,
            starts[0],
        ));
    }
    result
}
fn protocol(source: &Source, rel: &str, text: &str, lines: &[&str]) -> Fallible<Vec<Chunk>> {
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err("DTD/entity declarations are not admitted");
    }
    let doc = match roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 16384,
            ..Default::default()
        },
    ) {
        Ok(doc) => doc,
        Err(_) => return Ok(windows(source, rel, "text", Some("xml"), lines)),
    };
    let root = doc.root_element();
    if !root.has_tag_name("protocol") {
        return Ok(windows(source, rel, "text", Some("xml"), lines));
    }
    let fallback = rel
        .rsplit('/')
        .next()
        .unwrap_or(rel)
        .trim_end_matches(".xml");
    let proto = root.attribute("name").unwrap_or(fallback);
    if !config::valid_name(proto) {
        return Err("invalid protocol name");
    }
    let mut result = Vec::new();
    for iface in root.children().filter(|n| n.has_tag_name("interface")) {
        let name = iface.attribute("name").unwrap_or("");
        if !config::valid_name(name) {
            return Err("missing or invalid protocol interface name");
        }
        let version = iface.attribute("version").unwrap_or("?");
        let mut parts = vec![format!("protocol {proto} :: interface {name} (v{version})")];
        if let Some(desc) = iface.children().find(|n| n.has_tag_name("description")) {
            let body = desc.text().unwrap_or("");
            let summary = desc.attribute("summary").unwrap_or("");
            if !body.is_empty() || !summary.is_empty() {
                parts.push(format!("{summary}\n{}", trim(body)));
            }
        }
        for kind in ["request", "event", "enum"] {
            for el in iface.children().filter(|n| n.has_tag_name(kind)) {
                let summary = el
                    .children()
                    .find(|n| n.has_tag_name("description"))
                    .and_then(|n| n.attribute("summary"))
                    .unwrap_or("");
                parts.push(
                    format!("  {kind} {}: {summary}", el.attribute("name").unwrap_or(""))
                        .trim_end()
                        .to_owned(),
                );
            }
        }
        let body = parts.join("\n");
        let body = trim(&body);
        let mut tagged = tags(source);
        tagged.insert("protocol".into(), proto.into());
        tagged.insert("interface".into(), name.into());
        result.push(Chunk {
            id: hash(&[&source.name, rel, name]),
            kind: "protocol",
            lang: Some("xml"),
            title: name.into(),
            text: cut(body, MAX_CHARS),
            start: 1,
            end: lines.len() as u32,
            tags: tagged,
            content_hash: hash(&[body]),
        });
    }
    Ok(result)
}

pub fn chunk_file(source: &Source, rel: &str, text: &str) -> Fallible<Vec<Chunk>> {
    let extension = rel
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    // Python Path.read_text uses universal newline mode.
    let normalized;
    let text = if text.contains('\r') {
        normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        text
    };
    let lines = lines(text);
    if trim(text).is_empty() {
        return Ok(Vec::new());
    }
    let lang = match extension.as_str() {
        "rs" => Some("rust"),
        "c" | "h" => Some("c"),
        "m" => Some("objc"),
        "mm" => Some("objcpp"),
        "cpp" | "hpp" => Some("cpp"),
        "swift" => Some("swift"),
        "kt" => Some("kotlin"),
        "java" => Some("java"),
        "nix" => Some("nix"),
        "sh" => Some("bash"),
        "py" => Some("python"),
        "js" => Some("javascript"),
        "ts" => Some("typescript"),
        _ => None,
    };
    if let Some(lang) = lang {
        return Ok(code(source, rel, lang, &lines));
    }
    match extension.as_str() {
        "md" | "mdx" | "markdown" => Ok(markdown(source, rel, &lines)),
        "xml" => protocol(source, rel, text, &lines),
        "patch" => Ok(vec![make(
            source,
            rel,
            "patch",
            Some("diff"),
            rel,
            text,
            1,
            lines.len(),
        )]),
        "txt" | "rst" | "adoc" | "scd" => Ok(windows(source, rel, "text", None, &lines)),
        "json" => Ok(windows(source, rel, "text", Some("json"), &lines)),
        _ => Err(
            "unsupported explicit source file kind (HTML/PDF and other formats not yet admitted)",
        ),
    }
}
