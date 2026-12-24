//! What Explore lists: index releases joined with Nexus data, or pages straight from Nexus.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use hub_core::{
    index::{Compat, Index},
    nexus::{NexusMod, Query, Sort},
    version,
};

/// SMAPI's own page on Nexus; its download is an installer, not a mod.
pub const SMAPI_PAGE: u32 = 2400;

pub struct Catalog {
    pub index: Arc<Index>,
    /// Installable releases that share an archive, the one with the fewest dependencies first.
    archives: Vec<Vec<usize>>,
    /// Positions in `archives` by Nexus page.
    by_page: HashMap<u32, Vec<usize>>,
    /// Positions in `index.mods` by Nexus page.
    listed: HashMap<u32, Vec<usize>>,
}

#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub nexus: Option<u32>,
    /// Mod IDs that count as this entry when installed.
    pub ids: Vec<String>,
    /// IDs of the GitHub releases that one click installs; empty when there are none.
    pub roots: Vec<String>,
    /// Archive those releases come in.
    pub url: Option<String>,
    pub incompatible: bool,
    /// Any installed mod from the Nexus page counts as this entry.
    pub whole_page: bool,
    pub name: String,
    pub summary: String,
    pub author: String,
    pub version: String,
    /// Of the release that one click installs.
    pub github_version: Option<String>,
    pub nexus_version: Option<String>,
    pub downloads: u64,
    pub category: String,
    pub picture: Option<String>,
}

impl Entry {
    /// The user can get it from GitHub or from Nexus.
    pub fn both(&self) -> bool {
        self.nexus.is_some_and(|page| page != SMAPI_PAGE) && !self.roots.is_empty()
    }

    pub fn nexus_is_newer(&self) -> bool {
        self.both()
            && matches!((&self.nexus_version, &self.github_version), (Some(n), Some(g)) if version::newer(n, g))
    }
}

impl Catalog {
    pub fn new(index: Index) -> Self {
        let mut urls: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, release) in index.releases.iter().enumerate().filter(|(_, r)| index.installable(r)) {
            urls.entry(&release.url).or_default().push(i);
        }
        let mut archives: Vec<Vec<usize>> = urls.into_values().collect();
        let mut by_page: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, archive) in archives.iter_mut().enumerate() {
            archive.sort_by_key(|&r| index.releases[r].dependencies.len());
            if let Some(page) = archive.iter().find_map(|&r| index.releases[r].nexus) {
                by_page.entry(page).or_default().push(i);
            }
        }
        let mut listed: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, page) in index.mods.iter().enumerate().filter_map(|(i, m)| Some((i, m.nexus?))) {
            listed.entry(page).or_default().push(i);
        }
        Self { index: Arc::new(index), archives, by_page, listed }
    }

    /// Nexus pages that `github` wants data for.
    pub fn pages(&self) -> Vec<u32> {
        self.by_page.keys().copied().collect()
    }

    /// One entry per archive. Without `meta` for a page, the manifest's data has to do.
    pub fn github(&self, query: &Query, meta: &HashMap<u32, NexusMod>) -> Vec<Entry> {
        let words: Vec<String> = query.search.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let mut found: Vec<(Entry, &str, Option<&NexusMod>)> = self
            .archives
            .iter()
            .filter_map(|archive| {
                let release = &self.index.releases[archive[0]];
                let page = archive.iter().find_map(|&r| self.index.releases[r].nexus);
                let nexus = page.and_then(|p| meta.get(&p));
                if nexus.is_some_and(|n| n.adult) && !query.adult {
                    return None;
                }
                if query.category.as_ref().is_some_and(|c| nexus.is_none_or(|n| n.category != *c)) {
                    return None;
                }
                let ids: Vec<String> = archive.iter().map(|&r| self.index.releases[r].id.clone()).collect();
                let entry = Entry {
                    nexus: page,
                    roots: ids.clone(),
                    ids,
                    url: Some(release.url.clone()),
                    name: release.name.clone(),
                    summary: nexus.map_or(&release.description, |n| &n.summary).clone(),
                    author: release.author.clone(),
                    version: release.version.clone(),
                    github_version: Some(release.version.clone()),
                    nexus_version: nexus.map(|n| n.version.clone()),
                    downloads: nexus.map_or(0, |n| n.downloads),
                    category: nexus.map(|n| n.category.clone()).unwrap_or_default(),
                    picture: nexus.and_then(|n| n.thumbnail.clone()),
                    ..Entry::default()
                };
                let text = format!("{} {} {} {}", entry.name, nexus.map_or("", |n| &n.name), entry.author, entry.summary);
                let text = text.to_lowercase();
                words.iter().all(|w| text.contains(w)).then_some((entry, release.published.as_str(), nexus))
            })
            .collect();
        found.sort_by_cached_key(|(entry, _, _)| entry.name.to_lowercase());
        match query.sort {
            Sort::Name => {}
            Sort::Downloads => found.sort_by_key(|f| std::cmp::Reverse(f.0.downloads)),
            Sort::Updated => found.sort_by(|a, b| b.1.cmp(a.1)),
            Sort::Created => found.sort_by(|a, b| b.2.map(|n| &n.created_at).cmp(&a.2.map(|n| &n.created_at))),
            Sort::Endorsements => found.sort_by(|a, b| b.2.map(|n| n.endorsements).cmp(&a.2.map(|n| n.endorsements))),
        }
        found.into_iter().map(|(entry, _, _)| entry).collect()
    }

    /// The releases that no list of Nexus pages would show.
    pub fn github_only(&self, query: &Query, meta: &HashMap<u32, NexusMod>) -> Vec<Entry> {
        let mut found = self.github(query, meta);
        found.retain(|entry| entry.nexus.is_none());
        found
    }

    pub fn page(&self, page: NexusMod) -> Entry {
        let listed = self.listed.get(&page.id).map_or(&[][..], |l| l);
        let archives = self.by_page.get(&page.id).map_or(&[][..], |a| a);
        // A page can have several archives; the one named like the page is the mod itself.
        let named = |&&a: &&usize| self.index.releases[self.archives[a][0]].name.eq_ignore_ascii_case(&page.name);
        let archive = archives.iter().find(named).or(archives.first()).map(|&a| &self.archives[a]);
        let releases = || archive.into_iter().flatten().map(|&r| &self.index.releases[r]);
        let roots: Vec<String> = releases().map(|r| r.id.clone()).collect();
        let mut ids: Vec<String> = listed.iter().flat_map(|&m| self.index.mods[m].ids.clone()).collect();
        ids.extend(roots.iter().filter(|r| !ids.iter().any(|i| i.eq_ignore_ascii_case(r))).cloned().collect::<Vec<_>>());
        let works = |c: Compat| matches!(c, Compat::Ok | Compat::Optional | Compat::Unknown);
        Entry {
            nexus: Some(page.id),
            incompatible: roots.is_empty()
                && !listed.is_empty()
                && !listed.iter().any(|&m| works(self.index.mods[m].status)),
            url: releases().next().map(|r| r.url.clone()),
            ids,
            roots,
            whole_page: true,
            name: page.name,
            summary: page.summary,
            author: page.author,
            github_version: releases().next().map(|r| r.version.clone()),
            nexus_version: Some(page.version.clone()),
            version: page.version,
            downloads: page.downloads,
            category: page.category,
            picture: page.thumbnail,
        }
    }

    /// Display name of a mod ID.
    pub fn name(&self, id: &str) -> String {
        let listed = self.index.info(id).map(|m| &m.name);
        listed.or_else(|| self.index.release(id).map(|r| &r.name)).map_or_else(|| id.to_owned(), Clone::clone)
    }
}

#[cfg(test)]
mod tests {
    use hub_core::index::{ModInfo, Release, SCHEMA, SmapiRelease};

    use super::*;

    fn release(id: &str, url: &str, nexus: Option<u32>) -> Release {
        Release {
            id: id.into(),
            name: id.into(),
            author: "me".into(),
            description: String::new(),
            version: "1.0".into(),
            repo: String::new(),
            tag: String::new(),
            asset: String::new(),
            url: url.into(),
            size: 0,
            sha256: None,
            published: String::new(),
            nexus,
            dependencies: Vec::new(),
            min_smapi: None,
        }
    }

    fn listed(id: &str, nexus: u32, status: Compat) -> ModInfo {
        ModInfo {
            ids: vec![id.into()],
            name: id.into(),
            author: String::new(),
            nexus: Some(nexus),
            github: None,
            status,
            summary: None,
            broke_in: None,
            unofficial: None,
        }
    }

    fn page(id: u32, name: &str, downloads: u64) -> NexusMod {
        NexusMod {
            id,
            name: name.into(),
            summary: String::new(),
            author: String::new(),
            version: String::new(),
            category: "Maps".into(),
            thumbnail: None,
            downloads,
            endorsements: 0,
            updated_at: String::new(),
            created_at: String::new(),
            adult: id == 9,
        }
    }

    fn catalog() -> Catalog {
        Catalog::new(Index {
            schema: SCHEMA,
            generated_at: 0,
            smapi: SmapiRelease::default(),
            mods: vec![listed("broken", 3, Compat::Broken), listed("fine", 4, Compat::Ok)],
            releases: vec![
                release("Alpha", "a", Some(1)),
                release("Alpha pack", "a", Some(1)),
                release("Beta", "b", Some(2)),
                release("Rude", "c", Some(9)),
                release("broken", "d", Some(3)),
                release("Loner", "e", None),
            ],
        })
    }

    #[test]
    fn github_lists_one_entry_per_archive_filtered_and_sorted() {
        let catalog = catalog();
        let names = |query: &Query, meta: &HashMap<u32, NexusMod>| -> Vec<String> {
            catalog.github(query, meta).into_iter().map(|e| e.name).collect()
        };
        let query = Query::default();
        assert_eq!(names(&query, &HashMap::new()), ["Alpha", "Beta", "Loner", "Rude"]);
        let meta: HashMap<u32, NexusMod> =
            [page(1, "First", 5), page(2, "Second", 50), page(9, "Rude", 1)].into_iter().map(|p| (p.id, p)).collect();
        assert_eq!(names(&query, &meta), ["Beta", "Alpha", "Loner"]);
        assert_eq!(names(&Query { search: "ME first".into(), ..query.clone() }, &meta), ["Alpha"]);
        assert_eq!(names(&Query { category: Some("Maps".into()), adult: true, ..query.clone() }, &meta).len(), 3);
        assert!(names(&Query { category: Some("Items".into()), ..query }, &meta).is_empty());
    }

    #[test]
    fn pages_know_their_release_and_compatibility() {
        let catalog = catalog();
        let entry = catalog.page(page(1, "Alpha", 0));
        assert_eq!((entry.roots.len(), entry.url.as_deref(), entry.incompatible), (2, Some("a"), false));
        let entry = catalog.page(page(3, "x", 0));
        assert!(entry.incompatible && entry.roots.is_empty());
        assert!(!catalog.page(page(4, "x", 0)).incompatible && !catalog.page(page(77, "x", 0)).incompatible);
    }

    #[test]
    fn knows_when_a_mod_is_on_both_sites_and_which_is_newer() {
        let catalog = catalog();
        let at = |id: u32, version: &str| {
            let page = NexusMod { version: version.into(), ..page(id, "Alpha", 0) };
            let listed = catalog.github(&Query::default(), &HashMap::from([(id, page.clone())]));
            let listed = listed.into_iter().find(|e| e.nexus == Some(id));
            let page = catalog.page(page);
            if let Some(listed) = listed {
                assert_eq!((listed.both(), listed.nexus_is_newer()), (page.both(), page.nexus_is_newer()));
            }
            (page.both(), page.nexus_is_newer())
        };
        assert_eq!(at(1, "1.1"), (true, true));
        assert_eq!(at(1, "1.0"), (true, false));
        assert_eq!(at(1, "newest"), (true, false));
        assert_eq!(at(77, "9.0"), (false, false));
        let smapi = Entry { nexus: Some(SMAPI_PAGE), roots: vec!["x".into()], ..Entry::default() };
        assert!(!smapi.both());
        let alone = catalog.github_only(&Query::default(), &HashMap::new());
        assert_eq!(alone.iter().map(|e| (e.name.as_str(), e.both())).collect::<Vec<_>>(), [("Loner", false)]);
    }
}
