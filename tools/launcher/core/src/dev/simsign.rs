//! Simulator builds signed as Xcode 27 signs them: ad hoc, each app and extension with Xcode's "simulated"
//! entitlements: the project's entitlements file with $(AppIdentifierPrefix) / $(TeamIdentifierPrefix) /
//! $(PRODUCT_BUNDLE_IDENTIFIER) filled in, and application-identifier = <team>.<bundle id> (all a project without an
//! entitlements file gets). Xcode links them into __TEXT,__entitlements; here they are in the signature, which the
//! simulator reads when that section is missing (a binary that has the section, Swift Build's, keeps it and is signed
//! without).
use anyhow::{Context, Result};
use plist::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The team prefix of a build with no DEVELOPMENT_TEAM
pub const NO_TEAM: &str = "SIMULATOR";

/// V with F applied to every string in it
pub fn map_strings(v: &Value, f: &dyn Fn(&str) -> String) -> Value {
    match v {
        Value::String(s) => Value::String(f(s)),
        Value::Array(a) => Value::Array(a.iter().map(|x| map_strings(x, f)).collect()),
        Value::Dictionary(d) => Value::Dictionary(d.iter().map(|(k, x)| (k.clone(), map_strings(x, f))).collect()),
        v => v.clone(),
    }
}

/// $(VAR) / ${VAR} of VARS filled in every string of V
fn resolve(v: &Value, vars: &[(&str, &str)]) -> Value {
    map_strings(v, &|s| vars.iter().fold(s.to_string(), |s, (k, x)| s.replace(&format!("$({k})"), x).replace(&format!("${{{k}}}"), x)))
}

/// A bundle's simulated entitlements: PROJECT's (an entitlements plist) resolved, and its application-identifier
pub fn entitlements(project: Option<&Path>, bundle_id: &str, team: Option<&str>) -> Result<plist::Dictionary> {
    let team = team.filter(|t| !t.is_empty()).unwrap_or(NO_TEAM);
    let prefix = format!("{team}.");
    let mut d = match project {
        Some(p) => plist::from_file::<_, plist::Dictionary>(p).with_context(|| format!("entitlements {}", p.display()))?,
        None => plist::Dictionary::new(),
    };
    let vars = [("AppIdentifierPrefix", prefix.as_str()), ("TeamIdentifierPrefix", prefix.as_str()), ("PRODUCT_BUNDLE_IDENTIFIER", bundle_id), ("DEVELOPMENT_TEAM", team)];
    d = resolve(&Value::Dictionary(d), &vars).into_dictionary().unwrap_or_default();
    d.insert("application-identifier".into(), format!("{prefix}{bundle_id}").into());
    Ok(d)
}

/// The app and its extensions
fn bundles(app: &Path) -> Vec<PathBuf> {
    let mut v = vec![app.to_path_buf()];
    let mut ext: Vec<PathBuf> = std::fs::read_dir(app.join("PlugIns")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "appex")).collect();
    ext.sort();
    v.extend(ext);
    v
}

/// The arm64 Mach-O at P has a __TEXT,__entitlements section
pub fn has_entitlements_section(p: &Path) -> bool {
    let Ok(b) = std::fs::read(p) else { return false };
    crate::macho::arm64_slice(&b).and_then(|(o, n)| crate::macho::Header::parse(&b[o..o + n])).is_some_and(|h| h.sections.iter().any(|s| s.segname == "__TEXT" && s.name == "__entitlements"))
}

/// Signs APP ad hoc (nested code inside out) with each bundle's simulated entitlements. PROJECT: the entitlements file
/// of the app ("") and of each extension (by executable name); TEAM: DEVELOPMENT_TEAM
pub fn sign(app: &Path, project: &HashMap<String, PathBuf>, team: Option<&str>) -> Result<()> {
    let tmp = std::env::temp_dir().join(format!("x86sim-simsign.{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let r = (|| {
        let mut ents = vec![];
        for (i, b) in bundles(app).into_iter().enumerate() {
            let info: plist::Dictionary = plist::from_file(b.join("Info.plist")).with_context(|| format!("{}/Info.plist", b.display()))?;
            let s = |k: &str| info.get(k).and_then(Value::as_string).unwrap_or_default().to_string();
            let (exe, id) = (s("CFBundleExecutable"), s("CFBundleIdentifier"));
            let bin = b.join(&exe);
            if exe.is_empty() || id.is_empty() || has_entitlements_section(&bin) {
                continue;
            }
            let key = if i == 0 { "" } else { exe.as_str() };
            let d = entitlements(project.get(key).map(PathBuf::as_path), &id, team)?;
            let f = tmp.join(format!("{i}.xcent"));
            plist::to_file_xml(&f, &d)?;
            ents.push((bin.strip_prefix(app)?.to_string_lossy().into_owned(), f));
        }
        crate::devapp::sign(app, &ents).with_context(|| format!("signing {}", app.display()))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// Signs the executables of a device build's app and extensions ad hoc with their entitlements (PROJECT as in `sign`),
/// as Xcode does with no identity: what signs the app for real and installs it (xtool) reads there which capabilities
/// and app groups to register. Only the executables: that signer seals the bundles. One without entitlements is signed
/// too, with none, so it doesn't keep those an earlier build left in it.
pub fn sign_device(app: &Path, project: &HashMap<String, PathBuf>) -> Result<()> {
    let rc = match crate::dev::ship::sign::rcodesign() {
        Ok(rc) => rc,
        Err(e) => {
            if !project.is_empty() {
                eprintln!("xcbuild: warning: the app carries no entitlements, so an installer cannot register its capabilities: {e:#}");
            }
            return Ok(());
        }
    };
    let none = crate::dev::tempdir(&std::env::temp_dir(), "x86sim-sign")?;
    let empty = none.0.join("none.xcent");
    plist::to_file_xml(&empty, &plist::Dictionary::new())?;
    for (i, b) in bundles(app).into_iter().enumerate() {
        let info: plist::Dictionary = plist::from_file(b.join("Info.plist")).with_context(|| format!("{}/Info.plist", b.display()))?;
        let Some(exe) = info.get("CFBundleExecutable").and_then(Value::as_string).filter(|e| b.join(e).is_file()) else { continue };
        let ents = project.get(if i == 0 { "" } else { exe }).unwrap_or(&empty);
        let o = std::process::Command::new(&rc).args(["sign", "--entitlements-xml-file"]).arg(ents).arg(b.join(exe)).output().context("running rcodesign")?;
        anyhow::ensure!(o.status.success(), "rcodesign sign {exe}: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a device build's executables carry their entitlements, and lose them when the project drops them
    #[test]
    fn device_entitlements() {
        let Some(rc) = crate::dev::which("rcodesign") else { return eprintln!("skipped: no rcodesign") };
        let t = crate::dev::tempdir(&std::env::temp_dir(), "x86sim-sign-device").unwrap();
        let app = t.0.join("Demo.app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/arm64/bench.sim"), app.join("Demo")).unwrap();
        plist::to_file_xml(app.join("Info.plist"), &plist::Dictionary::from_iter([("CFBundleExecutable", "Demo")])).unwrap();
        let ents = t.0.join("Demo.xcent");
        plist::to_file_xml(&ents, &plist::Dictionary::from_iter([("com.apple.security.application-groups", Value::Array(vec!["group.demo".into()]))])).unwrap();
        let has = || String::from_utf8_lossy(&std::process::Command::new(&rc).arg("print-signature-info").arg(app.join("Demo")).output().unwrap().stdout).contains("group.demo");
        sign_device(&app, &[(String::new(), ents)].into_iter().collect()).unwrap();
        assert!(has());
        sign_device(&app, &HashMap::new()).unwrap();
        assert!(!has());
    }

    #[test]
    fn simulated_entitlements() {
        // no entitlements file: application-identifier only, as Xcode 27.2
        let d = entitlements(None, "com.x.App", None).unwrap();
        assert_eq!(plist::Value::Dictionary(d), plist::Value::Dictionary([("application-identifier".to_string(), Value::from("SIMULATOR.com.x.App"))].into_iter().collect()));
        // the project's, placeholders filled with the team
        let t = std::env::temp_dir().join(format!("x86sim-simsign-test-{}.entitlements", std::process::id()));
        let mut p = plist::Dictionary::new();
        p.insert("keychain-access-groups".into(), Value::Array(vec!["$(AppIdentifierPrefix)com.x.shared".into(), "$(AppIdentifierPrefix)$(PRODUCT_BUNDLE_IDENTIFIER)".into()]));
        p.insert("com.apple.security.application-groups".into(), Value::Array(vec!["group.x".into()]));
        plist::to_file_xml(&t, &p).unwrap();
        let d = entitlements(Some(&t), "com.x.App", Some("ABCDE12345")).unwrap();
        std::fs::remove_file(&t).unwrap();
        assert_eq!(d["application-identifier"].as_string(), Some("ABCDE12345.com.x.App"));
        assert_eq!(d["keychain-access-groups"], Value::Array(vec!["ABCDE12345.com.x.shared".into(), "ABCDE12345.com.x.App".into()]));
        assert_eq!(d["com.apple.security.application-groups"], Value::Array(vec!["group.x".into()]));
    }

    /// an app with an extension, signed: each binary's signature has its own application-identifier
    #[test]
    fn signed_with_entitlements() {
        let Some(rc) = crate::dev::which("rcodesign") else { return eprintln!("skipped: no rcodesign") };
        let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/arm64/bench.sim");
        let t = std::env::temp_dir().join(format!("x86sim-simsign-app-{}", std::process::id()));
        let app = t.join("Demo.app");
        for (dir, name, id) in [(app.clone(), "Demo", "com.x.Demo"), (app.join("PlugIns/W.appex"), "W", "com.x.Demo.W")] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::copy(&exe, dir.join(name)).unwrap();
            let info: plist::Dictionary = [("CFBundleExecutable", name), ("CFBundleIdentifier", id)].into_iter().map(|(k, v)| (k.to_string(), Value::from(v))).collect();
            plist::to_file_xml(dir.join("Info.plist"), &info).unwrap();
        }
        sign(&app, &HashMap::new(), Some("ABCDE12345")).unwrap();
        for (bin, id) in [("Demo", "ABCDE12345.com.x.Demo"), ("PlugIns/W.appex/W", "ABCDE12345.com.x.Demo.W")] {
            let o = std::process::Command::new(&rc).arg("print-signature-info").arg(app.join(bin)).output().unwrap();
            assert!(String::from_utf8_lossy(&o.stdout).contains(&format!("<string>{id}</string>")), "{bin}");
        }
        assert!(app.join("_CodeSignature/CodeResources").is_file());
        std::fs::remove_dir_all(&t).unwrap();
    }
}
