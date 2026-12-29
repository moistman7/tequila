//! The sources the player added, in `marketplace-sources.json` beside the
//! launcher's settings. There are none until then: Tequila comes with no source
//! and suggests none.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{
    adapters::{self, Found, Listing},
    cache::{Cache, Index, now, write_json},
    fetch::{FetchError, Http, source_url},
    types::{
        Format, HealthStatus, ProbeResult, SourceConfig, SourceView, StoredMod, is_short_hash,
        short_hash,
    },
};

const VERSION: u32 = 1;
/// A source is asked again after this.
pub const FRESH: u64 = 15 * 60;
/// The lists that are read at once.
const PAGES: usize = 3;
/// A source that was read to its end is read that far again after this; until
/// then only its first lists are, where new mods are.
const WHOLE: u64 = 24 * 3600;
/// More mods of a source than this are not kept.
const MOST_MODS: usize = 20_000;

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    sources: Vec<SourceConfig>,
}

#[derive(Clone)]
pub struct Sources {
    pub path: PathBuf,
    pub cache: Cache,
}

fn changing() -> MutexGuard<'static, ()> {
    static CHANGING: Mutex<()> = Mutex::new(());
    CHANGING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the player fills in.
#[derive(Clone, Debug, Default)]
pub struct Wanted {
    pub url: String,
    /// Empty: what the source calls itself.
    pub name: String,
    /// None: found out.
    pub format: Option<Format>,
}

impl Sources {
    pub fn list(&self) -> Result<Vec<SourceConfig>> {
        read(&self.path)
    }

    pub fn get(&self, id: &str) -> Result<SourceConfig> {
        self.list()?
            .into_iter()
            .find(|source| source.id == id)
            .context("This source is no longer there")
    }

    fn change(&self, change: impl FnOnce(&mut Vec<SourceConfig>) -> Result<()>) -> Result<()> {
        let _held = changing();
        let mut sources = read(&self.path)?;
        change(&mut sources)?;
        write_json(
            &self.path,
            &Saved {
                version: VERSION,
                sources,
            },
        )
    }

    pub fn view(&self, config: SourceConfig) -> SourceView {
        let index = self.cache.index(&config.id);
        let tried = index.tried_at.unwrap_or(0);
        let now = now();
        SourceView {
            status: index.status,
            message: index.message.clone(),
            synced_at: index.synced_at,
            count: index.mods.len(),
            has_more: index.next.is_some(),
            // (A clock set back must not keep a list for ever.)
            stale: config.enabled && !(tried <= now && now - tried < FRESH),
            config,
        }
    }

    pub fn views(&self) -> Result<Vec<SourceView>> {
        Ok(self
            .list()?
            .into_iter()
            .map(|source| self.view(source))
            .collect())
    }

    /// Adds a source after reading its first list, so that one that is of no use
    /// never gets in.
    pub fn add(&self, http: &Http, wanted: &Wanted) -> Result<SourceView> {
        let url = source_url(&wanted.url)?;
        self.is_new(url.as_str(), None)?;
        let id = short_hash(&format!("{url} {}", now()));
        let found = adapters::probe(http, &id, url.as_str(), wanted.format)?;
        let config = SourceConfig {
            name: name_for(&wanted.name, &found, &url),
            id,
            url: url.into(),
            enabled: true,
            format: found.format,
            endpoint: found.endpoint,
            added_at: now(),
        };
        self.take_in(&config.id, vec![found.listing], true)?;
        self.change(|sources| {
            sources.push(config.clone());
            Ok(())
        })?;
        Ok(self.view(config))
    }

    /// A new address is read like a new source. The source stays the same one,
    /// so what was installed from it stays its own.
    pub fn edit(&self, http: &Http, id: &str, wanted: &Wanted) -> Result<SourceView> {
        let mut config = self.get(id)?;
        let url = source_url(&wanted.url)?;
        self.is_new(url.as_str(), Some(id))?;
        let moved = url.as_str() != config.url
            || wanted.format.is_some_and(|format| format != config.format);
        if moved {
            let found = adapters::probe(http, id, url.as_str(), wanted.format)?;
            config.name = name_for(&wanted.name, &found, &url);
            config.format = found.format;
            config.endpoint = found.endpoint;
            config.url = url.into();
            self.cache.remove(id);
            self.take_in(id, vec![found.listing], true)?;
        } else if !wanted.name.trim().is_empty() {
            config.name = short_name(&wanted.name);
        }
        self.replace(config.clone())?;
        Ok(self.view(config))
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let mut config = self.get(id)?;
        config.enabled = enabled;
        self.replace(config)
    }

    fn replace(&self, config: SourceConfig) -> Result<()> {
        self.change(|sources| {
            let old = sources
                .iter_mut()
                .find(|source| source.id == config.id)
                .context("This source is no longer there")?;
            *old = config;
            Ok(())
        })
    }

    /// Forgets a source and what it gave. What is installed stays.
    pub fn remove(&self, id: &str) -> Result<()> {
        self.change(|sources| {
            sources.retain(|source| source.id != id);
            Ok(())
        })?;
        self.cache.remove(id);
        Ok(())
    }

    fn is_new(&self, url: &str, but: Option<&str>) -> Result<()> {
        let there = self
            .list()?
            .into_iter()
            .find(|source| source.url == url && Some(source.id.as_str()) != but);
        if let Some(there) = there {
            bail!("This address is there already, as {}", there.name);
        }
        Ok(())
    }

    /// Reads a source again from the start, or goes on where it stopped. What
    /// went wrong is kept with the source, not given back.
    pub fn sync(&self, http: &Http, id: &str, more: bool) -> Result<SourceView> {
        let config = self.get(id)?;
        let start = if more {
            match self.cache.index(id).next.clone() {
                Some(next) => next,
                None => return Ok(self.view(config)),
            }
        } else {
            config.endpoint.clone()
        };
        let mut lists: Vec<Listing> = Vec::new();
        let mut next = Some(start);
        let mut read = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut failed = None;
        while let Some(url) = next.take() {
            if lists.len() >= PAGES || read.contains(&url) {
                break;
            }
            match adapters::read(http, id, config.format, &url) {
                Ok(list) => {
                    // The same mods once more: the site has no such page and
                    // shows another one in its place.
                    let mut new = 0;
                    for own in &list.mods {
                        new += usize::from(seen.insert(own.item.key.id.clone()));
                    }
                    if new == 0
                        && let Some(last) = lists.last_mut()
                    {
                        last.next = None;
                        break;
                    }
                    next.clone_from(&list.next);
                    lists.push(list);
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            }
            read.push(url);
        }
        match failed {
            // (Half of what was wanted is no failure; the rest can be had later.)
            Some(error) if lists.is_empty() => self.cache.update(id, |index| {
                index.tried_at = Some(now());
                index.status = error.status();
                index.message = Some(error.to_string());
                // The end of the pages is not always marked.
                if more && matches!(error, FetchError::Format(_) | FetchError::Status(400 | 404)) {
                    index.next = None;
                    index.whole_at = index.tried_at;
                    index.status = HealthStatus::Ok;
                    index.message = None;
                }
            })?,
            _ => self.take_in(id, lists, !more)?,
        }
        // (Removed while it was read.)
        if self.get(id).is_err() {
            self.cache.remove(id);
        }
        Ok(self.view(config))
    }

    /// Puts lists into a source's index.
    fn take_in(&self, id: &str, lists: Vec<Listing>, from_start: bool) -> Result<()> {
        let complete = from_start && lists.first().is_some_and(|list| list.complete);
        let next = lists.last().and_then(|list| list.next.clone());
        let last: Vec<String> = lists
            .last()
            .into_iter()
            .flat_map(|list| &list.mods)
            .map(|own| own.item.key.id.clone())
            .collect();
        let mods: Vec<StoredMod> = lists.into_iter().flat_map(|list| list.mods).collect();
        self.cache.update(id, |index| {
            let mut old: HashMap<String, StoredMod> = std::mem::take(&mut index.mods)
                .into_iter()
                .map(|own| (own.item.key.id.clone(), own))
                .collect();
            let order: Vec<String> = mods.iter().map(|own| own.item.key.id.clone()).collect();
            let had_more = !old.is_empty();
            let meets_known = last.iter().any(|id| old.contains_key(id));
            for own in mods {
                let own = match old.remove(&own.item.key.id) {
                    Some(before) => with_page_of(own, before),
                    None => own,
                };
                old.insert(own.item.key.id.clone(), own);
            }
            let first: Vec<StoredMod> = order.iter().filter_map(|id| old.remove(id)).collect();
            let mut rest: Vec<StoredMod> = if complete {
                Vec::new()
            } else {
                old.into_values().collect()
            };
            rest.sort_by(|a, b| a.item.key.cmp(&b.item.key));
            index.mods = if from_start {
                first.into_iter().chain(rest).collect()
            } else {
                rest.into_iter().chain(first).collect()
            };
            index.mods.truncate(MOST_MODS);
            let now = now();
            let whole = meets_known
                && index.whole_at.is_some_and(|at| at <= now && now - at < WHOLE);
            // (Read again from the start, it goes on where it had come to.)
            if !from_start || !had_more || complete || (index.next.is_none() && !whole) {
                index.next = next;
                if index.next.is_none() {
                    index.whole_at = Some(now);
                }
            }
            index.synced_at = Some(now);
            index.tried_at = index.synced_at;
            index.status = HealthStatus::Ok;
            index.message = None;
        })
    }
}

/// A list tells less than a mod's own page. What that told stays, unless the
/// mod has changed since.
fn with_page_of(mut new: StoredMod, before: StoredMod) -> StoredMod {
    if !new.has_page || before.page_read_at.is_none() {
        return new;
    }
    let same = (new.item.updated_at.is_none() || new.item.updated_at <= before.item.updated_at)
        && (new.item.version.is_none() || new.item.version == before.item.version);
    new.page_read_at = before.page_read_at.filter(|_| same);
    new.files = before.files;
    new.description_html = before.description_html;
    new.history = before.history;
    new.requirements = before.requirements;
    new.thumbnail = new.thumbnail.or(before.thumbnail);
    if !before.screenshots.is_empty() {
        new.screenshots = before.screenshots;
        new.item.pictures = new.screenshots.len();
    }
    let (item, old) = (&mut new.item, before.item);
    item.version = item.version.take().or(old.version);
    item.updated_at = item.updated_at.take().or(old.updated_at);
    item.license = item.license.take().or(old.license);
    item.file_size_bytes = item.file_size_bytes.or(old.file_size_bytes);
    if item.author.is_empty() {
        item.author = old.author;
    }
    if item.summary.is_empty() {
        item.summary = old.summary;
    }
    new
}

fn read(path: &Path) -> Result<Vec<SourceConfig>> {
    let bytes = match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        bytes => bytes.context("Reading marketplace-sources.json")?,
    };
    let saved: Saved = serde_json::from_slice(&bytes)
        .context("marketplace-sources.json is damaged. Rename it to start a new one")?;
    ensure!(
        saved.version == VERSION,
        "marketplace-sources.json was written by another version of the launcher"
    );
    // (The id names files. Anyone can edit this one.)
    ensure!(
        saved.sources.iter().all(|source| is_short_hash(&source.id)),
        "marketplace-sources.json is damaged. Rename it to start a new one"
    );
    Ok(saved.sources)
}

fn short_name(name: &str) -> String {
    super::text::shorten(&super::text::words(name), 60)
}

fn name_for(wanted: &str, found: &Found, url: &reqwest::Url) -> String {
    let own = found.listing.name.as_deref().unwrap_or_default();
    [wanted, own, url.host_str().unwrap_or("Source")]
        .into_iter()
        .map(short_name)
        .find(|name| !name.is_empty())
        .unwrap_or_default()
}

/// Reads a source without adding it.
pub fn probe(http: &Http, wanted: &Wanted) -> Result<ProbeResult> {
    let url = source_url(&wanted.url)?;
    let found = adapters::probe(http, &short_hash("probe"), url.as_str(), wanted.format)?;
    Ok(ProbeResult {
        name: name_for(&wanted.name, &found, &url),
        url: url.into(),
        format: found.format,
        count: found.listing.mods.len(),
        has_more: found.listing.next.is_some(),
        sample: found
            .listing
            .mods
            .iter()
            .take(5)
            .map(|own| own.item.title.clone())
            .collect(),
    })
}

/// Its index has the mod.
pub fn find<'a>(index: &'a Index, id: &str) -> Option<&'a StoredMod> {
    index.mods.iter().find(|own| own.item.key.id == id)
}
