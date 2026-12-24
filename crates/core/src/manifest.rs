use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    pub min_version: Option<String>,
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub entry_dll: Option<String>,
    pub content_pack_for: Option<Dependency>,
    /// Declared dependencies; `content_pack_for` is included first as a required one.
    pub dependencies: Vec<Dependency>,
    pub update_keys: Vec<String>,
    pub min_smapi: Option<String>,
}

fn lower_keys(map: Map<String, Value>) -> Map<String, Value> {
    map.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect()
}

fn text(map: &Map<String, Value>, key: &str) -> Option<String> {
    let s = map.get(key)?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn dependency(value: Value) -> Option<Dependency> {
    let Value::Object(map) = value else { return None };
    let map = lower_keys(map);
    Some(Dependency {
        id: text(&map, "uniqueid")?,
        min_version: text(&map, "minimumversion"),
        required: map.get("isrequired").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// A string, or the legacy `{MajorVersion, MinorVersion, PatchVersion, Build}` object.
fn version(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Object(map)) => {
            let map = lower_keys(map.clone());
            let n = |k: &str| map.get(k).and_then(Value::as_u64).unwrap_or(0);
            let mut s = format!("{}.{}.{}", n("majorversion"), n("minorversion"), n("patchversion"));
            match map.get("build") {
                Some(Value::String(b)) if !b.is_empty() && b != "0" => s = format!("{s}-{b}"),
                Some(Value::Number(b)) if b.as_u64().is_some_and(|b| b > 0) => s = format!("{s}-{b}"),
                _ => {}
            }
            s
        }
        _ => String::new(),
    }
}

/// Parses a SMAPI `manifest.json`: comments, trailing commas, BOM and any key casing are accepted.
pub fn parse(bytes: &[u8]) -> Result<Manifest> {
    let bad = |why: String| Error::new("no_manifest", why);
    let source = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    let value: Value = json5::from_str(&source).map_err(|e| bad(e.to_string()))?;
    let Value::Object(map) = value else { return Err(bad("manifest is not an object".into())) };
    let map = lower_keys(map);
    let id = text(&map, "uniqueid").ok_or_else(|| bad("manifest has no UniqueID".into()))?;
    let content_pack_for = map.get("contentpackfor").cloned().and_then(dependency).map(|d| Dependency { required: true, ..d });
    let mut dependencies: Vec<Dependency> = content_pack_for.iter().cloned().collect();
    for dep in map.get("dependencies").and_then(Value::as_array).into_iter().flatten() {
        let Some(dep) = dependency(dep.clone()) else { continue };
        match dependencies.iter_mut().find(|d| d.id.eq_ignore_ascii_case(&dep.id)) {
            Some(existing) => {
                existing.required |= dep.required;
                existing.min_version = existing.min_version.take().or(dep.min_version);
            }
            None => dependencies.push(dep),
        }
    }
    Ok(Manifest {
        name: text(&map, "name").unwrap_or_else(|| id.clone()),
        author: text(&map, "author").unwrap_or_default(),
        version: version(map.get("version")),
        description: text(&map, "description").unwrap_or_default(),
        entry_dll: text(&map, "entrydll"),
        content_pack_for,
        dependencies,
        update_keys: map
            .get("updatekeys")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        min_smapi: text(&map, "minimumapiversion"),
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_parsing() {
        let src = "\u{feff}{\n // c\n \"name\": \"A\", \"UNIQUEID\": \"x.a\", \"Version\": {\"MajorVersion\":1,\"MinorVersion\":2},\n \"eNtRyDlL\": \"A.dll\",\n \"ContentPackFor\": {\"UniqueId\": \"Pathoschild.ContentPatcher\"},\n \"dependencies\": [{\"uniqueID\": \"x.b\", \"IsRequired\": false}, /* d */],\n}";
        let m = parse(src.as_bytes()).unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str(), m.version.as_str()), ("x.a", "A", "1.2.0"));
        assert_eq!(m.entry_dll.as_deref(), Some("A.dll"));
        assert_eq!(m.dependencies.len(), 2);
        assert!(m.dependencies[0].required && !m.dependencies[1].required);
        assert_eq!(parse(b"{\"Name\":\"x\"}").unwrap_err().code, "no_manifest");
    }
}
