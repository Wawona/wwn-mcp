//! Shared typed result formatting for retrieval and protocol lookup.
use crate::config::{self, Fallible};
use rusqlite::{Connection, Row};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const RESULT_COLUMNS: &str =
    "project,source,kind,lang,path,title,text,start_line,end_line,url,license,tags";
pub const MAX_PROTOCOL_ROWS: usize = 4096;
const MAX_PROTOCOL_RESULTS: usize = 512;

pub struct SearchRow {
    pub project: String,
    pub source: String,
    pub kind: String,
    pub lang: Option<String>,
    pub path: String,
    title: String,
    text: String,
    start: u32,
    end: u32,
    url: Option<String>,
    license: Option<String>,
    tags: Option<String>,
}
impl SearchRow {
    pub fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            project: r.get(0)?,
            source: r.get(1)?,
            kind: r.get(2)?,
            lang: r.get(3)?,
            path: r.get(4)?,
            title: r.get(5)?,
            text: r.get(6)?,
            start: r.get(7)?,
            end: r.get(8)?,
            url: r.get(9)?,
            license: r.get(10)?,
            tags: r.get(11)?,
        })
    }
    fn tags(&self) -> Fallible<Value> {
        parse_tags(self.tags.as_deref(), self.license.as_deref())
    }
    pub fn format(&self, score: f64) -> Fallible<Value> {
        let tags = self.tags()?;
        let citation = format!(
            "{}/{} {}:{}-{}{}",
            self.project,
            self.kind,
            self.path,
            self.start,
            self.end,
            self.url
                .as_ref()
                .map(|url| format!(" ({url})"))
                .unwrap_or_default()
        );
        let snippet: String = self.text.chars().take(1200).collect();
        Ok(
            json!({"title":self.title,"project":self.project,"kind":self.kind,"lang":self.lang,"path":self.path,
            "lines":[self.start,self.end],"url":self.url,"license":self.license,"tags":tags,"citation":citation,
            "snippet":snippet,"score":(score*10000.0).round_ties_even()/10000.0}),
        )
    }
}

pub(crate) fn parse_tags(tags: Option<&str>, license: Option<&str>) -> Fallible<Value> {
    let tags = tags.unwrap_or("{}");
    if tags.len() > 8192 || license.is_some_and(|v| v.len() > 256) {
        return Err("result metadata exceeds limit");
    }
    let tags: Value = serde_json::from_str(if tags.is_empty() { "{}" } else { tags })
        .map_err(|_| "malformed result tags")?;
    if !tags.is_object()
        || tags.as_object().is_some_and(|o| {
            o.len() > 64
                || o.iter()
                    .any(|(k, v)| k.len() > 128 || v.as_str().is_none_or(|s| s.len() > 1024))
        })
    {
        return Err("malformed result tags");
    }
    Ok(tags)
}

fn valid_filter(v: &Option<String>) -> bool {
    v.as_ref()
        .is_none_or(|v| v.is_empty() || config::valid_name(v))
}
fn protocol_tags(row: &SearchRow) -> Fallible<(Option<String>, Option<String>)> {
    let tags = row.tags()?;
    let name = tags
        .get("protocol")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let stability = tags
        .get("stability")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if !valid_filter(&name)
        || !valid_filter(&stability)
        || name.as_ref().is_some_and(String::is_empty)
    {
        return Err("invalid protocol metadata");
    }
    Ok((name, stability))
}

/// Apply the same manifest visibility predicate before interpreting any tags;
/// no global FTS/embedding admission needed for these typed lookup APIs.
pub fn list_protocols(
    db: &Connection,
    family: Option<String>,
    stability: Option<String>,
    visible: &str,
) -> Fallible<Value> {
    if !valid_filter(&family) || !valid_filter(&stability) {
        return Err("invalid protocol filter");
    }
    let mut stmt=db.prepare(&format!("SELECT {RESULT_COLUMNS} FROM chunks WHERE kind='protocol' COLLATE BINARY AND {visible} ORDER BY rowid"))
        .map_err(|_|"protocol catalog schema unavailable")?;
    let mut rows = stmt
        .query([])
        .map_err(|_| "protocol catalog query failed")?;
    let mut entries = Vec::<(String, Option<String>, String)>::new();
    let mut seen = BTreeSet::new();
    let mut scanned = 0;
    while let Some(row) = rows
        .next()
        .map_err(|_| "protocol catalog query exceeded budget")?
    {
        scanned += 1;
        if scanned > MAX_PROTOCOL_ROWS {
            return Err("protocol catalog exceeds row budget");
        }
        let row = SearchRow::read(row).map_err(|_| "invalid protocol record")?;
        let (Some(name), stab) = protocol_tags(&row)? else {
            continue;
        };
        if stability
            .as_deref()
            .filter(|v| !v.is_empty())
            .is_some_and(|v| stab.as_deref().unwrap_or("") != v)
            || family
                .as_deref()
                .filter(|v| !v.is_empty())
                .is_some_and(|v| stab.as_deref().unwrap_or("") != v)
        {
            continue;
        }
        let entry = (name, stab, row.source);
        if seen.insert(entry.clone()) {
            if entries.len() >= MAX_PROTOCOL_RESULTS {
                return Err("protocol catalog exceeds result budget");
            }
            entries.push(entry);
        }
    }
    // Python stable sort by (stability or "", protocol), preserving source order.
    entries.sort_by(|a, b| {
        a.1.as_deref()
            .unwrap_or("")
            .cmp(b.1.as_deref().unwrap_or(""))
            .then(a.0.cmp(&b.0))
    });
    Ok(json!(entries
        .into_iter()
        .map(|(name, stab, source)| json!({"protocol":name,"stability":stab,"source":source}))
        .collect::<Vec<_>>()))
}
pub fn get_protocol(db: &Connection, name: &str, visible: &str) -> Fallible<Value> {
    if !config::valid_name(name) {
        return Err("invalid protocol name");
    }
    let mut stmt=db.prepare(&format!("SELECT {RESULT_COLUMNS} FROM chunks WHERE kind='protocol' COLLATE BINARY AND {visible} ORDER BY title COLLATE BINARY,rowid"))
        .map_err(|_|"protocol lookup schema unavailable")?;
    let mut rows = stmt.query([]).map_err(|_| "protocol lookup failed")?;
    let mut results = Vec::new();
    let mut scanned = 0;
    while let Some(row) = rows.next().map_err(|_| "protocol lookup exceeded budget")? {
        scanned += 1;
        if scanned > MAX_PROTOCOL_ROWS {
            return Err("protocol lookup exceeds row budget");
        }
        let row = SearchRow::read(row).map_err(|_| "invalid protocol record")?;
        let (protocol, _) = protocol_tags(&row)?;
        if row.title == name || protocol.as_deref() == Some(name) {
            if results.len() >= MAX_PROTOCOL_RESULTS {
                return Err("protocol lookup exceeds result budget");
            }
            results.push(row.format(0.0)?);
        }
    }
    Ok(json!(results))
}
