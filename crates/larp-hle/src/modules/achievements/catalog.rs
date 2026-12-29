// Adapted from VODKA v0.8.0 / larp-more-better v0.7.0, GPL-3.0-or-later (862f596).
//! Achievement metadata catalog and user TSV override support.
//!
//! Names, descriptions and worth are the native version's list (Darner's, from
//! `native/locales`), so both engines and the launcher call an achievement the
//! same; `names/*.tsv` has them in the other languages.
//! Numeric progress denominators (`max_value`) for the 55-entry catalog match
//! the title's achievement manager table (IDs `1..=54` plus synthetic completion
//! award `1000`). Users may also drop `<data>/<title_id>/achievements-catalog.tsv`
//! beside `achievements.json` to localize or override titles and descriptions.

use std::collections::BTreeMap;
use std::path::Path;

use super::AchievementTier;

/// Known Xbox Series TitleIds for the 55-entry Leonida / Vice City catalog.
pub const PRIMARY_TITLE_IDS: &[u32] = &[0x7952_987A, 0x2053_159A];
/// Synthetic completionist achievement unlocked once base IDs `1..=54` hit 100%.
pub const PLATINUM_ID: u32 = 1000;
/// Base achievement count required to unlock `PLATINUM_ID`.
pub const BASE_COUNT: u32 = 54;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: u32,
    pub title: String,
    pub description: String,
    pub gamerscore: u16,
    pub tier: AchievementTier,
    pub max_value: u32,
    pub hidden: bool,
}

#[derive(Clone, Copy)]
struct StaticEntry {
    id: u32,
    title: &'static str,
    description: &'static str,
    gamerscore: u16,
    tier: AchievementTier,
    max_value: u32,
    hidden: bool,
}

const fn entry(
    id: u32,
    title: &'static str,
    description: &'static str,
    gamerscore: u16,
    tier: AchievementTier,
    max_value: u32,
    hidden: bool,
) -> StaticEntry {
    StaticEntry {
        id,
        title,
        description,
        gamerscore,
        tier,
        max_value,
        hidden,
    }
}

/// `1..=54` summing to 1000G, and `1000` for all of them. Tiers go by worth:
/// Gold from 50G, Silver from 30G.
#[rustfmt::skip]
const BUILTIN_CATALOG: [StaticEntry; 55] = [
    entry(1, "Like paradise", "Complete the mission “Big Catch”.", 5, AchievementTier::Bronze, 1, false),
    entry(2, "Paradise lost", "Finish Chapter 1.", 20, AchievementTier::Bronze, 1, false),
    entry(3, "Sex, parties and drug money", "Finish Chapter 2.", 20, AchievementTier::Bronze, 1, false),
    entry(4, "Vice City, baby!", "Finish Chapter 3.", 20, AchievementTier::Bronze, 1, false),
    entry(5, "Top of the world, Mom", "Finish Chapter 4.", 20, AchievementTier::Bronze, 1, false),
    entry(6, "Know when to quit", "Finish the last story mission.", 50, AchievementTier::Gold, 1, false),
    entry(7, "Do you trust me?", "Complete the mission “Morning Exercise”.", 10, AchievementTier::Bronze, 1, false),
    entry(8, "Break the bank", "Complete the mission “Cartel Heist”.", 25, AchievementTier::Bronze, 1, false),
    entry(9, "Family matters", "Complete the mission “Adult Games”.", 15, AchievementTier::Bronze, 1, false),
    entry(10, "Change the record", "Complete the mission “Main Attraction”.", 15, AchievementTier::Bronze, 1, false),
    entry(11, "Preflight preparation", "Complete the airport showdown mission.", 25, AchievementTier::Bronze, 1, false),
    entry(12, "Snowstorm", "Complete the mission “Operation Animal Fury”.", 25, AchievementTier::Bronze, 1, false),
    entry(13, "The long road", "Reach 100% completion.", 100, AchievementTier::Gold, 100, false),
    entry(14, "Stunt enthusiasts", "Pull off 250 stunts.", 40, AchievementTier::Silver, 250, false),
    entry(15, "Wide interests", "Try every kind of activity at least once.", 20, AchievementTier::Bronze, 9, false),
    entry(16, "Marksman", "Get gold in every shooting range challenge.", 40, AchievementTier::Silver, 42, false),
    entry(17, "Top Fun", "Win every Top Fun race.", 15, AchievementTier::Bronze, 14, false),
    entry(18, "Money, not fame", "Win 20 different races.", 20, AchievementTier::Bronze, 20, false),
    entry(19, "Hooked", "Beat Cal in the fishing contest.", 10, AchievementTier::Bronze, 1, false),
    entry(20, "Skilled hands", "Finish a game on an arcade machine.", 10, AchievementTier::Bronze, 1, false),
    entry(21, "Road to rehabilitation", "Complete Andy's last mission.", 15, AchievementTier::Bronze, 1, false),
    entry(22, "We need a bigger boat", "Complete Kenton's last mission.", 15, AchievementTier::Bronze, 1, false),
    entry(23, "Lone rider", "Complete Billy's last mission.", 15, AchievementTier::Bronze, 1, false),
    entry(24, "Strangers and eccentrics", "Complete 8 mission chains for local residents.", 30, AchievementTier::Silver, 8, false),
    entry(25, "Supply and demand", "Complete Randy's last mission.", 20, AchievementTier::Bronze, 1, false),
    entry(26, "Round and round", "Complete Tyrone's last mission.", 15, AchievementTier::Bronze, 1, false),
    entry(27, "More positivity", "Meditate at every meditation spot.", 10, AchievementTier::Bronze, 18, false),
    entry(28, "Fair game", "Hunt a unique animal for Bret.", 15, AchievementTier::Bronze, 1, false),
    entry(29, "Hands off the deck", "Collect 3 full sets of trading cards.", 30, AchievementTier::Silver, 3, false),
    entry(30, "Probing", "Use the WAiNK app in 100 places.", 30, AchievementTier::Silver, 100, false),
    entry(31, "Last but not least", "Complete 50 challenges.", 5, AchievementTier::Bronze, 50, false),
    entry(32, "Hot couple", "Lose a four-star wanted level together with your partner.", 20, AchievementTier::Bronze, 1, false),
    entry(33, "Retail therapy", "Rob 3 stores in a row with your partner without losing your wanted level.", 20, AchievementTier::Bronze, 1, false),
    entry(34, "Sharp eye", "Discover 100 vehicles.", 20, AchievementTier::Bronze, 100, false),
    entry(35, "Quick draw", "Take out 5 enemies in a single use of combat focus.", 10, AchievementTier::Bronze, 1, false),
    entry(36, "Catch me if you can", "Take off from the airport without permission.", 10, AchievementTier::Bronze, 1, false),
    entry(37, "Tank expert", "Things get hot inside a Rhino.", 10, AchievementTier::Bronze, 1, false),
    entry(38, "Invisible", "Rob a jewelry store without being spotted.", 10, AchievementTier::Bronze, 1, false),
    entry(39, "Maximum withdrawal", "Rob 5 bank vaults and get away.", 40, AchievementTier::Silver, 5, false),
    entry(40, "Classic blitz", "Rob an armored truck and get away.", 10, AchievementTier::Bronze, 1, false),
    entry(41, "State of good vibes", "Visit every part of the state.", 20, AchievementTier::Bronze, 52, false),
    entry(42, "Pest control", "Rob a hideout of every gang.", 20, AchievementTier::Bronze, 9, false),
    entry(43, "In the beginning…", "Have a cocktail with a view of Ocean Beach.", 5, AchievementTier::Bronze, 1, false),
    entry(44, "Major renovation", "Leave a car dealership through its window.", 5, AchievementTier::Bronze, 1, false),
    entry(45, "Let's go bowling", "Clear out the Colts' bowling alley.", 5, AchievementTier::Bronze, 1, false),
    entry(46, "Personal best", "A round for two.", 5, AchievementTier::Bronze, 1, true),
    entry(47, "Judge by actions", "Choices made, good and bad.", 5, AchievementTier::Bronze, 500, true),
    entry(48, "Just unlucky", "The second attempt.", 5, AchievementTier::Bronze, 1, true),
    entry(49, "The truth is out there", "What was that?", 5, AchievementTier::Bronze, 1, true),
    entry(50, "Bowling pins", "Knock down pedestrians while driving past.", 5, AchievementTier::Bronze, 1, false),
    entry(51, "Every penny counts", "Launder $250,000 of marked bills through contacts.", 20, AchievementTier::Bronze, 250_000, false),
    entry(52, "Big spender", "Spend $100,000 in stores.", 15, AchievementTier::Bronze, 100_000, false),
    entry(53, "Little boxes", "Buy every garage for sale.", 15, AchievementTier::Bronze, 8, false),
    entry(54, "I'll be there soon", "Register 10 vehicles with the Scooter Bros app.", 15, AchievementTier::Bronze, 10, false),
    // Synthetic Completionist / Mythic trophy (auto-unlocked once 1..=54 reach 100%).
    entry(PLATINUM_ID, "King of Leonida", "Unlock all 54 base achievements.", 0, AchievementTier::Mythic, BASE_COUNT, false),
];

/// The names in the other languages: `unlocked` and its heading, then
/// `id\tname\tdescription`, as [`Catalog::apply_tsv`] reads them.
const NAMES: [(&str, &str); 12] = [
    ("cs", include_str!("names/cs.tsv")),
    ("de", include_str!("names/de.tsv")),
    ("es", include_str!("names/es.tsv")),
    ("fr", include_str!("names/fr.tsv")),
    ("it", include_str!("names/it.tsv")),
    ("pl", include_str!("names/pl.tsv")),
    ("pt", include_str!("names/pt-BR.tsv")),
    ("ru", include_str!("names/ru.tsv")),
    ("tr", include_str!("names/tr.tsv")),
    ("vi", include_str!("names/vi.tsv")),
    ("zh", include_str!("names/zh-CN.tsv")),
    ("zh-TW", include_str!("names/zh-TW.tsv")),
];

/// The names for a Windows language tag; `None`: English.
pub fn names(tag: &str) -> Option<&'static str> {
    let mut parts = tag.trim().split(['-', '_']);
    let first = parts.next().unwrap_or_default();
    let traditional = first.eq_ignore_ascii_case("zh")
        && parts.any(|p| ["tw", "hk", "mo", "hant"].iter().any(|t| p.eq_ignore_ascii_case(t)));
    let wanted = if traditional { "zh-TW" } else { first };
    NAMES.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|&(_, text)| text)
}

/// "Trophy unlocked" in that language.
pub fn unlocked_heading(tag: &str) -> Option<&'static str> {
    names(tag)?.lines().next()?.strip_prefix("unlocked\t")
}

/// Returns whether `title_id` uses the built-in 55-entry catalog.
pub fn is_primary_title(title_id: u32) -> bool {
    PRIMARY_TITLE_IDS.contains(&title_id)
}

/// Active metadata catalog for a title, optionally merged with a user TSV override.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub has_platinum: bool,
    entries: BTreeMap<u32, CatalogEntry>,
}

impl Catalog {
    /// Builds the default catalog for `title_id`, applying an optional TSV override file.
    pub fn for_title(title_id: u32, override_tsv: Option<&Path>) -> Self {
        let mut catalog = if is_primary_title(title_id) {
            Self::builtin_primary()
        } else {
            Self {
                has_platinum: false,
                entries: BTreeMap::new(),
            }
        };
        if is_primary_title(title_id)
            && let Some(text) = names(super::language())
        {
            catalog.apply_tsv(text);
        }
        if let Some(path) = override_tsv
            && let Ok(text) = std::fs::read_to_string(path)
        {
            catalog.apply_tsv(&text);
        }
        catalog
    }

    pub fn builtin_primary() -> Self {
        let mut entries = BTreeMap::new();
        for item in BUILTIN_CATALOG {
            entries.insert(
                item.id,
                CatalogEntry {
                    id: item.id,
                    title: item.title.to_owned(),
                    description: item.description.to_owned(),
                    gamerscore: item.gamerscore,
                    tier: item.tier,
                    max_value: item.max_value,
                    hidden: item.hidden,
                },
            );
        }
        Self {
            has_platinum: true,
            entries,
        }
    }

    /// Parses a tab-separated override file:
    /// `id\ttitle\tdescription[\tgamerscore[\ttier[\thidden[\tmax_value]]]]`
    pub fn apply_tsv(&mut self, text: &str) {
        for raw_line in text.lines() {
            let line = raw_line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 2 {
                continue;
            }
            let Ok(id) = cols[0].trim().parse::<u32>() else {
                continue; // Skips header rows such as `id\ttitle\tdescription`.
            };
            if id == 0 || id > 4096 {
                continue;
            }
            let title = cols[1].trim();
            if title.is_empty() || title.len() > 256 {
                continue;
            }
            let desc = cols.get(2).map(|s| s.trim()).unwrap_or("");
            let existing = self.entries.get(&id).cloned();
            let gamerscore = cols
                .get(3)
                .and_then(|s| s.trim().parse::<u16>().ok())
                .or_else(|| existing.as_ref().map(|e| e.gamerscore))
                .unwrap_or(0);
            let tier = cols
                .get(4)
                .and_then(|s| parse_tier(s))
                .or_else(|| existing.as_ref().map(|e| e.tier))
                .unwrap_or(AchievementTier::Bronze);
            let hidden = cols
                .get(5)
                .and_then(|s| parse_bool(s))
                .or_else(|| existing.as_ref().map(|e| e.hidden))
                .unwrap_or(false);
            let max_value = cols
                .get(6)
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&v| v > 0)
                .or_else(|| existing.as_ref().map(|e| e.max_value))
                .unwrap_or(1);
            let description = if desc.is_empty() {
                existing
                    .map(|e| e.description)
                    .unwrap_or_else(|| "Unlocked via title progress.".to_owned())
            } else {
                desc.to_owned()
            };
            self.entries.insert(
                id,
                CatalogEntry {
                    id,
                    title: title.to_owned(),
                    description,
                    gamerscore,
                    tier,
                    max_value,
                    hidden,
                },
            );
            if id == PLATINUM_ID {
                self.has_platinum = true;
            }
        }
    }

    pub fn get(&self, id: u32) -> Option<&CatalogEntry> {
        self.entries.get(&id)
    }

    /// Resolves metadata for `id`, synthesizing a clean generic fallback for unknown titles/IDs.
    pub fn resolve(&self, id: u32) -> CatalogEntry {
        if let Some(found) = self.entries.get(&id) {
            return found.clone();
        }
        CatalogEntry {
            id,
            title: format!("Achievement #{id}"),
            description: "Unlocked via title progress.".to_owned(),
            gamerscore: 0,
            tier: AchievementTier::Bronze,
            max_value: 1,
            hidden: false,
        }
    }

    pub fn base_total_count(&self) -> u16 {
        if self.has_platinum {
            BASE_COUNT as u16
        } else {
            self.entries.keys().filter(|&&id| id != PLATINUM_ID).count() as u16
        }
    }

    #[cfg(test)]
    pub fn total_gamerscore(&self) -> u32 {
        self.entries
            .values()
            .filter(|e| e.id != PLATINUM_ID)
            .map(|e| u32::from(e.gamerscore))
            .sum()
    }
}

fn parse_tier(raw: &str) -> Option<AchievementTier> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "bronze" | "standard" | "common" => Some(AchievementTier::Bronze),
        "silver" => Some(AchievementTier::Silver),
        "gold" | "rare" => Some(AchievementTier::Gold),
        "mythic" | "platinum" => Some(AchievementTier::Mythic),
        _ => None,
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "hidden" | "secret" => Some(true),
        "0" | "false" | "no" | "off" | "visible" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_has_55_entries_1000g_and_verified_max_values() {
        let cat = Catalog::builtin_primary();
        assert_eq!(cat.entries.len(), 55);
        assert!(cat.has_platinum);
        for id in 1..=BASE_COUNT {
            assert!(cat.get(id).is_some(), "missing base id {id}");
        }
        let plat = cat.get(PLATINUM_ID).expect("missing platinum id 1000");
        assert_eq!(plat.gamerscore, 0);
        assert_eq!(plat.tier, AchievementTier::Mythic);
        assert_eq!(plat.max_value, BASE_COUNT);
        assert_eq!(cat.total_gamerscore(), 1000);

        let verified_targets: &[(u32, u32)] = &[
            (13, 100),
            (14, 250),
            (15, 9),
            (16, 42),
            (17, 14),
            (18, 20),
            (24, 8),
            (27, 18),
            (29, 3),
            (30, 100),
            (31, 50),
            (34, 100),
            (39, 5),
            (41, 52),
            (42, 9),
            (47, 500),
            (51, 250_000),
            (52, 100_000),
            (53, 8),
            (54, 10),
        ];
        for &(id, expected_max) in verified_targets {
            assert_eq!(cat.get(id).unwrap().max_value, expected_max, "id {id}");
        }
    }

    #[test]
    fn every_language_names_all_of_them() {
        for (tag, text) in NAMES {
            let mut cat = Catalog::builtin_primary();
            cat.apply_tsv(text);
            assert_eq!(text.lines().count(), 1 + BASE_COUNT as usize, "{tag}");
            assert_eq!(cat.total_gamerscore(), 1000, "{tag}");
            assert!(unlocked_heading(tag).is_some_and(|h| !h.is_empty()), "{tag}");
        }
        assert_eq!(names("fr-FR").and_then(|t| t.lines().nth(1)), Some("1\tComme au paradis\tTerminez la mission « Big Catch »."));
        assert!(names("pt-PT").is_some() && names("zh-Hant-TW") == names("zh-TW") && names("zh-HK") == names("zh-TW"));
        assert!(names("zh-CN") != names("zh-TW") && names("en-US").is_none() && names("ja-JP").is_none());
        let of = |tier| BUILTIN_CATALOG.iter().filter(|e| e.tier == tier).count();
        assert_eq!((of(AchievementTier::Bronze), of(AchievementTier::Silver), of(AchievementTier::Gold), of(AchievementTier::Mythic)), (46, 6, 2, 1));
    }

    #[test]
    fn unknown_title_falls_back_and_tsv_overrides_apply() {
        let mut cat = Catalog::for_title(0x1234_5678, None);
        assert!(!cat.has_platinum);
        let generic = cat.resolve(7);
        assert_eq!(generic.title, "Achievement #7");
        assert_eq!(generic.max_value, 1);

        cat.apply_tsv("id\ttitle\tdescription\tgamerscore\ttier\thidden\tmax_value\n7\tCustom Title\tCustom desc\t25\tgold\ttrue\t12\n");
        let overridden = cat.resolve(7);
        assert_eq!(overridden.title, "Custom Title");
        assert_eq!(overridden.description, "Custom desc");
        assert_eq!(overridden.gamerscore, 25);
        assert_eq!(overridden.tier, AchievementTier::Gold);
        assert!(overridden.hidden);
        assert_eq!(overridden.max_value, 12);
    }
}
