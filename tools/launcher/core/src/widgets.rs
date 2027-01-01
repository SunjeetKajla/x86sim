//! Widgets on demand: with the "widgets" feature left on auto (neither switched on nor off), WidgetKit's service (chronod)
//! is on a simulator iPhone or iPad only while something needs it: an installed app with a WidgetKit extension (widgets,
//! Live Activities, controls) or a widget on the Home Screen. A boot looks for both (crate::boot::jobs); a running phone
//! gets the service with the install of its first such app, without a restart. Idle, jetsam ends it as any other service.
use crate::features::Feature;
use crate::simctl::Dev;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use tracing::info;

/// A program's own park list that has no program in it (X86SIM_A64_SLIM_PARK in the device's translator settings)
const UNPARKED: &str = "none";

/// Where a boot leaves the job files of a feature nothing needed yet: launchd loads all of LaunchDaemons
pub fn later_dir(dev: &Path) -> PathBuf {
    dev.join("LaunchDaemons-later")
}

/// Whether an installed app or the Home Screen has widgets
pub fn needed(dev: &Path) -> bool {
    let apps = std::fs::read_dir(dev.join("data/Containers/Bundle/Application")).into_iter().flatten().flatten();
    apps.filter_map(|c| std::fs::read_dir(c.path()).ok()).flatten().flatten().any(|a| a.path().extension().is_some_and(|e| e == "app") && !crate::apps::widget_extensions(&a.path()).is_empty())
        || crate::boot::prep::has_widgets(&dev.join("data/Library/SpringBoard"))
}

/// The programs of a park list that the feature unparks
fn parked<'a>(list: &'a str, f: &Feature) -> Vec<&'a str> {
    list.split(',').filter(|p| f.unpark.iter().any(|u| p.contains(u.as_str()))).collect()
}

/// A boot parks the renderers again where no widget is needed: takes back what [`start`] wrote
pub fn forget(dev: &Path) -> Result<()> {
    for p in crate::jitconf::load(dev).iter().filter(|s| s.key == "SLIM_PARK" && s.value == UNPARKED) {
        crate::jitconf::unset(dev, Some(&p.program), &["SLIM_PARK".into()], false)?;
    }
    Ok(())
}

/// Gives a running phone the widget service its boot left out; false: it has it already.
/// The renderers start unparked from now on (the device's translator settings, which every program reads at its start),
/// and those already parked are ended: SpringBoard starts them again.
pub fn start(dev: &Path) -> Result<bool> {
    let d = Dev::new(dev);
    let f = crate::features::defs().features.iter().find(|f| f.id == "widgets").context("no widgets feature")?;
    let file = |j: &String| format!("{j}.plist");
    if f.add_jobs.iter().all(|j| dev.join("LaunchDaemons").join(file(j)).is_file()) {
        return Ok(false);
    }
    let jobs: Vec<PathBuf> = f.add_jobs.iter().map(|j| later_dir(dev).join(file(j))).filter(|p| p.is_file()).collect();
    anyhow::ensure!(!jobs.is_empty(), "it was started by an older x86Sim");
    let launchctl = |args: &[&str]| -> Result<()> {
        let (mut out, args) = (String::new(), args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let st = crate::simctl::spawn(&d, "launchctl", &args, &Default::default(), 30.0, &mut |_| {}, &mut |e| out += e)?;
        anyhow::ensure!(st == Some(0), "launchctl {}: {}", args.join(" "), out.trim());
        Ok(())
    };
    let list = d.sim_env("X86SIM_A64_SLIM_PARK").unwrap_or_default();
    let renderers = parked(&list, f);
    for p in &renderers {
        crate::jitconf::set(dev, Some(p), &[format!("SLIM_PARK={UNPARKED}")])?;
    }
    for p in jobs {
        let loaded = dev.join("LaunchDaemons").join(p.file_name().unwrap_or_default());
        std::fs::rename(&p, &loaded)?;
        if let Err(e) = launchctl(&["load", &loaded.display().to_string()]) {
            let _ = std::fs::rename(&loaded, &p);
            return Err(e);
        }
    }
    for p in crate::procs::list(&crate::instance::load(dev), None, None)?.iter().filter(|p| renderers.contains(&p.name.as_str())) {
        // SAFETY: kill(2) has no memory preconditions
        unsafe { libc::kill(p.host_pid as i32, libc::SIGKILL) };
    }
    info!("widgets: their service started, an app that has some was installed");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needed_by_an_app_or_a_placed_widget() {
        let dev = crate::dev::testutil::tmp("widgets-needed");
        let ext = dev.join("data/Containers/Bundle/Application/1/A.app/PlugIns/W.appex");
        let sb = dev.join("data/Library/SpringBoard");
        for d in [&ext, &sb] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert!(!needed(&dev));
        let info = |point: &str| plist::to_file_xml(ext.join("Info.plist"), &serde_json::json!({"NSExtension": {"NSExtensionPointIdentifier": point}})).unwrap();
        info("com.apple.usernotifications.service");
        assert!(!needed(&dev));
        info("com.apple.widgetkit-extension");
        assert!(needed(&dev));
        std::fs::remove_dir_all(dev.join("data/Containers")).unwrap();
        plist::to_file_xml(sb.join("IconState.plist"), &serde_json::json!({"iconLists": [["com.apple.news", {"elementType": "widget", "widgetIdentifier": "W"}]]})).unwrap();
        assert!(needed(&dev));
        std::fs::remove_dir_all(dev).unwrap();
    }

    #[test]
    fn only_the_widget_renderers_are_unparked() {
        let f = crate::features::defs().features.iter().find(|f| f.id == "widgets").unwrap();
        assert_eq!(parked("WidgetRenderer_Default,Spotlight.app,,WidgetRenderer_StandBy", f), ["WidgetRenderer_Default", "WidgetRenderer_StandBy"]);
        let dev = crate::dev::testutil::tmp("widgets-unpark");
        for (p, v) in [("WidgetRenderer_Default", UNPARKED), ("Spotlight", "Spotlight")] {
            crate::jitconf::set(&dev, Some(p), &[format!("SLIM_PARK={v}")]).unwrap();
        }
        forget(&dev).unwrap();
        assert_eq!(crate::jitconf::load(&dev).iter().map(|s| s.program.as_str()).collect::<Vec<_>>(), ["Spotlight"]);
        std::fs::remove_dir_all(dev).unwrap();
    }
}
