//! Builds `index.json` from the SMAPI compatibility list and GitHub releases.
//! Usage: `GITHUB_TOKEN=... indexer --out <path>`

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    error::Error,
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    Result as HubResult,
    index::{Compat, Index, ModInfo, Release, SCHEMA, SmapiRelease, Unofficial},
    manifest::{self, Manifest},
    net,
    version::Version,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

const LIST_URL: &str = "https://raw.githubusercontent.com/Pathoschild/SmapiCompatibilityList/HEAD/data/mods.jsonc";
/// The versions SMAPI itself refuses to load.
const METADATA_URL: &str =
    "https://raw.githubusercontent.com/Pathoschild/SMAPI/HEAD/src/SMAPI.Web/wwwroot/SMAPI.metadata.json";
const GRAPHQL_URL: &str = "https://api.github.com/graphql";
const SMAPI_URL: &str = "https://api.github.com/repos/Pathoschild/SMAPI/releases/latest";
const MIN_MODS: usize = 4000;
const MIN_RELEASES: usize = 400;

type AnyResult<T> = Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
struct List {
    mods: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    nexus: Option<i64>,
    #[serde(default)]
    github: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    broke_in: Option<String>,
    #[serde(default)]
    unofficial_update: Option<Unofficial>,
}

fn list_mods(source: &str) -> AnyResult<Vec<ModInfo>> {
    let list: List = json5::from_str(source)?;
    Ok(list.mods.into_iter().map(mod_info).collect())
}

fn mod_info(entry: Entry) -> ModInfo {
    let split = |s: &str| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let status = match &entry.status {
        Some(s) => serde_json::from_value(json!(s)).unwrap_or(Compat::Unknown),
        None if entry.unofficial_update.is_some() => Compat::Unofficial,
        None if entry.broke_in.is_some() => Compat::Broken,
        None => Compat::Ok,
    };
    ModInfo {
        ids: split(entry.id.as_deref().unwrap_or_default()),
        name: split(&entry.name).into_iter().next().unwrap_or_default(),
        author: entry.author.unwrap_or_default(),
        nexus: entry.nexus.and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0),
        github: entry.github.filter(|g| !g.trim().is_empty()),
        status,
        summary: entry.summary,
        broke_in: entry.broke_in,
        unofficial: entry.unofficial_update,
    }
}

fn nexus_key(update_keys: &[String]) -> Option<u32> {
    update_keys.iter().find_map(|key| {
        let (site, id) = key.split_once(':')?;
        if !site.trim().eq_ignore_ascii_case("nexus") {
            return None;
        }
        let id = id.trim_start();
        let end = id.find(|c: char| !c.is_ascii_digit()).unwrap_or(id.len());
        id[..end].parse().ok().filter(|&n| n > 0)
    })
}

/// Runs `f` over `items` on `threads` threads, keeping the order of the results.
fn parallel<T: Sync, R: Send>(threads: usize, items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, R)> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else { return done };
                        done.push((i, f(item)));
                    }
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().expect("worker panicked")).collect()
    });
    results.sort_by_key(|r| r.0);
    results.into_iter().map(|r| r.1).collect()
}

fn retry<T>(f: impl Fn() -> HubResult<T>) -> HubResult<T> {
    f().or_else(|_| {
        thread::sleep(Duration::from_secs(1));
        f()
    })
    .or_else(|_| {
        thread::sleep(Duration::from_secs(5));
        f()
    })
}

fn github<T: DeserializeOwned>(url: &str, token: &str) -> HubResult<T> {
    let auth = format!("Bearer {token}");
    retry(|| net::get_json(url, &[("Authorization", &auth)]))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    name_with_owner: String,
    releases: Nodes<GhRelease>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhRelease {
    tag_name: String,
    is_draft: bool,
    is_prerelease: bool,
    published_at: Option<String>,
    release_assets: Nodes<GhAsset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    download_url: String,
}

fn query(token: &str, repos: &[String]) -> AnyResult<Vec<Repo>> {
    let fields = "nameWithOwner releases(first:100, orderBy:{field:CREATED_AT,direction:DESC}) { nodes { \
                  tagName isDraft isPrerelease publishedAt releaseAssets(first:20) { nodes { name size digest downloadUrl } } } }";
    let parts: Vec<String> = repos
        .iter()
        .enumerate()
        .filter_map(|(i, repo)| {
            let (owner, name) = repo.split_once('/')?;
            // JSON string escaping is valid GraphQL.
            Some(format!("r{i}: repository(owner:{}, name:{}) {{ {fields} }}", json!(owner), json!(name)))
        })
        .collect();
    let body = json!({ "query": format!("query {{ {} }}", parts.join(" ")) });
    let auth = format!("Bearer {token}");
    let mut reply: Value = net::post_json(GRAPHQL_URL, &body, &[("Authorization", &auth)])?;
    // A deleted or renamed-away repository is a NOT_FOUND error next to its null; anything else is a real failure.
    let failure = reply["errors"].as_array().into_iter().flatten().find(|e| e["type"] != "NOT_FOUND");
    if let Some(failure) = failure {
        return Err(failure.to_string().into());
    }
    let Value::Object(data) = reply["data"].take() else { return Err(reply.to_string().into()) };
    data.into_iter().filter(|(_, v)| !v.is_null()).map(|(_, v)| Ok(serde_json::from_value(v)?)).collect()
}

fn fetch_repos(token: &str, batch: &[String], retried: bool) -> Vec<Repo> {
    match query(token, batch) {
        Ok(repos) => repos,
        Err(_) if batch.len() > 1 => {
            let (a, b) = batch.split_at(batch.len() / 2);
            let mut repos = fetch_repos(token, a, false);
            repos.extend(fetch_repos(token, b, false));
            repos
        }
        Err(_) if !retried => {
            thread::sleep(Duration::from_secs(2));
            fetch_repos(token, batch, true)
        }
        Err(e) => {
            eprintln!("skipping {}: {e}", batch[0]);
            Vec::new()
        }
    }
}

struct Asset {
    repo: String,
    tag: String,
    name: String,
    url: String,
    size: u64,
    sha256: Option<String>,
    published: String,
}

/// Lower-case name up to the first digit or dot, so only the newest version of each download is read.
fn base_name(asset: &str) -> String {
    asset.to_lowercase().chars().take_while(|c| !c.is_ascii_digit() && *c != '.').collect()
}

fn zip_assets(repo: Repo) -> Vec<Asset> {
    let mut seen = HashSet::new();
    let mut assets = Vec::new();
    for release in repo.releases.nodes.into_iter().filter(|r| !r.is_draft && !r.is_prerelease) {
        for a in release.release_assets.nodes {
            if !a.name.to_ascii_lowercase().ends_with(".zip") || !seen.insert(base_name(&a.name)) {
                continue;
            }
            assets.push(Asset {
                repo: repo.name_with_owner.clone(),
                tag: release.tag_name.clone(),
                name: a.name,
                url: a.download_url,
                size: a.size,
                sha256: a.digest.and_then(|d| d.strip_prefix("sha256:").map(str::to_owned)),
                published: release.published_at.clone().unwrap_or_default(),
            });
        }
    }
    assets
}

const CHUNK: u64 = 64 << 10;
/// Stops a broken zip from being downloaded whole while looking for its directory.
const MAX_FETCH: u64 = 16 << 20;
const MAX_MANIFEST: u64 = 200_000;

/// A remote file read in ranges. `fetch(start, end)` returns bytes `start..=end`.
struct Remote<F> {
    fetch: F,
    len: u64,
    pos: u64,
    fetched: u64,
    chunks: Vec<(u64, Vec<u8>)>,
}

impl<F: Fn(u64, u64) -> HubResult<Vec<u8>>> Remote<F> {
    /// Fetches the last 64 KiB up front: that is where the end record and most central directories are.
    /// Ranges are explicit because GitHub's CDN rejects `bytes=-N`.
    fn open(len: u64, fetch: F) -> io::Result<Self> {
        let mut remote = Self { fetch, len, pos: 0, fetched: 0, chunks: Vec::new() };
        if len > 0 {
            remote.load(len.saturating_sub(CHUNK), len)?;
        }
        Ok(remote)
    }

    fn load(&mut self, start: u64, end: u64) -> io::Result<()> {
        self.fetched += end - start;
        if self.fetched > MAX_FETCH {
            return Err(io::Error::other("too much data needed to list the zip"));
        }
        let bytes = (self.fetch)(start, end - 1).map_err(io::Error::other)?;
        if bytes.len() as u64 != end - start {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.chunks.push((start, bytes));
        Ok(())
    }
}

impl<F: Fn(u64, u64) -> HubResult<Vec<u8>>> Read for Remote<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let pos = self.pos;
        let holds = |(start, bytes): &(u64, Vec<u8>)| *start <= pos && pos < *start + bytes.len() as u64;
        let i = match self.chunks.iter().position(holds) {
            Some(i) => i,
            None => {
                self.load(pos, self.len.min(pos + CHUNK.max(buf.len() as u64)))?;
                self.chunks.len() - 1
            }
        };
        let (start, bytes) = &self.chunks[i];
        let bytes = &bytes[(pos - start) as usize..];
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl<F> Seek for Remote<F> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

/// The parseable `manifest.json` files of a zip, at most 15, without downloading the rest.
fn manifests(len: u64, fetch: impl Fn(u64, u64) -> HubResult<Vec<u8>>) -> AnyResult<Vec<Manifest>> {
    let mut zip = zip::ZipArchive::new(Remote::open(len, fetch)?)?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| !n.starts_with("__MACOSX") && n.rsplit(['/', '\\']).next().is_some_and(|f| f.eq_ignore_ascii_case("manifest.json")))
        .take(15)
        .map(|n| n.into_owned())
        .collect();
    let mut found = Vec::new();
    for name in names {
        let Ok(file) = zip.by_name(&name) else { continue };
        if file.size() >= MAX_MANIFEST {
            continue;
        }
        let mut bytes = Vec::new();
        if file.take(MAX_MANIFEST).read_to_end(&mut bytes).is_ok()
            && let Ok(manifest) = manifest::parse(&bytes)
        {
            found.push(manifest);
        }
    }
    Ok(found)
}

/// Higher version wins; on a tie, an asset that is not a debug or other-platform build.
fn rank(release: &Release) -> (Option<Version>, bool) {
    let name = release.asset.to_ascii_lowercase();
    let other = ["debug", "android", "linux", "mac"].iter().any(|w| name.contains(w));
    (release.version.parse().ok(), !other)
}

fn releases(assets: &[Asset], found: Vec<Vec<Manifest>>, mods: &[ModInfo]) -> Vec<Release> {
    let listed: HashMap<String, u32> = mods
        .iter()
        .filter_map(|m| Some((m, m.nexus?)))
        .flat_map(|(m, nexus)| m.ids.iter().map(move |id| (id.to_ascii_lowercase(), nexus)))
        .collect();
    let mut best: BTreeMap<String, Release> = BTreeMap::new();
    for (asset, manifests) in assets.iter().zip(found) {
        for m in manifests {
            let key = m.id.to_ascii_lowercase();
            let release = Release {
                nexus: listed.get(&key).copied().or_else(|| nexus_key(&m.update_keys)),
                id: m.id,
                name: m.name,
                author: m.author,
                description: m.description,
                version: m.version,
                repo: asset.repo.clone(),
                tag: asset.tag.clone(),
                asset: asset.name.clone(),
                url: asset.url.clone(),
                size: asset.size,
                sha256: asset.sha256.clone(),
                published: asset.published.clone(),
                dependencies: m.dependencies,
                min_smapi: m.min_smapi,
            };
            if best.get(&key).is_none_or(|old| rank(&release) > rank(old)) {
                best.insert(key, release);
            }
        }
    }
    best.into_values().collect()
}

fn smapi(token: &str) -> AnyResult<SmapiRelease> {
    #[derive(Deserialize)]
    struct Latest {
        tag_name: String,
        assets: Vec<RestAsset>,
    }
    #[derive(Deserialize)]
    struct RestAsset {
        name: String,
        size: u64,
        digest: Option<String>,
        browser_download_url: String,
    }
    let latest: Latest = github(SMAPI_URL, token)?;
    let version = latest.tag_name.trim_start_matches('v').to_owned();
    let wanted = format!("SMAPI-{version}-installer.zip");
    let asset = latest.assets.into_iter().find(|a| a.name == wanted).ok_or_else(|| format!("no {wanted} in the SMAPI release"))?;
    let sha256 = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).ok_or("SMAPI asset has no digest")?.to_owned();
    Ok(SmapiRelease { version, url: asset.browser_download_url, size: asset.size, sha256 })
}

/// Inclusive version ranges by lower-cased mod ID; a `None` end is unbounded.
type Broken = HashMap<String, Vec<(Option<Version>, Option<Version>)>>;

/// Reads the `"min~max | Status"` rules of SMAPI's metadata that stop a mod from loading.
fn broken(source: &str) -> AnyResult<Broken> {
    let json: Value = json5::from_str(source)?;
    let mut broken = Broken::new();
    for entry in json["ModData"].as_object().ok_or("SMAPI metadata has no ModData")?.values() {
        let Some(entry) = entry.as_object() else { continue };
        let ranges: Vec<_> = entry
            .iter()
            .filter(|(_, status)| matches!(status.as_str(), Some("AssumeBroken" | "Obsolete")))
            .filter_map(|(key, _)| {
                let parts: Vec<&str> = key.split('|').map(str::trim).collect();
                let [range, .., "Status"] = parts[..] else { return None };
                let (min, max) = range.split_once('~').unwrap_or((range, range));
                let end = |s: &str| if s.is_empty() { Some(None) } else { s.parse().ok().map(Some) };
                Some((end(min)?, end(max)?))
            })
            .collect();
        if ranges.is_empty() {
            continue;
        }
        let former = entry.get("FormerIds").and_then(Value::as_str).unwrap_or_default();
        for id in entry.get("Id").or_else(|| entry.get("ID")).and_then(Value::as_str).into_iter().chain(former.split('|')) {
            broken.entry(id.trim().to_ascii_lowercase()).or_default().extend(ranges.iter().cloned());
        }
    }
    if broken.is_empty() {
        return Err("SMAPI metadata lists no broken versions".into());
    }
    Ok(broken)
}

fn is_broken(broken: &Broken, id: &str, version: &str) -> bool {
    let Ok(version) = version.parse::<Version>() else { return false };
    broken.get(&id.to_ascii_lowercase()).is_some_and(|ranges| {
        ranges.iter().any(|(min, max)| {
            min.as_ref().is_none_or(|min| version >= *min) && max.as_ref().is_none_or(|max| version <= *max)
        })
    })
}

fn main() -> AnyResult<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [flag, out] = args.as_slice() else { return Err("usage: indexer --out <path>".into()) };
    if flag != "--out" {
        return Err("usage: indexer --out <path>".into());
    }
    let token = std::env::var("GITHUB_TOKEN").map_err(|_| "GITHUB_TOKEN is not set")?;

    let mods = list_mods(&String::from_utf8_lossy(&retry(|| net::get_bytes(LIST_URL, &[]))?))?;
    let smapi = smapi(&token)?;
    let broken = broken(&String::from_utf8_lossy(&retry(|| net::get_bytes(METADATA_URL, &[]))?))?;

    let mut seen = HashSet::new();
    let repos: Vec<String> = mods
        .iter()
        .filter_map(|m| m.github.as_deref())
        .map(|g| g.trim().to_owned())
        .filter(|g| seen.insert(g.to_ascii_lowercase()))
        .collect();
    eprintln!("{} mods, {} repositories", mods.len(), repos.len());
    let batches: Vec<&[String]> = repos.chunks(10).collect();
    let mut found: Vec<Repo> = parallel(4, &batches, |batch| fetch_repos(&token, batch, false)).into_iter().flatten().collect();
    // Renamed repositories resolve to the same one under two listed names.
    let mut seen = HashSet::new();
    found.retain(|r| seen.insert(r.name_with_owner.to_ascii_lowercase()));
    found.sort_by_key(|r| r.name_with_owner.to_ascii_lowercase());
    eprintln!("{} repositories alive", found.len());

    let assets: Vec<Asset> = found.into_iter().flat_map(zip_assets).collect();
    eprintln!("reading {} zips", assets.len());
    let manifests = parallel(16, &assets, |asset| {
        manifests(asset.size, |start, end| retry(|| net::range(&asset.url, start, end)).map(|r| r.0)).unwrap_or_else(|e| {
            eprintln!("skipping {}: {e}", asset.url);
            Vec::new()
        })
    });

    let mut releases = releases(&assets, manifests, &mods);
    releases.retain(|r| !is_broken(&broken, &r.id, &r.version));
    if mods.len() < MIN_MODS || releases.len() < MIN_RELEASES {
        return Err(format!("too few results: {} mods, {} releases", mods.len(), releases.len()).into());
    }
    let generated_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let index = Index { schema: SCHEMA, generated_at, smapi, mods, releases };
    if let Some(dir) = Path::new(out).parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(out, serde_json::to_vec(&index)?)?;
    eprintln!("wrote {out}: {} mods, {} releases, SMAPI {}", index.mods.len(), index.releases.len(), index.smapi.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, io::Write};

    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    use super::*;

    #[test]
    fn drops_the_versions_smapi_refuses() {
        let rules = broken(
            r#"{"ModData": {
                "A": {"Id": "x.a", "FormerIds": "x.old", "~6.0.0 | Status": "AssumeBroken"},
                "B": {"ID": "x.b", "1.0~2.0 | Default | Status": "Obsolete", "~ | UpdateKey": "Nexus:1"},
            }}"#,
        )
        .unwrap();
        assert!(is_broken(&rules, "X.A", "6.0.0") && is_broken(&rules, "x.old", "1.0"));
        assert!(!is_broken(&rules, "x.a", "6.0.1") && !is_broken(&rules, "x.other", "1.0"));
        assert!(is_broken(&rules, "x.b", "2.0") && !is_broken(&rules, "x.b", "0.9"));
    }

    #[test]
    fn reads_manifests_without_downloading_the_zip() {
        let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("A/Manifest.json", deflated).unwrap();
        zip.write_all(br#"{"UniqueID":"a.one","Version":"1.0"}"#).unwrap();
        zip.start_file("A/big.bin", stored).unwrap();
        zip.write_all(&vec![7; 1 << 20]).unwrap();
        zip.start_file("B/manifest.json", stored).unwrap();
        zip.write_all(br#"{"UniqueID":"b.two"}"#).unwrap();
        zip.start_file("__MACOSX/B/manifest.json", stored).unwrap();
        zip.write_all(br#"{"UniqueID":"junk"}"#).unwrap();
        // Enough entries to push the central directory past the first 64 KiB read.
        for i in 0..1000 {
            zip.start_file(format!("assets/{i:0>60}.png"), stored).unwrap();
        }
        let data = zip.finish().unwrap().into_inner();

        let fetched = Cell::new(0);
        let found = manifests(data.len() as u64, |start, end| {
            fetched.set(fetched.get() + end - start + 1);
            Ok(data[start as usize..=end as usize].to_vec())
        })
        .unwrap();
        assert_eq!(found.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a.one", "b.two"]);
        assert!(fetched.get() < data.len() as u64 / 2, "fetched {} of {}", fetched.get(), data.len());
    }

    #[test]
    fn parses_list_entries() {
        let mods = list_mods(
            r#"{ "mods": [
                { "name": "Name, Other", "author": "me", "id": "a.b, old.id", "nexus": 5, "github": "o/r" }, // comment
                { "name": "U", "id": "u", "nexus": null, "brokeIn": "1.6", "unofficialUpdate": { "version": "2", "url": "x" } },
                { "name": "B", "id": "b", "brokeIn": "1.6", },
                { "name": "W", "id": "w", "brokeIn": "1.6", "status": "workaround" },
            ] }"#,
        )
        .unwrap();
        assert_eq!(mods[0].ids, ["a.b", "old.id"]);
        assert_eq!((mods[0].name.as_str(), mods[0].nexus, mods[0].github.as_deref()), ("Name", Some(5), Some("o/r")));
        assert_eq!(
            mods.iter().map(|m| m.status).collect::<Vec<_>>(),
            [Compat::Ok, Compat::Unofficial, Compat::Broken, Compat::Workaround]
        );
    }

    #[test]
    fn reads_nexus_update_keys() {
        let keys = |k: &[&str]| nexus_key(&k.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(keys(&["GitHub:a/b", " Nexus : 1915@sub"]), Some(1915));
        assert_eq!(keys(&["Nexus:???", "Chucklefish:4"]), None);
    }
}
