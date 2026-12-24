//! Public Nexus Mods GraphQL API (no login). Every failure is `nexus_unavailable`.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{Error, Result, net};

const URL: &str = "https://api.nexusmods.com/v2/graphql";
const GAME: &str = "stardewvalley";
const GAME_ID: u32 = 1303;
const FIELDS: &str = "modId name summary author version category thumbnailUrl downloads endorsements updatedAt createdAt";
const CACHE_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Downloads,
    Updated,
    Created,
    Endorsements,
    Name,
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub search: String,
    /// English category name.
    pub category: Option<String>,
    pub sort: Sort,
    pub offset: u32,
    pub adult: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NexusMod {
    pub id: u32,
    pub name: String,
    pub summary: String,
    pub author: String,
    pub version: String,
    pub category: String,
    pub thumbnail: Option<String>,
    pub downloads: u64,
    pub endorsements: u64,
    /// ISO 8601, so it sorts as text.
    pub updated_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct Detail {
    /// Plain text.
    pub description: String,
    pub picture_url: Option<String>,
}

#[derive(Deserialize)]
struct Nodes {
    #[serde(rename = "totalCount", default)]
    total: u32,
    nodes: Vec<Node>,
}

/// The API's shape of a mod; any text may be null.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    mod_id: u32,
    name: Option<String>,
    summary: Option<String>,
    author: Option<String>,
    version: Option<String>,
    category: Option<String>,
    thumbnail_url: Option<String>,
    downloads: Option<u64>,
    endorsements: Option<u64>,
    updated_at: Option<String>,
    created_at: Option<String>,
}

impl From<Node> for NexusMod {
    fn from(n: Node) -> Self {
        let text = |s: Option<String>| plain_text(&s.unwrap_or_default());
        Self {
            id: n.mod_id,
            name: text(n.name),
            summary: text(n.summary),
            author: text(n.author),
            version: n.version.unwrap_or_default(),
            category: n.category.unwrap_or_default(),
            thumbnail: n.thumbnail_url,
            downloads: n.downloads.unwrap_or_default(),
            endorsements: n.endorsements.unwrap_or_default(),
            updated_at: n.updated_at.unwrap_or_default(),
            created_at: n.created_at.unwrap_or_default(),
        }
    }
}

fn unavailable(detail: impl ToString) -> Error {
    Error::new("nexus_unavailable", detail.to_string())
}

/// Runs `query` and returns `data.<field>`.
fn graphql<T: DeserializeOwned>(query: &str, variables: Value, field: &str) -> Result<T> {
    let headers = [("Application-Name", "Stardew Mod Hub"), ("Application-Version", env!("CARGO_PKG_VERSION"))];
    let body = json!({ "query": query, "variables": variables });
    let mut reply: Value = net::post_json(URL, &body, &headers).map_err(|e| unavailable(e.detail))?;
    if let Some(message) = reply["errors"][0]["message"].as_str() {
        return Err(unavailable(message));
    }
    serde_json::from_value(reply["data"][field].take()).map_err(unavailable)
}

/// One page of 40 mods and the total number of matches.
pub fn list(query: &Query) -> Result<(Vec<NexusMod>, u32)> {
    let equals = |value: Value| json!([{ "value": value, "op": "EQUALS" }]);
    let mut filter = json!({ "gameDomainName": equals(GAME.into()) });
    if !query.adult {
        filter["adultContent"] = equals(false.into());
    }
    if let Some(category) = &query.category {
        filter["categoryName"] = equals(category.as_str().into());
    }
    let search = query.search.trim();
    if !search.is_empty() {
        filter["nameStemmed"] = json!([{ "value": search, "op": "MATCHES" }]);
    }
    let (field, direction) = match query.sort {
        Sort::Downloads => ("downloads", "DESC"),
        Sort::Updated => ("updatedAt", "DESC"),
        Sort::Created => ("createdAt", "DESC"),
        Sort::Endorsements => ("endorsements", "DESC"),
        Sort::Name => ("name", "ASC"),
    };
    let text = format!(
        "query($filter: ModsFilter, $sort: [ModsSort!], $offset: Int) {{ \
         mods(filter: $filter, sort: $sort, count: 40, offset: $offset) {{ totalCount nodes {{ {FIELDS} }} }} }}"
    );
    let variables = json!({ "filter": filter, "sort": [{ field: { "direction": direction } }], "offset": query.offset });
    let page: Nodes = graphql(&text, variables, "mods")?;
    Ok((page.nodes.into_iter().map(Into::into).collect(), page.total))
}

/// Missing mods are absent from the result.
pub fn by_ids(ids: &[u32]) -> Result<Vec<NexusMod>> {
    let mut mods = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(50) {
        let keys: Vec<String> = chunk.iter().map(|id| format!("{{gameDomain: \"{GAME}\", modId: {id}}}")).collect();
        // `count` is needed: the default returns only 20.
        let text = format!("{{ legacyModsByDomain(ids: [{}], count: 50) {{ nodes {{ {FIELDS} }} }} }}", keys.join(","));
        let page: Nodes = graphql(&text, Value::Null, "legacyModsByDomain")?;
        mods.extend(page.nodes.into_iter().map(NexusMod::from));
    }
    Ok(mods)
}

/// `None` remembers that Nexus has no such mod, so it is not asked again.
type Cache = HashMap<u32, (u64, Option<NexusMod>)>;

/// `by_ids` cached for 24 h in `<cache>/nexus-meta.json`.
pub fn cached_metadata(cache_dir: &Path, ids: &[u32]) -> Result<Vec<NexusMod>> {
    let path = cache_dir.join("nexus-meta.json");
    let mut cache: Cache =
        fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let stale: Vec<u32> = ids
        .iter()
        .copied()
        .filter(|id| !cache.get(id).is_some_and(|(at, _)| now.saturating_sub(*at) < CACHE_SECS))
        .collect();
    if !stale.is_empty() {
        let mut found: HashMap<u32, NexusMod> = by_ids(&stale)?.into_iter().map(|m| (m.id, m)).collect();
        cache.extend(stale.into_iter().map(|id| (id, (now, found.remove(&id)))));
        // A cache that cannot be written only costs a refetch.
        let temp = path.with_extension("json.tmp");
        let _ = fs::create_dir_all(cache_dir)
            .and_then(|()| fs::write(&temp, serde_json::to_vec(&cache)?))
            .and_then(|()| fs::rename(&temp, &path));
    }
    Ok(ids.iter().filter_map(|id| cache.get(id)?.1.clone()).collect())
}

pub fn detail(id: u32) -> Result<Detail> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw {
        description: Option<String>,
        picture_url: Option<String>,
    }
    let text = format!("{{ mod(modId: {id}, gameId: {GAME_ID}) {{ description pictureUrl }} }}");
    let raw: Raw = graphql(&text, Value::Null, "mod")?;
    Ok(Detail { description: plain_text(&raw.description.unwrap_or_default()), picture_url: raw.picture_url })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModFile {
    file_id: u64,
    category: String,
    date: u64,
    primary: u8,
}

/// File ID of the main download.
pub fn main_file(id: u32) -> Result<Option<u64>> {
    let text = format!("{{ modFiles(modId: {id}, gameId: {GAME_ID}) {{ fileId category date primary }} }}");
    let files: Vec<ModFile> = graphql(&text, Value::Null, "modFiles")?;
    Ok(files
        .into_iter()
        .filter(|f| f.category == "MAIN")
        .max_by_key(|f| (f.primary == 1, f.date))
        .map(|f| f.file_id))
}

/// BBCode tags Nexus uses; other brackets ("[CP] My Mod") are text.
const BBCODE: &[&str] = &[
    "b", "i", "u", "s", "url", "img", "size", "color", "font", "list", "*", "center", "left", "right", "justify",
    "quote", "code", "spoiler", "youtube", "line", "indent", "heading", "email", "table", "tr", "td", "th", "sup",
    "sub",
];

/// Nexus markup (HTML breaks, BBCode, entities) to plain text.
fn plain_text(source: &str) -> String {
    // The API writes every break as "\n<br />".
    let source = source.replace('\r', "").replace('\u{a0}', " ").replace("\n<br", "<br");
    let mut out = String::with_capacity(source.len());
    let mut rest = source.as_str();
    while let Some(at) = rest.find(['<', '[', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let used = match rest.as_bytes()[0] {
            b'<' => html_tag(rest, &mut out),
            b'[' => bbcode_tag(rest, &mut out),
            _ => entity(rest, &mut out),
        };
        if used == 0 {
            out.push_str(&rest[..1]);
        }
        rest = &rest[used.max(1)..];
    }
    out.push_str(rest);
    let mut text = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.lines().map(str::trim) {
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.truncate(text.trim_end().len());
    text.drain(..text.len() - text.trim_start().len());
    text
}

/// The three parsers return the bytes consumed, 0 when `s` does not start a tag.
fn html_tag(s: &str, out: &mut String) -> usize {
    let name = s[1..].trim_start_matches('/');
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return 0;
    }
    let Some(end) = s.find('>') else { return 0 };
    if name.starts_with("br") {
        out.push('\n');
    }
    end + 1
}

fn bbcode_tag(s: &str, out: &mut String) -> usize {
    let Some(end) = s.find(']') else { return 0 };
    let inner = &s[1..end];
    let closing = inner.starts_with('/');
    let name = inner.trim_start_matches('/').split(['=', ' ']).next().unwrap_or_default().to_ascii_lowercase();
    if !BBCODE.contains(&name.as_str()) {
        return 0;
    }
    match name.as_str() {
        "*" if !closing => out.push_str("- "),
        "line" => out.push('\n'),
        // Their content is an address, not text.
        "img" | "youtube" if !closing => {
            let close = format!("[/{name}]");
            if let Some(at) = s.to_ascii_lowercase().find(&close) {
                return at + close.len();
            }
        }
        _ => {}
    }
    end + 1
}

fn entity(s: &str, out: &mut String) -> usize {
    let Some(end) = s.bytes().take(12).position(|b| b == b';') else { return 0 };
    let c = match &s[1..end] {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        other => other.strip_prefix('#').and_then(|n| {
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => n.parse(),
            };
            char::from_u32(code.ok()?)
        }),
    };
    match c {
        Some(c) => {
            out.push(c);
            end + 1
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_becomes_text() {
        let source = "[size=6][b]Install[/b][/size]\n<br />[list]\n<br />[*]Get [url=https://smapi.io]SMAPI[/url].\n\
                      <br />[/list]\n<br />\n<br />\n<br />[img]https://x/y.png[/img][CP] Farm &amp; Barn&#39;s <i>new</i> 1<2 &bogus; é [";
        assert_eq!(plain_text(source), "Install\n\n- Get SMAPI.\n\n[CP] Farm & Barn's new 1<2 &bogus; é [");
    }

    #[test]
    #[ignore = "network"]
    fn live_queries() {
        for sort in [Sort::Downloads, Sort::Updated, Sort::Created, Sort::Endorsements, Sort::Name] {
            let (mods, total) = list(&Query { sort, ..Query::default() }).unwrap();
            assert_eq!(mods.len(), 40, "{sort:?}");
            assert!(total > 30_000);
        }
        let query = Query {
            search: "farm".into(),
            category: Some("Maps".into()),
            offset: 40,
            ..Query::default()
        };
        let (mods, _) = list(&query).unwrap();
        assert!(!mods.is_empty() && mods.iter().all(|m| m.category == "Maps"));

        // More than one chunk, and more than the API's default of 20.
        let ids: Vec<u32> = (1900..1960).chain([99_999_999]).collect();
        assert!(by_ids(&ids).unwrap().len() > 20);
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            let cached = cached_metadata(dir.path(), &[1915, 99_999_999]).unwrap();
            assert_eq!(cached.len(), 1);
            assert_eq!(cached[0].name, "Content Patcher");
        }

        let detail = detail(1915).unwrap();
        assert!(detail.description.starts_with("Content Patcher loads") && !detail.description.contains("[/"));
        assert!(detail.picture_url.is_some());
        assert!(main_file(1915).unwrap().is_some());
    }
}
