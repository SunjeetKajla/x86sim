//! The compiler and linker command lines of a target, from its settings
use super::settings::Settings;
use super::{path, Build};
use anyhow::Result;
use std::path::Path;

/// "Debug", "Debug-Staging", ...
fn debug(cfg: &str) -> bool {
    cfg.to_lowercase().starts_with("debug")
}

/// The `-swift-version` value for a `SWIFT_VERSION` build setting. swiftc takes 4, 4.2, 5 and 6; Xcode passes 4.2 as
/// it is (UIKit's renamed constants and Swift 4.2 APIs are absent in Swift 4 mode). Unset or unknown: 5.
fn swift_version_flag(ver: &str) -> &'static str {
    let v = ver.trim();
    if v == "4.2" || v.starts_with("4.2.") {
        return "4.2";
    }
    match v.split('.').next() {
        Some("4") => "4",
        Some("5") => "5",
        Some("6") => "6",
        _ => "5",
    }
}

impl Build {
    /// A search path setting as FLAG PATH pairs (relative to SRCROOT; DIR/** adds every directory below DIR, not
    /// hidden ones, asset catalogs or .lproj)
    pub(super) fn search(&self, s: &Settings, key: &str, flag: &str) -> Vec<String> {
        fn walk(dir: &Path, flag: &str, out: &mut Vec<String>) {
            let kids: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') && !n.ends_with(".xcassets") && !n.ends_with(".lproj"))
                .collect();
            let root = dir.to_string_lossy();
            for k in &kids {
                out.extend([flag.to_string(), path::join(&root, k)]);
            }
            for k in kids {
                let d = dir.join(k);
                if !d.is_symlink() {
                    walk(&d, flag, out);
                }
            }
        }
        let mut out = vec![];
        for v in s.list(key) {
            let rec = v.ends_with("/**");
            let v = if rec { &v[..v.len() - 3] } else { &v[..] };
            if v.is_empty() {
                continue;
            }
            let v = path::join(&s.get("SRCROOT"), v);
            out.extend([flag.to_string(), v.clone()]);
            if rec && Path::new(&v).is_dir() {
                walk(Path::new(&v), flag, &mut out);
            }
        }
        out
    }

    pub(super) fn clang_flags(&self, s: &Settings, lang: &str, hmaps: &[String]) -> Vec<String> {
        let mut f: Vec<String> =
            ["-x", lang, "-target", &self.triple(s), "-isysroot", &self.sdkroot, "-fmessage-length=0", "-fdiagnostics-show-note-include-stack", "-fmacro-backtrace-limit=0", "-Wno-error"]
                .map(String::from)
                .into();
        let objc = lang.starts_with("objective-c");
        let cxx = lang.ends_with("++");
        let mut add = |x: &str| f.push(x.to_string());
        // CLANG_ENABLE_MODULES is "Enable Modules (C and Objective-C)": C++ and Objective-C++ include headers textually
        if s.yes("CLANG_ENABLE_MODULES", false) && matches!(lang, "c" | "objective-c") {
            add("-fmodules");
            add(&format!("-fmodules-cache-path={}", s.get("MODULE_CACHE_DIR")));
            add(&format!("-fbuild-session-file={}", path::join(&self.dd, "xcbuild/session")));
            add("-fmodules-validate-once-per-build-session");
        }
        if objc && s.yes("CLANG_ENABLE_OBJC_ARC", false) {
            add("-fobjc-arc");
        }
        if objc && s.yes("CLANG_ENABLE_OBJC_WEAK", false) {
            add("-fobjc-weak");
        }
        if cxx {
            let std = s.get("CLANG_CXX_LANGUAGE_STANDARD");
            if !std.is_empty() && std != "compiler-default" {
                add(&format!("-std={}", std.replace("c++0x", "c++11").replace("gnu++0x", "gnu++11")));
            }
            let lib = s.get("CLANG_CXX_LIBRARY");
            add(&format!("-stdlib={}", if lib.is_empty() { "libc++" } else { &lib }));
        } else if matches!(lang, "c" | "objective-c") {
            let std = s.get("GCC_C_LANGUAGE_STANDARD");
            if !std.is_empty() && std != "compiler-default" {
                add(&format!("-std={}", std.replace("ansi", "c89")));
            }
        }
        let opt = Some(s.get("GCC_OPTIMIZATION_LEVEL")).filter(|o| !o.is_empty()).unwrap_or_else(|| if debug(&self.cfg) { "0" } else { "s" }.into());
        add(&format!("-O{opt}"));
        if s.yes("GCC_GENERATE_DEBUGGING_SYMBOLS", true) && opt == "0" {
            add("-g");
        }
        // Xcode's implicit-conversion warnings (Clang.xcspec): -Wno-conversion unless asked for, then each kind as its
        // setting says (by default as the suspicious-conversion one). A kind so named is a warning, not clang's
        // default error: C's int <-> pointer conversions build in Xcode (React Native's push-notification-ios)
        if lang != "assembler" {
            let suspicious = Some(s.get("CLANG_WARN_SUSPICIOUS_IMPLICIT_CONVERSION")).filter(|v| !v.is_empty()).unwrap_or_else(|| "NO".into());
            for (key, w) in [
                ("SUSPICIOUS_IMPLICIT", "conversion"),
                ("CONSTANT", "constant-conversion"),
                ("INT", "int-conversion"),
                ("BOOL", "bool-conversion"),
                ("ENUM", "enum-conversion"),
                ("FLOAT", "float-conversion"),
                ("NON_LITERAL_NULL", "non-literal-null-conversion"),
                ("OBJC_LITERAL", "objc-literal-conversion"),
            ] {
                let v = Some(s.get(&format!("CLANG_WARN_{key}_CONVERSION"))).filter(|v| !v.is_empty()).unwrap_or_else(|| suspicious.clone());
                add(&match v.as_str() {
                    "YES" => format!("-W{w}"),
                    "YES_ERROR" => format!("-Werror={w}"),
                    _ => format!("-Wno-{w}"),
                });
            }
        }
        let yes = |k: &str, d: bool| s.yes(k, d);
        for (on, flag) in [
            (yes("GCC_NO_COMMON_BLOCKS", false), "-fno-common"),
            (!yes("GCC_ENABLE_CPP_EXCEPTIONS", true) && cxx, "-fno-exceptions"),
            (!yes("GCC_ENABLE_CPP_RTTI", true) && cxx, "-fno-rtti"),
            (yes("GCC_SYMBOLS_PRIVATE_EXTERN", false), "-fvisibility=hidden"),
            (yes("GCC_INLINES_ARE_PRIVATE_EXTERN", false) && cxx, "-fvisibility-inlines-hidden"),
            (yes("APPLICATION_EXTENSION_API_ONLY", false), "-fapplication-extension"),
        ] {
            if on {
                add(flag);
            }
        }
        for d in s.list("GCC_PREPROCESSOR_DEFINITIONS").into_iter().chain(s.list("GCC_PREPROCESSOR_DEFINITIONS_NOT_USED_IN_PRECOMPS")) {
            add(&format!("-D{d}"));
        }
        let module = s.get("PRODUCT_MODULE_NAME");
        if !module.is_empty() && lang != "assembler" {
            add(&format!("-fmodule-name={module}"));
        }
        f.extend(hmaps.iter().cloned());
        f.extend(["-I".into(), format!("{}/include", s.get("BUILT_PRODUCTS_DIR"))]);
        if cxx {
            f.extend(self.cxx_interop_include().into_iter().flat_map(|d| ["-isystem".into(), d]));
            f.extend(["-isystem".into(), self.toolchain_include()]);
        }
        f.extend(self.search(s, "SYSTEM_HEADER_SEARCH_PATHS", "-isystem"));
        f.extend(self.search(s, "HEADER_SEARCH_PATHS", "-I"));
        f.extend(self.search(s, "USER_HEADER_SEARCH_PATHS", "-iquote"));
        let derived = s.get("DERIVED_FILE_DIR");
        f.extend(["-I".into(), format!("{derived}/{}", self.arch), "-I".into(), derived, "-F".into(), s.get("BUILT_PRODUCTS_DIR")]);
        f.extend(self.search(s, "SYSTEM_FRAMEWORK_SEARCH_PATHS", "-iframework"));
        f.extend(self.search(s, "FRAMEWORK_SEARCH_PATHS", "-F"));
        f.extend(self.case_aliases(s).into_iter().flat_map(|d| ["-idirafter".into(), d]));
        let pch = s.get("GCC_PREFIX_HEADER");
        if !pch.is_empty() && lang != "assembler" {
            f.extend(["-include".into(), path::join(&s.get("SRCROOT"), &pch)]);
        }
        f.extend(s.list("WARNING_CFLAGS"));
        f.extend(s.list(if cxx { "OTHER_CPLUSPLUSFLAGS" } else { "OTHER_CFLAGS" }));
        if !f.iter().any(|x| x == "-fmodules") {
            // Apple's clang ignores -fmodule-map-file when modules are off; clang 21 then wants every header of that map
            // as a prebuilt module ("is needed but has not been provided")
            f.retain(|x| !x.starts_with("-fmodule-map-file="));
        }
        f
    }

    /// A macro plugin executable built for macOS (CocoaPods takes the npm package's universal binary) -> its Linux build
    fn swift_plugin(&self, p: &str) -> Result<String> {
        let is_elf = std::fs::File::open(p).and_then(|mut f| {
            let mut m = [0u8; 4];
            std::io::Read::read_exact(&mut f, &mut m).map(|_| m == *b"\x7fELF")
        });
        if !Path::new(p).is_file() || is_elf.unwrap_or(false) {
            return Ok(p.to_string());
        }
        if let Some(c) = crate::dev::macos::linux_twin(Path::new(p)) {
            return Ok(c.to_string_lossy().into_owned());
        }
        // Expo SDK 57 ships a universal Mach-O with Swift sources and no Linux package.
        if let Some(apple) = Path::new(p).parent().filter(|_| path::basename(p) == "ExpoModulesMacros-tool") {
            let src = apple.join("Sources/ExpoModulesMacros");
            if src.join("Plugin.swift").is_file() {
                return self.expo_plugin(&src);
            }
        }
        Ok(p.to_string())
    }

    /// Compile for the host, outside node_modules. A change to the sources, toolchain or entry point
    /// changes the plugin path in the Swift command and invalidates the consuming build steps too.
    fn expo_plugin(&self, src: &Path) -> Result<String> {
        use sha2::{Digest, Sha256};
        use std::fs;
        let host = Path::new(&self.tc).join("../lib/swift/host");
        let bridge = include_str!("ExpoPlugin.swift");
        let mut key = Sha256::new();
        key.update(bridge);
        key.update(&self.swiftc);
        key.update(crate::fsx::mtime_secs(Path::new(&self.swiftc)).unwrap_or_default().to_le_bytes());
        let mut files = crate::dev::project::entries(src);
        files.retain(|p| p.extension().is_some_and(|ext| ext == "swift"));
        files.sort();
        for file in &files {
            key.update(file.file_name().unwrap().as_encoded_bytes());
            key.update(Sha256::digest(fs::read(file)?));
        }
        let dir = Path::new(&self.dd).join("HostPlugins");
        let name = format!("ExpoModulesMacros-{}", crate::hex(&key.finalize()));
        let out = dir.join(&name);
        if !crate::fsx::is_exe(&out) {
            let tmp = crate::dev::tempdir(&dir, &name)?;
            let exe = tmp.0.join("plugin");
            let mut cmd = std::process::Command::new(&self.swiftc);
            cmd.args(["-parse-as-library", "-swift-version", "5", "-module-name", "ExpoModulesMacros"])
                .arg("-I").arg(&host).arg("-L").arg(&host).args(["-Xlinker", "-rpath", "-Xlinker"]).arg(&host);
            for file in files {
                if file.ends_with("Plugin.swift") {
                    // The Linux toolchain ships the compiler protocol and SwiftSyntax but omits SwiftCompilerPlugin.
                    let entry = tmp.0.join("Plugin.swift");
                    fs::write(&entry, fs::read_to_string(file)?.replacen("import SwiftCompilerPlugin", bridge, 1))?;
                    cmd.arg(entry);
                } else {
                    cmd.arg(file);
                }
            }
            let build = crate::cancel::output(cmd.arg("-o").arg(&exe))?;
            anyhow::ensure!(build.status.success(), "building ExpoModulesMacros for Linux: {}", String::from_utf8_lossy(&build.stderr));
            fs::rename(exe, &out)?;
        }
        Ok(out.to_string_lossy().into_owned())
    }

    /// UNDERLYING: how the target imports its own Objective-C module (-import-underlying-module and its module map)
    pub(super) fn swift_flags(&self, s: &Settings, hmaps: &[String], underlying: &[String]) -> Result<Vec<String>> {
        let mut f: Vec<String> = vec![];
        let mut add = |xs: &[&str]| f.extend(xs.iter().map(|x| x.to_string()));
        let rd = path::join(&self.toolchain, "usr/lib/swift");
        add(&["-target", &self.triple(s), "-sdk", &self.sdkroot, "-resource-dir", &rd, "-module-name", &s.get("SWIFT_MODULE_NAME")]);
        add(&["-module-cache-path", &s.get("MODULE_CACHE_DIR"), "-Xfrontend", "-enable-cross-import-overlays", "-Xfrontend", "-disable-autolink-framework", "-Xfrontend", "XCTest"]);
        let ver = s.get("SWIFT_VERSION");
        add(&["-swift-version", swift_version_flag(&ver)]);
        let opt = Some(s.get("SWIFT_OPTIMIZATION_LEVEL")).filter(|o| !o.is_empty()).unwrap_or_else(|| if debug(&self.cfg) { "-Onone" } else { "-O" }.into());
        add(&[&opt]);
        if opt == "-Onone" && s.yes("GCC_GENERATE_DEBUGGING_SYMBOLS", true) {
            add(&["-g"]);
        }
        for c in s.list("SWIFT_ACTIVE_COMPILATION_CONDITIONS") {
            add(&["-D", &c]);
        }
        if s.yes("APPLICATION_EXTENSION_API_ONLY", false) {
            add(&["-application-extension"]);
        }
        // Swift / C++ interoperability (React Native Nitro modules), its clang in the target's C++ standard, as Xcode's
        if s.get("SWIFT_OBJC_INTEROP_MODE") == "objcxx" {
            add(&["-cxx-interoperability-mode=default"]);
            // -I: the importer's own -isystem <resource dir> comes before any -Xcc -isystem
            if let Some(d) = self.cxx_interop_include() {
                add(&["-Xcc", "-I", "-Xcc", &d]);
            }
            let std = s.get("CLANG_CXX_LANGUAGE_STANDARD");
            if !std.is_empty() && std != "compiler-default" {
                add(&["-Xcc", &format!("-std={}", std.replace("c++0x", "c++11").replace("gnu++0x", "gnu++11"))]);
            }
        }
        let sc = s.get("SWIFT_STRICT_CONCURRENCY");
        if matches!(sc.as_str(), "complete" | "targeted") {
            add(&[&format!("-strict-concurrency={sc}")]);
        }
        if s.yes("SWIFT_ENABLE_BARE_SLASH_REGEX", false) {
            add(&["-enable-bare-slash-regex"]);
        }
        for feat in s.list("SWIFT_UPCOMING_FEATURE_FLAGS") {
            add(&["-enable-upcoming-feature", &feat]);
        }
        let bp = s.get("BUILT_PRODUCTS_DIR");
        f.extend(["-I".into(), bp.clone()]);
        f.extend(self.search(s, "SWIFT_INCLUDE_PATHS", "-I"));
        f.extend(["-F".into(), bp.clone()]);
        f.extend(self.search(s, "FRAMEWORK_SEARCH_PATHS", "-F"));
        f.extend(self.search(s, "SYSTEM_FRAMEWORK_SEARCH_PATHS", "-Fsystem"));
        let xcc = |f: &mut Vec<String>, xs: &[String]| xs.iter().for_each(|x| f.extend(["-Xcc".into(), x.clone()]));
        xcc(&mut f, hmaps);
        xcc(&mut f, &["-I".into(), format!("{bp}/include"), "-isystem".into(), self.toolchain_include()]);
        for (flag, key) in [("-I", "HEADER_SEARCH_PATHS"), ("-iquote", "USER_HEADER_SEARCH_PATHS"), ("-isystem", "SYSTEM_HEADER_SEARCH_PATHS")] {
            xcc(&mut f, &self.search(s, key, flag));
        }
        xcc(&mut f, &["-I".into(), s.get("DERIVED_FILE_DIR")]);
        xcc(&mut f, &s.list("GCC_PREPROCESSOR_DEFINITIONS").into_iter().map(|d| format!("-D{d}")).collect::<Vec<_>>());
        f.extend(underlying.iter().cloned());
        let bh = s.get("SWIFT_OBJC_BRIDGING_HEADER");
        if !bh.is_empty() {
            f.extend(["-import-objc-header".into(), path::join(&s.get("SRCROOT"), &bh)]);
        }
        let mut other = s.list("OTHER_SWIFT_FLAGS");
        for i in 0..other.len() {
            if other[i] != "-load-plugin-executable" {
                continue;
            }
            // swiftc accepts the pair directly or forwarded as two -Xfrontend arguments.
            let arg = i + 1 + usize::from(other.get(i + 1).is_some_and(|s| s == "-Xfrontend"));
            if let Some(value) = other.get_mut(arg) {
                let (file, suffix) = value.split_at(value.find('#').unwrap_or(value.len()));
                *value = format!("{}{suffix}", self.swift_plugin(file)?);
            }
        }
        f.extend(other);
        Ok(f)
    }

    pub(super) fn link_flags(&self, s: &Settings) -> Vec<String> {
        let bp = s.get("BUILT_PRODUCTS_DIR");
        let mut f: Vec<String> =
            vec!["-target".into(), self.triple(s), "-isysroot".into(), self.sdkroot.clone(), format!("-fuse-ld={}", self.ld), "-mlinker-version=1200".into(), format!("-L{bp}"), format!("-F{bp}")];
        f.extend(self.search(s, "LIBRARY_SEARCH_PATHS", "-L").chunks(2).map(|c| format!("-L{}", c[1])));
        f.extend(self.search(s, "FRAMEWORK_SEARCH_PATHS", "-F").chunks(2).map(|c| format!("-F{}", c[1])));
        // the Swift runtime: the SDK's /usr/lib/swift and the toolchain's compatibility libraries
        f.push(format!("-L{}", path::join(&self.sdkroot, "usr/lib/swift")));
        f.push(format!("-L{}", path::join(&path::join(&self.toolchain, "usr/lib/swift"), &self.sdk)));
        for r in s.list("LD_RUNPATH_SEARCH_PATHS") {
            f.extend(["-Xlinker".into(), "-rpath".into(), "-Xlinker".into(), r]);
        }
        // on unless the project turns it off, as in Xcode: YES in Xcode's defaults (COMMON), so a project that does not
        // set it still links with -dead_strip (Xcode 27.1; tests/xctest-parity's golden build_tasks.json show it for
        // XCTestDemo, which sets nothing)
        if s.yes("DEAD_CODE_STRIPPING", true) {
            f.extend(["-Xlinker".into(), "-dead_strip".into()]);
        }
        if s.yes("APPLICATION_EXTENSION_API_ONLY", false) {
            f.push("-fapplication-extension".into());
        }
        f.push("-fobjc-link-runtime".into());
        // absolute Objective-C method lists. LLD 23 crashes making relative ones (its default from iOS 14 on) when an
        // input object has more than one method list and no MH_SUBSECTIONS_VIA_SYMBOLS, as some prebuilt frameworks do
        // (Google's MLKitFaceDetection): llvm/llvm-project#249535. Apple's runtime reads both; the lists only take a
        // little more room. Before OTHER_LDFLAGS, so -Wl,-objc_relative_method_lists there still turns them back on
        f.extend(["-Xlinker".into(), "-no_objc_relative_method_lists".into()]);
        // compiler-rt's builtins (__isPlatformVersionAtLeast for @available): Apple's clang links them by itself
        let rt = format!("libclang_rt.{}{}.a", self.os, if self.env.is_empty() { "" } else { "sim" });
        let clang = Path::new(&self.toolchain).join("usr/lib/clang");
        let mut rts: Vec<String> = std::fs::read_dir(&clang)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|v| !v.file_name().to_string_lossy().starts_with('.'))
            .map(|v| path::join(&path::join(&clang.to_string_lossy(), &v.file_name().to_string_lossy()), &format!("lib/darwin/{rt}")))
            .filter(|p| Path::new(p).exists())
            .collect();
        rts.sort();
        f.extend(rts.pop());
        f.extend(s.list("OTHER_LDFLAGS"));
        f
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::settings::{Layer, Settings};
    use super::super::{Build, COMMON};

    #[test]
    fn expo_host_plugin() {
        let Some(swiftc) = crate::dev::shims::real_swiftc() else { return };
        let tc = swiftc.parent().unwrap();
        if !tc.join("../lib/swift/host/SwiftCompilerPluginMessageHandling.swiftmodule").exists() {
            return;
        }
        let tmp = crate::dev::tempdir(&crate::aot::scratch(), "expo-macro").unwrap();
        let mut b = build();
        b.tc = tc.to_string_lossy().into_owned();
        b.swiftc = swiftc.to_string_lossy().into_owned();
        b.dd = tmp.0.to_string_lossy().into_owned();
        let app = tmp.0.join("node_modules/@expo/example/apple");
        let src = app.join("Sources/ExpoModulesMacros");
        std::fs::create_dir_all(&src).unwrap();
        let tool = app.join("ExpoModulesMacros-tool");
        let entry = src.join("Plugin.swift");
        std::fs::write(&tool, [0xca, 0xfe, 0xba, 0xbe]).unwrap();
        let code = "import SwiftCompilerPlugin\nimport SwiftSyntaxMacros\n@main struct Example: CompilerPlugin { let providingMacros: [Macro.Type] = [] }";
        std::fs::write(&entry, code).unwrap();
        let plugin = || {
            // Expo's Podspec passes BOTH the flag and its argument through -Xfrontend.
            let flags = format!("-Xfrontend -load-plugin-executable -Xfrontend {}#ExpoModulesMacros -DEND", tool.display());
            let settings = Settings::new(vec![Layer::from([("OTHER_SWIFT_FLAGS".into(), flags)])]);
            let args = b.swift_flags(&settings, &[], &[]).unwrap();
            let tail = &args[args.len() - 5..];
            assert_eq!(&tail[..3], ["-Xfrontend", "-load-plugin-executable", "-Xfrontend"]);
            assert_eq!(tail[4], "-DEND");
            tail[3].strip_suffix("#ExpoModulesMacros").unwrap().to_string()
        };
        let built = plugin();
        assert_eq!(&std::fs::read(&built).unwrap()[..4], b"\x7fELF");
        assert_eq!(plugin(), built);
        assert_eq!(std::fs::read(&tool).unwrap(), [0xca, 0xfe, 0xba, 0xbe]);
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), code);
        std::fs::write(entry, format!("{code}\n")).unwrap();
        assert_ne!(plugin(), built);
    }

    pub fn build() -> Build {
        let t = String::new;
        Build {
            sdk: "iphonesimulator".into(),
            platform: "iPhoneSimulator",
            os: "ios",
            env: "simulator",
            dt_key: "IPHONEOS_DEPLOYMENT_TARGET",
            bundle: t(),
            platform_dir: t(),
            sdkroot: "/S".into(),
            sdk_version: "27.2".into(),
            toolchain: "/nonexistent".into(),
            tc: t(),
            clang: t(),
            swiftc: t(),
            ld: "/ld".into(),
            ar: t(),
            dd: t(),
            cfg: "Debug".into(),
            arch: "arm64",
            shims: vec![],
            ws: Default::default(),
            overrides: Layer::new(),
            ctx: vec![],
            product_owner: Default::default(),
        }
    }

    #[test]
    fn dead_strip_by_default() {
        // Xcode's defaults as the lowest level (their {names} left as they are), then the project's
        let common: Layer = COMMON.split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let project = |kv: &[(&str, &str)]| -> Layer { kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let strips = |s: &Settings| build().link_flags(s).windows(2).any(|w| w == ["-Xlinker", "-dead_strip"]);
        let s = Settings::new(vec![common.clone(), project(&[])]);
        assert_eq!(s.get("DEAD_CODE_STRIPPING"), "YES");
        assert!(strips(&s));
        let s = Settings::new(vec![common.clone(), project(&[("DEAD_CODE_STRIPPING", "NO")])]);
        assert_eq!(s.get("DEAD_CODE_STRIPPING"), "NO");
        assert!(!strips(&s));
        // a project that only reads it: Xcode's YES
        let s = Settings::new(vec![common, project(&[("STRIP_FLAG", "$(DEAD_CODE_STRIPPING)")])]);
        assert_eq!(s.get("STRIP_FLAG"), "YES");
        // no default level at all (flags.rs's own default)
        assert!(strips(&Settings::new(vec![project(&[])])));
    }

    #[test]
    fn swift_version_modes() {
        for (ver, want) in [
            ("4.2", "4.2"),
            ("4.2.1", "4.2"),
            (" 4.2 ", "4.2"),
            ("4", "4"),
            ("4.0", "4"),
            ("4.1", "4"),
            ("4.20", "4"),
            ("5", "5"),
            ("5.0", "5"),
            ("6", "6"),
            ("6.0", "6"),
            ("", "5"),
            ("3.0", "5"),
            ("garbage", "5"),
        ] {
            assert_eq!(super::swift_version_flag(ver), want, "SWIFT_VERSION={ver:?}");
        }
    }
}
