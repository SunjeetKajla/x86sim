//! Xcode 16's synchronized folders (PBXFileSystemSynchronizedRootGroup): a folder whose files belong to the targets that
//! list it in fileSystemSynchronizedGroups, each file in the phase its type goes to. A target's exception set
//! (PBXFileSystemSynchronizedBuildFileExceptionSet) takes files of its own folders out, and adds files of a folder
//! another target holds. Expo widgets made with @bacons/apple-targets have all their files this way.
use super::project::{ids, s, Workspace};
use super::HEADER_EXTS;
use crate::dev::pypath as path;
use plist::{Dictionary, Value};
use std::collections::BTreeSet;
use std::path::Path;

/// Folders that are one item, not walked
const PACKAGES: &[&str] = &[
    ".xcassets", ".icon", ".xcdatamodeld", ".xcdatamodel", ".xcmappingmodel", ".bundle", ".framework", ".xcframework", ".scnassets", ".mlpackage", ".mlmodelc",
    ".docc", ".playground", ".app", ".appex", ".storyboardc",
];
/// What Xcode 27.3 builds into no phase. Any other file it doesn't know is a resource: notes, scripts, even an .xcconfig
const IGNORED: &[&str] = &[".entitlements", ".modulemap", ".docc", ".playground"];

/// A file as a build phase has it: its path, build file settings, file reference, localization
pub struct File {
    pub path: String,
    pub settings: Option<Dictionary>,
    pub reference: Dictionary,
    pub lproj: String,
}

#[derive(Default)]
pub struct Synced {
    /// headers included, as a Sources phase lists them
    pub sources: Vec<File>,
    pub resources: Vec<File>,
}

/// What a folder's object and a target's exception set say of its files, by path in the folder
#[derive(Default)]
struct Rules<'a> {
    /// not the target's (files, or folders with all in them)
    excluded: BTreeSet<&'a str>,
    /// explicitFolders: one resource, copied as a folder
    folders: BTreeSet<&'a str>,
    types: Option<&'a Dictionary>,
    flags: Option<&'a Dictionary>,
}

impl Synced {
    /// The files target T has through synchronized folders (its settings resolved already)
    pub fn of(ws: &Workspace, t: usize) -> Synced {
        let target = &ws.targets[t];
        let p = &ws.projects[target.proj];
        let owned: Vec<&str> = ids(ws.obj(t), "fileSystemSynchronizedGroups").collect();
        // Xcode refuses these as resources
        let root = target.s.get("SRCROOT");
        let own: Vec<String> = ["INFOPLIST_FILE", "CODE_SIGN_ENTITLEMENTS"].iter().map(|k| target.s.get(k)).filter(|v| !v.is_empty()).map(|v| path::normpath(&path::join(&root, &v))).collect();
        let mut out = Synced::default();
        for (gid, g) in p.doc.of_isa("PBXFileSystemSynchronizedRootGroup") {
            let mine = owned.contains(&gid);
            let sets: Vec<&Dictionary> =
                ids(g, "exceptions").map(|e| p.obj(e)).filter(|e| s(e, "isa") == "PBXFileSystemSynchronizedBuildFileExceptionSet" && s(e, "target") == target.id).collect();
            if !mine && sets.is_empty() {
                continue;
            }
            let Some(dir) = p.ref_path(gid, None, None) else { continue };
            let members: BTreeSet<&str> = sets.iter().flat_map(|e| ids(e, "membershipExceptions")).map(|m| m.trim_matches('/')).collect();
            let rules = Rules {
                excluded: if mine { members.clone() } else { BTreeSet::new() },
                folders: ids(g, "explicitFolders").map(|f| f.trim_matches('/')).collect(),
                types: g.get("explicitFileTypes").and_then(Value::as_dictionary),
                flags: sets.iter().find_map(|e| e.get("additionalCompilerFlagsByRelativePath").and_then(Value::as_dictionary)),
            };
            if mine {
                out.walk(&dir, "", "", &rules, &own);
            } else {
                for m in members {
                    let lproj = m.split('/').find_map(|d| d.strip_suffix(".lproj")).unwrap_or("");
                    out.item(&dir, m, lproj, &rules, &own);
                }
            }
        }
        out
    }

    fn walk(&mut self, dir: &str, rel: &str, lproj: &str, r: &Rules, own: &[String]) {
        let mut names: Vec<String> = std::fs::read_dir(path::join(dir, rel)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
        names.sort();
        for n in names {
            self.item(dir, &if rel.is_empty() { n } else { format!("{rel}/{n}") }, lproj, r, own);
        }
    }

    /// The file or folder REL of the synchronized folder DIR
    fn item(&mut self, dir: &str, rel: &str, lproj: &str, r: &Rules, own: &[String]) {
        let file = path::normpath(&path::join(dir, rel));
        let (stem, ext) = path::splitext(path::basename(rel));
        let explicit = r.types.and_then(|t| t.get(rel)).and_then(Value::as_string).unwrap_or("");
        if r.excluded.contains(rel) || own.contains(&file) || !Path::new(&file).exists() {
            return;
        }
        let whole = r.folders.contains(rel);
        if Path::new(&file).is_dir() && !whole && !PACKAGES.contains(&ext) {
            return self.walk(dir, rel, if ext == ".lproj" { stem } else { lproj }, r, own);
        }
        let header = HEADER_EXTS.contains(&ext) && explicit.is_empty() || explicit == "sourcecode.c.h" || explicit == "sourcecode.cpp.h";
        let source = header || super::gen::lang(&file, explicit).is_some();
        if !source && !whole && (IGNORED.contains(&ext) || stem == "Makefile") {
            return;
        }
        let kind = if whole { "folder" } else { explicit };
        let text = |k: &str, v: &str| (k.to_string(), Value::from(v));
        let f = File {
            path: file,
            settings: r.flags.and_then(|f| f.get(rel)).and_then(Value::as_string).map(|f| [text("COMPILER_FLAGS", f)].into_iter().collect()),
            reference: [text("isa", "PBXFileReference"), text("path", rel), text("explicitFileType", kind)].into_iter().collect(),
            lproj: lproj.into(),
        };
        if source { &mut self.sources } else { &mut self.resources }.push(f);
    }
}
