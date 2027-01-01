//! What a project's shape makes of the ninja file: synchronized folders, phase order, embedded products. The projects
//! are written here; no SDK, compiler or ninja runs.
use super::flags::tests::build;
use super::gen::Gen;
use super::project::{s, Workspace};
use super::{path, Build};
use std::collections::BTreeSet;

/// An app that embeds an extension. WIDGET: the extension's keys; MORE: more objects; EMBED: the embedded reference
fn pbxproj(widget: &str, settings: &str, embed: &str, more: &str) -> String {
    format!(
        r#"// !$*UTF8*$!
{{ archiveVersion = 1; objectVersion = 77; rootObject = P0; objects = {{
P0 = {{isa = PBXProject; mainGroup = G0; targets = (TA, TW, ); buildConfigurationList = L0; }};
G0 = {{isa = PBXGroup; children = (FA, FW, FR, FV, PA, PW, G1, ); sourceTree = "<group>"; }};
G1 = {{isa = PBXGroup; children = (S1, S2, ); name = "expo:targets"; path = targets; sourceTree = "<group>"; }};
FA = {{isa = PBXFileReference; path = "App/main.c"; sourceTree = "<group>"; }};
FW = {{isa = PBXFileReference; path = "Widget/widget.c"; sourceTree = "<group>"; }};
FR = {{isa = PBXFileReference; path = "Widget/data.json"; sourceTree = "<group>"; }};
FV = {{isa = PBXFileReference; path = "Vendor/Widget.appex"; sourceTree = "<group>"; }};
PA = {{isa = PBXFileReference; path = App.app; sourceTree = BUILT_PRODUCTS_DIR; }};
PW = {{isa = PBXFileReference; path = Widget.appex; sourceTree = BUILT_PRODUCTS_DIR; }};
BA = {{isa = PBXBuildFile; fileRef = FA; }}; BW = {{isa = PBXBuildFile; fileRef = FW; }}; BR = {{isa = PBXBuildFile; fileRef = FR; }}; BE = {{isa = PBXBuildFile; fileRef = {embed}; }};
TA = {{isa = PBXNativeTarget; name = App; productType = "com.apple.product-type.application"; productReference = PA; buildPhases = (A1, A2, A3, ); buildConfigurationList = L1; }};
A1 = {{isa = PBXSourcesBuildPhase; files = (BA, ); }}; A2 = {{isa = PBXFrameworksBuildPhase; files = (); }};
A3 = {{isa = PBXCopyFilesBuildPhase; dstPath = ""; dstSubfolderSpec = 13; files = (BE, ); }};
TW = {{isa = PBXNativeTarget; name = Widget; productType = "com.apple.product-type.app-extension"; productReference = PW; buildConfigurationList = L2; {widget} }};
W1 = {{isa = PBXFrameworksBuildPhase; files = (); }}; W2 = {{isa = PBXSourcesBuildPhase; files = (BW, ); }}; W3 = {{isa = PBXResourcesBuildPhase; files = (BR, ); }};
L0 = {{isa = XCConfigurationList; buildConfigurations = (C0, ); }}; L1 = {{isa = XCConfigurationList; buildConfigurations = (C1, ); }}; L2 = {{isa = XCConfigurationList; buildConfigurations = (C2, ); }};
C0 = {{isa = XCBuildConfiguration; name = Debug; buildSettings = {{}}; }}; C1 = {{isa = XCBuildConfiguration; name = Debug; buildSettings = {{}}; }};
C2 = {{isa = XCBuildConfiguration; name = Debug; buildSettings = {{{settings}}}; }};
{more}
}}; }}"#
    )
}

struct Made {
    dir: crate::dev::TempDir,
    b: Build,
    g: Gen,
    lines: Vec<String>,
}

fn make(name: &str, project: &str, files: &[&str]) -> Made {
    let dir = crate::dev::tempdir(&std::env::temp_dir(), &format!("x86sim-xcbuild-{name}")).unwrap();
    let root = dir.0.to_string_lossy().into_owned();
    for f in ["App/main.c", "Widget/widget.c", "Widget/data.json"].iter().chain(files) {
        let p = dir.0.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }
    let proj = path::join(&root, "App.xcodeproj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(path::join(&proj, "project.pbxproj"), project).unwrap();
    let mut b = build();
    b.dd = path::join(&root, "dd");
    b.ws = Workspace::open(None, Some(&proj)).unwrap();
    for (k, v) in [("SYMROOT", "Build/Products"), ("OBJROOT", "Build/Intermediates.noindex")] {
        b.overrides.insert(k.into(), path::join(&b.dd, v));
    }
    b.resolve();
    let mut g = Gen::new(&b).unwrap();
    let app = b.ws.find("App").unwrap();
    let order = b.closure(app);
    let nf = g.write(&mut b, &order).unwrap();
    let lines = std::fs::read_to_string(nf).unwrap().lines().map(String::from).collect();
    Made { dir, b, g, lines }
}

impl Made {
    /// The build line that makes a file whose path ends in OUT: its (explicit, implicit, order-only) inputs
    fn rule(&self, out: &str) -> [Vec<String>; 3] {
        let hits: Vec<&String> = self.lines.iter().filter(|l| l.strip_prefix("build ").and_then(|l| l.split_once(": ")).is_some_and(|(o, _)| o.ends_with(out))).collect();
        assert_eq!(hits.len(), 1, "one rule for {out}: {hits:?}");
        let rest = hits[0].split_once(": ").unwrap().1;
        let (rest, order) = rest.split_once(" || ").unwrap_or((rest, ""));
        let (explicit, implicit) = rest.split_once(" | ").unwrap_or((rest, ""));
        [explicit, implicit, order].map(|x| x.split_whitespace().map(String::from).collect())
    }
    fn step(&self, out: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(&self.rule(out)[0][1]).unwrap()).unwrap()
    }
    fn done(&self, target: &str) -> String {
        self.g.done[&self.b.ws.find(target).unwrap()].clone()
    }
    /// The target's files in its phase of the kind, by path in the project
    fn files(&self, target: &str, isa: &str) -> BTreeSet<String> {
        let t = self.b.ws.find(target).unwrap();
        let ph = self.b.ws.phases(t).into_iter().find(|p| s(p, "isa") == isa).unwrap();
        self.b.phase_files(t, ph).into_iter().map(|f| path::relpath(&f.0, &self.dir.0.to_string_lossy())).collect()
    }
}

const WIDGET: &str = "Build/Products/Debug-iphonesimulator/Widget.appex";

/// @bacons/apple-targets lists an extension's Frameworks phase before its Sources phase: it is linked after them
#[test]
fn frameworks_phase_first() {
    let m = make("order", &pbxproj("buildPhases = (W1, W2, W3, );", "", "PW", ""), &[]);
    let [objs, _, order] = m.rule(&format!("{WIDGET}/Widget"));
    assert!(objs.iter().any(|o| o.ends_with("/widget.o")), "{objs:?}");
    assert!(order.iter().any(|o| o.contains("/sources-")), "{order:?}");
}

/// The app copies the extension once it is done and again when it changes: when only its executable did too
#[test]
fn embedded_extension() {
    let m = make("embed", &pbxproj("buildPhases = (W2, W1, W3, );", "", "PW", ""), &[]);
    let [_, implicit, order] = m.rule("App.build/xcbuild/copy-3.stamp");
    assert_eq!(implicit, [m.done("Widget")]);
    assert!(!order.iter().any(|o| o.ends_with(".appex")), "a folder no rule makes: {order:?}");
    let [_, implicit, order] = m.rule("Widget.build/xcbuild/done.stamp");
    assert!(implicit.iter().any(|i| i.ends_with("Widget.appex/Widget")) && implicit.iter().any(|i| i.ends_with("/Info.plist")) && order.is_empty(), "{implicit:?} {order:?}");

    // built somewhere else: copied from there
    let m = make("elsewhere", &pbxproj("buildPhases = (W2, W1, );", "CONFIGURATION_BUILD_DIR = \"$(BUILD_DIR)/Elsewhere\";", "PW", ""), &[]);
    let copy = &m.step("App.build/xcbuild/copy-3.stamp")["copies"][0];
    assert!(copy[0].as_str().unwrap().ends_with("/Elsewhere/Widget.appex") && copy[1].as_str().unwrap().ends_with("/App.app/PlugIns/Widget.appex"), "{copy}");

    // a vendored file with the product's name is that file
    let m = make("vendored", &pbxproj("buildPhases = (W2, W1, );", "", "FV", ""), &[]);
    assert!(m.step("App.build/xcbuild/copy-3.stamp")["copies"][0][0].as_str().unwrap().ends_with("/Vendor/Widget.appex"));
    assert!(m.rule("App.build/xcbuild/copy-3.stamp")[1].is_empty());
}

/// An Expo widget: no phases, all its files in a synchronized folder
#[test]
fn synchronized_folder() {
    let more = r#"S1 = {isa = PBXFileSystemSynchronizedRootGroup; path = widget; exceptions = (E1, E2, ); explicitFolders = (Payload, ); explicitFileTypes = {Bridge.cpp = sourcecode.cpp.objcpp; }; sourceTree = "<group>"; };
S2 = {isa = PBXFileSystemSynchronizedRootGroup; path = shared; exceptions = (E3, ); sourceTree = "<group>"; };
E1 = {isa = PBXFileSystemSynchronizedBuildFileExceptionSet; target = TW; membershipExceptions = ("expo-target.config.js", "Preview Content", ); additionalCompilerFlagsByRelativePath = {Plain.c = "-DPLAIN"; }; };
E2 = {isa = PBXFileSystemSynchronizedBuildFileExceptionSet; target = TA; membershipExceptions = (Sub/Both.swift, ); };
E3 = {isa = PBXFileSystemSynchronizedBuildFileExceptionSet; target = TW; membershipExceptions = (Shared.swift, ); };"#;
    let settings = "INFOPLIST_FILE = targets/widget/Info.plist; CODE_SIGN_ENTITLEMENTS = targets/widget/Widget.entitlements; SWIFT_OBJC_INTERFACE_HEADER_NAME = \"Widget-Swift.h\";";
    let files = [
        "Widget.swift", "Sub/Both.swift", "Bridge.cpp", "Plain.c", "Plain.h", "Info.plist", "Widget.entitlements", "Base.xcconfig", "README.md", "X.modulemap", "Makefile", "expo-target.config.js", "Preview Content/P.swift", "Assets.xcassets/a.imageset/a.swift",
        "App.icon/icon.json", "en.lproj/Localizable.strings", "Payload/sub/more.json", "data.json", ".hidden",
    ]
    .map(|f| format!("targets/widget/{f}"));
    let files: Vec<&str> = files.iter().map(String::as_str).chain(["targets/shared/Shared.swift", "targets/shared/Other.swift"]).collect();
    let m = make("synced", &pbxproj("buildPhases = (); fileSystemSynchronizedGroups = (S1, );", settings, "PW", more), &files);
    let set = |v: &[&str]| v.iter().map(|x| format!("targets/{x}")).collect::<BTreeSet<_>>();
    // the target's own exceptions take files out; one on another's folder adds the files it names
    assert_eq!(m.files("Widget", "PBXSourcesBuildPhase"), set(&["widget/Widget.swift", "widget/Sub/Both.swift", "widget/Bridge.cpp", "widget/Plain.c", "widget/Plain.h", "shared/Shared.swift"]));
    assert_eq!(m.files("Widget", "PBXResourcesBuildPhase"), set(&["widget/Base.xcconfig", "widget/README.md", "widget/Assets.xcassets", "widget/App.icon", "widget/en.lproj/Localizable.strings", "widget/Payload", "widget/data.json"]));
    assert_eq!(m.files("App", "PBXSourcesBuildPhase"), ["App/main.c", "targets/widget/Sub/Both.swift"].map(String::from).into_iter().collect());
    // the types and flags the project gives reach clang
    let swift = m.step("Widget.build/DerivedSources/Widget-Swift.h")["files"].to_string();
    assert!(["Widget.swift", "Shared.swift"].iter().all(|f| swift.contains(f)), "{swift}");
    let flags = |obj: &str| m.lines[m.lines.iter().position(|l| l.starts_with("build ") && l.contains(&format!("/{obj}: cc "))).unwrap() + 3].clone();
    assert!(flags("Bridge.o").contains("objective-c++") && flags("Plain.o").contains("-DPLAIN"), "{}", flags("Plain.o"));
    let res = m.step("Widget.build/xcbuild/resources-3.stamp")["files"].to_string();
    assert!(res.contains(r#"Localizable.strings","","en"]"#), "{res}");
}
