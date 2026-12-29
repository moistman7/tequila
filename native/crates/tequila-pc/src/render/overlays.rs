//! Optional shader overlays. A rejected pack cannot partially replace a material.
use super::{ENTRY, Entry, HEAD, Pack, Stage, USUAL};
use std::collections::BTreeMap;
use std::path::Path;

impl Pack {
    pub(super) fn overlay(&self, hash: u64, stage: Stage) -> Option<(&Pack, &Entry)> {
        if self.overlays.is_empty() {
            return None;
        }
        let p = &self.layers[*self.overlays.get(&(hash, stage))?];
        Some((p, p.entry((hash, stage, USUAL))?))
    }
    fn attach(&mut self, path: &Path) -> Result<usize, String> {
        let size = path.metadata().map_err(|e| e.to_string())?.len();
        if !(72..=268435456).contains(&size) {
            return Err("invalid overlay size".into());
        }
        let layer = Pack::open(path)?;
        let bytes = layer.map.bytes();
        let count = layer.programs.len();
        if !(1..=512).contains(&count)
            || u64::from_le_bytes(bytes[8..16].try_into().unwrap()) != count as u64
        {
            return Err("invalid overlay index".into());
        }
        for (i, e) in layer.programs.iter().enumerate() {
            let at = HEAD + i * ENTRY;
            let (h, s) = (e.hash, e.stage);
            if e.form != USUAL
                || bytes[at..at + 8] != h.to_le_bytes()
                || bytes[at + 8] != s as u8
                || bytes[at + 9..at + 12] != [0; 3]
                || bytes[at + 52..at + 56] != [0; 4]
            {
                return Err("use sorted standard entries".into());
            }
            if self.overlays.contains_key(&(h, s))
                || self.enhanced.as_ref().is_some_and(|p| p.has(h, s))
            {
                return Err(format!("shader conflict {h:016x} {s:?}"));
            }
            let Some(orig) = self.entry(e.key()) else {
                return Err(format!("missing original {h:016x} {s:?}"));
            };
            let payload = &bytes[e.at..e.at + e.bindings + e.code];
            if blake3::hash(payload).as_bytes()[..24] != bytes[at + 24..at + 48] {
                return Err(format!("bad checksum {h:016x}"));
            }
            let new = layer.bindings(e)?;
            let old = self.bindings(orig)?;
            if old.stage != new.stage
                || old.root_cbvs != new.root_cbvs
                || old.root_srvs != new.root_srvs
                || old.root_uavs != new.root_uavs
            {
                return Err(format!("incompatible root bindings {h:016x}"));
            }
            let code = layer.code(e);
            if code.len() < 32
                || !code.starts_with(b"DXBC")
                || code[24..28] != (code.len() as u32).to_le_bytes()
            {
                return Err(format!("invalid container {h:016x}"));
            }
        }
        let index = self.layers.len();
        for e in &layer.programs {
            self.overlays.insert((e.hash, e.stage), index);
        }
        self.layers.push(layer);
        Ok(count)
    }

    pub(in crate::render) fn with_profiles(mut self, base: &Path) -> Self {
        if self.others.is_some() {
            return self;
        }
        let map = std::env::var("TEQUILA_MOD_OVERLAYS").unwrap_or_default();
        let ready: BTreeMap<_, _> = map.split(';').filter_map(|s| s.split_once('=')).collect();
        for p in crate::mods::profiles::active() {
            let file = if p.sources.is_empty() {
                if !p.pack().is_file() {
                    continue;
                }
                p.pack()
            } else {
                let Some(key) = ready
                    .get(p.id.as_str())
                    .filter(|k| k.len() == 64 && k.bytes().all(|c| c.is_ascii_hexdigit()))
                else {
                    tracing::warn!("Mod overlay {} not prepared", p.id);
                    continue;
                };
                base.with_file_name("mod-cache")
                    .join(&p.id)
                    .join(format!("{key}.pack"))
            };
            match self.attach(&file) {
                Ok(n) => tracing::info!("Mod overlay {} active: {n} shaders", p.id),
                Err(why) => tracing::warn!("Mod overlay {} rejected: {why}", p.id),
            }
        }
        self
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local stock pack and compatible overlay"]
    fn mod_overlay_local() {
        let mut p = Pack::open(Path::new(&std::env::var_os("EG150_BASE").unwrap())).unwrap();
        let file = std::path::PathBuf::from(std::env::var_os("EG150_SIDE").unwrap());
        assert_eq!(p.attach(&file), Ok(21));
        assert!(p.attach(&file).unwrap_err().contains("conflict"));
        assert_eq!((p.layers.len(), p.overlays.len()), (1, 21));
        for &(h, s) in p.overlays.keys() {
            let a = p.program(h, s).unwrap();
            assert_eq!(Some(a.code.len()), p.code_len(h, s));
            assert!(*a.code == *p.layers[0].program(h, s).unwrap().code);
        }
    }
}
