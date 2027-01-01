//! The services of iOS a retail device goes without: its switched-off features (crate::features, `retail` in
//! features-def.json) as launchd's own list of disabled services, which launchd reads when it starts. fwprep's list
//! (what no retail device can use: tools/fwprep/launchd.go) and what was switched off inside the device stay as they
//! are: what this adds is noted in `<device>/services-off.json`, and only that is taken back.
//! A feature on auto starts off too, until an app asks for one of its services: libsimshim in that app then has host/later
//! enable and load them (host/simshim/compat/simshim_later.c), by the list this writes ([`DEMAND`]).
use crate::features::{self, Feature, Profile};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const LIST: &str = "private/var/db/com.apple.xpc.launchd/disabled.plist";
const NOTE: &str = "services-off.json";

/// The list of services on demand, in the device: crate::later's "S <service> <feature>" and "J <feature> <label>" lines
const DEMAND: &str = "private/var/x86sim/later";

/// The services no switched-on feature needs, of those that are off. `on`: whether it is there from the boot
fn off(kind: &str, on: impl Fn(&Feature) -> bool) -> BTreeSet<&'static str> {
    let of = |want: bool| features::defs().of(true).filter(|f| on(f) == want).flat_map(|f| f.retail.iter().map(String::as_str)).collect::<BTreeSet<_>>();
    let keep = of(true);
    of(false).into_iter().filter(|l| !keep.contains(l) && !features::defs().keeps(kind, l)).collect()
}

/// Writes that list: of the features on auto, the jobs of `off` that the firmware has and nothing else had switched off
fn demand(root: &Path, kind: &str, auto: &[&Feature], off: &BTreeSet<&str>) -> Result<()> {
    let unasked = features::defs().unasked.get(kind);
    let dir = root.join(DEMAND);
    let _ = std::fs::remove_dir_all(&dir);
    let mut list = String::from("\n");
    for f in auto {
        for l in f.retail.iter().filter(|l| off.contains(l.as_str())) {
            let Some(job) = crate::mksimdevice::read_dict(&root.join(format!("System/Library/LaunchDaemons/{l}.plist"))) else { continue };
            list += &format!("J {} {l}\n", f.id);
            if unasked.is_some_and(|u| u.contains(l)) {
                continue;
            }
            for s in job.get("MachServices").and_then(|m| m.as_dictionary()).into_iter().flat_map(|m| m.keys()) {
                list += &format!("S {s} {}\n", f.id);
            }
        }
    }
    if list.len() > 1 {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("services"), list)?;
    }
    Ok(())
}

/// The features that wait for an app; none without host/later in the device
fn autos(root: &Path, p: &Profile, kind: &str, paired: bool) -> Vec<&'static Feature> {
    let there = root.join(super::guest::LATER.trim_start_matches('/')).is_file();
    features::defs().of(true).filter(|f| there && p.auto(f, kind) && !(paired && ["sharing", "messages"].contains(&f.id.as_str()))).collect()
}

/// Writes launchd's list in the device's root (mounted); how many services are off by it. After `fwprep job`, which at
/// every boot puts services back on that iDroid's device runs. As fwprep, with mode 0644 whatever the umask: launchd starts
/// an empty list instead of one its group may write to
/// `paired`: with a watch, whose messages come without an app asking
pub fn apply(root: &Path, device: &Path, paired: bool) -> Result<usize> {
    let (list, note) = (root.join(LIST), device.join(NOTE));
    let (p, kind) = (features::load(device), features::kind(device));
    let auto = autos(root, &p, kind, paired);
    let off = off(kind, |f| p.enabled(&f.id) && !auto.iter().any(|a| a.id == f.id));
    let ours: BTreeSet<String> = std::fs::read(&note).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if off.is_empty() && ours.is_empty() {
        return Ok(0);
    }
    let was: plist::Dictionary = if list.exists() { plist::from_file(&list).with_context(|| list.display().to_string())? } else { Default::default() };
    let mut now = was.clone();
    now.retain(|k, _| !ours.contains(k));
    let add: BTreeSet<&str> = off.iter().copied().filter(|l| now.get(l).and_then(|v| v.as_boolean()) != Some(true)).collect();
    for l in &add {
        now.insert(l.to_string(), true.into());
    }
    // both old and new until the list is written: a service is never left off by a boot that ended here
    crate::aot::write_json(&note, &ours.iter().map(String::as_str).chain(add.iter().copied()).collect::<BTreeSet<_>>())?;
    if now != was {
        std::fs::create_dir_all(list.parent().context("no folder")?)?;
        let new = list.with_extension("plist.new");
        plist::to_file_xml(&new, &now)?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&new, &list)?;
    }
    crate::aot::write_json(&note, &add)?;
    demand(root, kind, &auto, &add)?;
    Ok(off.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On auto a feature's services are off and listed for the app that asks, but for what a phone keeps, what fwprep
    /// had off already and what apps talk to anyway; switched on, or without host/later, they are there from the boot
    #[test]
    fn services_on_demand() {
        let dev = crate::dev::testutil::tmp("retail-demand");
        std::fs::write(dev.join(crate::retail::MARKER), r#"{"firmware": "iPhone14-7_27.3.1_24C101"}"#).unwrap();
        let (list, jobs) = (dev.join(LIST), dev.join("System/Library/LaunchDaemons"));
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&jobs).unwrap();
        for l in ["com.apple.homed", "com.apple.homeeventsd", "com.apple.apsd", "com.apple.analyticsd", "com.apple.devicecheckd"] {
            plist::to_file_xml(jobs.join(format!("{l}.plist")), &serde_json::json!({"Label": l, "MachServices": {format!("{l}.xpc"): true}})).unwrap();
        }
        plist::to_file_xml(&list, &serde_json::json!({"com.apple.homeeventsd": true})).unwrap();
        let off = |l: &str| plist::from_file::<_, plist::Dictionary>(&list).unwrap().get(l).and_then(|v| v.as_boolean()) == Some(true);
        let text = || std::fs::read_to_string(dev.join(DEMAND).join("services")).unwrap_or_default();
        assert_eq!((apply(&dev, &dev, false).unwrap(), text().as_str()), (0, ""), "without host/later");
        let later = dev.join(crate::retail::guest::LATER.trim_start_matches('/'));
        std::fs::create_dir_all(later.parent().unwrap()).unwrap();
        std::fs::write(later, "").unwrap();
        apply(&dev, &dev, false).unwrap();
        assert!(off("com.apple.homed") && !off("com.apple.apsd"));
        let t = text();
        assert!(t.contains("\nJ homekit com.apple.homed\nS com.apple.homed.xpc homekit\n") && !t.contains("homeeventsd") && !t.contains("apsd"), "{t}");
        assert!(t.contains("\nJ telemetry com.apple.analyticsd\n") && !t.contains("S com.apple.analyticsd") && t.contains("S com.apple.devicecheckd.xpc telemetry"), "{t}");
        features::set(&dev, "homekit", true).unwrap();
        apply(&dev, &dev, true).unwrap();
        assert!(!off("com.apple.homed") && off("com.apple.homeeventsd") && !text().contains("homed"));
        std::fs::remove_dir_all(dev).unwrap();
    }

    /// Switched off, launchd's list has a feature's services, except those a feature that is on also needs; switched
    /// on again it is what it was, with what others put into it
    #[test]
    fn the_list_takes_back_only_what_it_added() {
        let dev = crate::dev::testutil::tmp("retail-services");
        std::fs::write(dev.join(crate::retail::MARKER), r#"{"firmware": "iPhone14-7_27.3.1_24C101"}"#).unwrap();
        let list = dev.join(LIST);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        let read = || plist::from_file::<_, plist::Dictionary>(&list).unwrap();
        let disabled = |l: &str| read().get(l).and_then(|v| v.as_boolean());
        let mut first = plist::Dictionary::new();
        // fwprep's; one of homekit's that is off already; one a user switched on by hand
        for (l, off) in [("com.apple.CommCenter", true), ("com.apple.homed", true), ("com.apple.homeeventsd", false)] {
            first.insert(l.into(), off.into());
        }
        plist::to_file_xml(&list, &first).unwrap();
        assert_eq!(apply(&dev, &dev, false).unwrap(), 0);
        features::set(&dev, "homekit", false).unwrap();
        features::set(&dev, "widgets", false).unwrap();
        apply(&dev, &dev, false).unwrap();
        assert_eq!(disabled("com.apple.chronod"), Some(true));
        assert_eq!(disabled("com.apple.homeeventsd"), Some(true));
        assert_eq!(disabled("com.apple.linkd"), None, "Siri needs it too");
        features::set(&dev, "homekit", true).unwrap();
        features::set(&dev, "widgets", true).unwrap();
        apply(&dev, &dev, false).unwrap();
        assert_eq!(disabled("com.apple.homed"), Some(true));
        assert_eq!(disabled("com.apple.chronod"), None);
        assert_ne!(disabled("com.apple.homeeventsd"), Some(true));
        std::fs::remove_dir_all(dev).unwrap();
    }
}
