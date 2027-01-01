//! Per-device feature toggles (`<device>/features.json`), defined in cli/libexec/arm64/features-def.json (shared with
//! the boot, which applies them at the next one: crate::boot::jobs, and for a retail device crate::retail::services).
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feature {
    pub id: String,
    pub title: String,
    pub desc: String,
    /// what runs behind it (daemons, extensions), for tooltips and the MCP server (a retail device's: its services)
    #[serde(default)]
    pub tech: String,
    #[serde(default)]
    pub default: bool,
    /// the kinds of device ([`kind`]) where, neither switched on nor off, it comes on when an app needs it
    #[serde(default)]
    pub auto: Vec<String>,
    #[serde(default)]
    pub jobs: Vec<String>,
    #[serde(default)]
    pub add_jobs: Vec<String>,
    #[serde(default)]
    pub park: Vec<String>,
    #[serde(default)]
    pub unpark: Vec<String>,
    #[serde(default)]
    pub keep_widgets: bool,
    #[serde(default)]
    pub chunks: Vec<String>,
    #[serde(default)]
    pub cost_mb: u64,
    #[serde(default)]
    pub when: String,
    /// its services in a retail device's iOS (launchd's labels); empty: a retail device has no such switch
    #[serde(default)]
    pub retail: Vec<String>,
    /// what it is on a retail device, where that is something else
    #[serde(default)]
    pub retail_desc: Option<String>,
    /// what its services take on a retail device
    #[serde(default)]
    pub retail_mb: u64,
    /// only a retail device runs these
    #[serde(default)]
    pub retail_only: bool,
    /// x86Sim's own part in an app (host/<part>), built for real iOS too: off until asked for, on either kind
    #[serde(default)]
    pub retail_part: bool,
}

impl Feature {
    /// Whether that kind of device has this switch
    fn offered(&self, retail: bool) -> bool {
        if retail { !self.retail.is_empty() || self.retail_part } else { !self.retail_only }
    }

    /// All of iOS is on in a retail device until it is switched off, as on a real one
    fn on_by_default(&self, retail: bool) -> bool {
        if retail { !self.retail.is_empty() } else { self.default }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Defs {
    pub features: Vec<Feature>,
    pub presets: BTreeMap<String, BTreeMap<String, bool>>,
    /// what a kind of device ([`kind`]) never goes without, whatever is switched off: service -> why
    #[serde(default)]
    pub keep: BTreeMap<String, BTreeMap<String, String>>,
    /// services every app on a kind of device talks to without needing them (usage and power logs): asking for one starts
    /// no feature on auto
    #[serde(default)]
    pub unasked: BTreeMap<String, Vec<String>>,
}

impl Defs {
    /// The features that kind of device has
    pub fn of(&self, retail: bool) -> impl Iterator<Item = &Feature> {
        self.features.iter().filter(move |f| f.offered(retail))
    }

    /// Whether that kind of device needs `service` with every feature off
    pub fn keeps(&self, kind: &str, service: &str) -> bool {
        self.keep.get(kind).is_some_and(|k| k.contains_key(service))
    }
}

pub fn defs_path() -> PathBuf {
    crate::aot::repo_root().join("cli/libexec/arm64/features-def.json")
}

pub fn defs() -> &'static Defs {
    static D: std::sync::OnceLock<Defs> = std::sync::OnceLock::new();
    D.get_or_init(|| {
        std::fs::read(defs_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_else(|| serde_json::from_str(include_str!("../../../../cli/libexec/arm64/features-def.json")).expect("features-def.json"))
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    /// a retail device's: its own switches and defaults
    #[serde(skip)]
    pub retail: bool,
}

impl Profile {
    pub fn enabled(&self, id: &str) -> bool {
        self.features.get(id).copied().unwrap_or_else(|| defs().features.iter().find(|f| f.id == id).is_some_and(|f| f.on_by_default(self.retail)))
    }

    /// Neither switched on nor off, where that means "when an app needs it"
    pub fn auto(&self, f: &Feature, kind: &str) -> bool {
        !self.features.contains_key(&f.id) && f.auto.iter().any(|k| k == kind)
    }
}

/// The kind of a device for `auto` and `keep`: a simulator's platform (ios, tvos, watchos, xros), a retail iPhone's or
/// iPad's iphoneos; "" for the other retail devices, which have neither
pub fn kind(device: &Path) -> &'static str {
    if !crate::retail::is_retail(device) {
        crate::devctl::platform(device)
    } else if crate::retail::guest::phone(device) {
        "iphoneos"
    } else {
        ""
    }
}

pub fn profile_path(device: &Path) -> PathBuf {
    device.join("features.json")
}

pub fn load(device: &Path) -> Profile {
    let p: Profile = std::fs::read(profile_path(device)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Profile { retail: crate::retail::is_retail(device), ..p }
}

pub fn save(device: &Path, p: &Profile) -> Result<()> {
    crate::aot::write_json(&profile_path(device), p)
}

pub fn set(device: &Path, id: &str, on: bool) -> Result<Profile> {
    let mut p = load(device);
    let known: Vec<&str> = defs().of(p.retail).map(|f| f.id.as_str()).collect();
    if !known.contains(&id) {
        bail!("unknown feature {id} (known: {})", known.join(", "));
    }
    p.features.insert(id.to_string(), on);
    save(device, &p)?;
    Ok(p)
}

/// Takes a switch back: on again only when an app needs it, for the features with that (Feature::auto), else the default
pub fn unset(device: &Path, id: &str) -> Result<()> {
    check(&[id.to_string()])?;
    let mut p = load(device);
    p.features.remove(id);
    save(device, &p)
}

/// The features a device must have on (`pool take --needs`): each a known feature id
pub fn check(ids: &[String]) -> Result<()> {
    let d = defs();
    for id in ids {
        if !d.features.iter().any(|f| f.id == *id) {
            bail!("unknown feature {id} (known: {})", d.features.iter().map(|f| f.id.as_str()).collect::<Vec<_>>().join(", "));
        }
    }
    Ok(())
}

/// Whether every one of `ids` is on in the device's features
pub fn has(device: &Path, ids: &[String]) -> bool {
    let p = load(device);
    ids.iter().all(|id| p.enabled(id))
}

/// Turns `ids` on (the rest as they are); whether any was off. Applies at the next boot.
pub fn turn_on(device: &Path, ids: &[String]) -> Result<bool> {
    let mut p = load(device);
    let off: Vec<&String> = ids.iter().filter(|id| !p.enabled(id)).collect();
    if off.is_empty() {
        return Ok(false);
    }
    for id in off {
        p.features.insert(id.clone(), true);
    }
    save(device, &p)?;
    Ok(true)
}

pub fn apply_preset(device: &Path, name: &str) -> Result<Profile> {
    let d = defs();
    let Some(ps) = d.presets.get(name) else { bail!("unknown preset {name} (full, lean, minimal)") };
    let mut p = Profile { retail: load(device).retail, ..Default::default() };
    // (one that comes on by itself stays unset unless the set names it)
    let kind = kind(device);
    for f in d.of(p.retail).filter(|f| !f.auto.iter().any(|k| k == kind) || ps.contains_key(&f.id)) {
        p.features.insert(f.id.clone(), ps.get(&f.id).copied().unwrap_or(f.on_by_default(p.retail)));
    }
    save(device, &p)?;
    Ok(p)
}

/// Which preset the profile matches, if any.
pub fn preset_of(p: &Profile) -> Option<String> {
    let d = defs();
    d.presets.iter().find(|(_, ps)| d.of(p.retail).all(|f| p.enabled(&f.id) == ps.get(&f.id).copied().unwrap_or(f.on_by_default(p.retail)))).map(|(n, _)| n.clone())
}

/// The feature whose code a chunk belongs to (placed executables / extensions only; shared frameworks stay).
pub fn feature_of_chunk(name: &str) -> Option<String> {
    if name.starts_with("/System/Library/") || name.starts_with("/usr/lib/") {
        return None; // cache dylibs are shared
    }
    defs().features.iter().find(|f| f.chunks.iter().any(|c| name.contains(c.as_str()))).map(|f| f.id.clone())
}

/// `x86sim features list --json`, MCP features_list: a device's features
#[derive(Debug, Clone, Serialize, Default, schemars::JsonSchema)]
pub struct Features {
    pub schema: crate::json::Schema<1>,
    pub phone: String,
    /// the preset the features match (none: custom)
    pub preset: Option<String>,
    pub features: Vec<FeatureState>,
}

impl Features {
    pub fn of(inst: &crate::instance::Instance) -> Features {
        Features { phone: inst.name.clone(), preset: preset_of(&load(&inst.dir)), features: list(&inst.dir), ..Default::default() }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FeatureState {
    pub id: String,
    pub title: String,
    pub desc: String,
    pub tech: String,
    pub enabled: bool,
    /// not switched: it comes on when an app needs it
    pub auto: bool,
    /// it can be left to that (`features set ID auto`)
    pub can_auto: bool,
    pub default: bool,
    pub cost_mb: u64,
    pub when: String,
}

pub fn list(device: &Path) -> Vec<FeatureState> {
    let p = load(device);
    let (retail, kind) = (p.retail, kind(device));
    defs()
        .of(retail)
        .map(|f| FeatureState {
            enabled: p.enabled(&f.id),
            auto: p.auto(f, kind),
            can_auto: f.auto.iter().any(|k| k == kind),
            id: f.id.clone(),
            title: f.title.clone(),
            desc: f.retail_desc.clone().filter(|_| retail).unwrap_or_else(|| f.desc.clone()),
            tech: if retail { f.retail.iter().map(|l| l.trim_start_matches("com.apple.")).collect::<Vec<_>>().join(", ") } else { f.tech.clone() },
            default: f.on_by_default(retail),
            cost_mb: if retail { f.retail_mb } else { f.cost_mb },
            when: if retail { "boot".into() } else { f.when.clone() },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A retail device has the switches with services of its iOS, all on; a simulator none of the retail-only ones
    #[test]
    fn each_kind_of_device_has_its_own_switches() {
        let sim = crate::dev::testutil::tmp("features-sim");
        let retail = crate::dev::testutil::tmp("features-retail");
        std::fs::write(retail.join(crate::retail::MARKER), r#"{"firmware": "iPhone14-7_27.3.1_24C101"}"#).unwrap();
        let ids = |d: &Path| list(d).into_iter().map(|f| f.id).collect::<Vec<_>>();
        assert!(ids(&retail).contains(&"icloud".into()) && !ids(&retail).contains(&"location".into()));
        assert!(ids(&sim).contains(&"bluetooth".into()) && ids(&sim).contains(&"icloud".into()) && !ids(&sim).contains(&"news".into()));
        // (iOS's own parts are on, x86Sim's off until asked for)
        assert!(list(&retail).iter().all(|f| f.enabled == f.default && f.default != ["motion", "bgtask", "haptics", "nfc", "arkit", "camera", "bluetooth", "clock"].contains(&f.id.as_str())));
        assert!(set(&retail, "location", false).is_err() && set(&sim, "news", false).is_err());
        for (d, off) in [(&sim, "widgets"), (&retail, "icloud")] {
            assert_eq!(preset_of(&load(d)).as_deref(), Some("full"));
            apply_preset(d, "lean").unwrap();
            assert!(!load(d).enabled(off));
            assert_eq!(preset_of(&load(d)).as_deref(), Some("lean"));
        }
        for d in [sim, retail] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
