//! The repository's own rules, checked on its sources (BLUEPRINT §5 and §10): what no plugin test
//! can see, because the mistake is something missing or something in the wrong place.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the workspace").to_path_buf()
}

fn read(path: impl AsRef<Path>) -> String {
    let p = root().join(path.as_ref());
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// (package, bundle name) of every plugin in `bundler.toml`.
fn bundled() -> Vec<(String, String)> {
    let text = read("bundler.toml");
    let packages = text.lines().filter_map(|l| l.strip_prefix('[')?.strip_suffix(']'));
    let names = text.lines().filter_map(|l| l.strip_prefix("name = \"")?.strip_suffix('"'));
    packages.map(str::to_owned).zip(names.map(str::to_owned)).collect()
}

fn plugin_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root().join("plugins")).expect("plugins").map(|e| e.expect("an entry").path()).filter(|p| p.join("Cargo.toml").exists()).collect();
    dirs.sort();
    dirs
}

/// Every `.rs` file under `dir`.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found = Vec::new();
    for e in entries {
        let p = e.expect("an entry").path();
        if p.is_dir() {
            found.extend(sources(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            found.push(p);
        }
    }
    found.sort();
    found
}

fn none(bad: &[String]) {
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// The value of `key:` in a workflow, on its one line.
fn workflow_list(file: &str, key: &str) -> String {
    let text = read(format!(".github/workflows/{file}"));
    let line = text.lines().find_map(|l| l.trim().strip_prefix(&format!("{key}: ")));
    line.unwrap_or_else(|| panic!("{file} has no {key}")).to_owned()
}

/// Built, but not published yet.
const HELD_BACK: [&str; 3] = ["mite_leveler", "mite_organ", "mite_mix"];

/// Mite Leveler once ran in no validator: nothing says so when a list is forgotten.
#[test]
fn ci_validates_every_plugin() {
    let packages = workflow_list("ci.yml", "PACKAGES");
    let packages: Vec<&str> = packages.split(" -p ").map(|p| p.trim_start_matches("-p ").trim()).collect();
    let bundles = workflow_list("ci.yml", "BUNDLES");
    let bundles: Vec<&str> = bundles.split(';').collect();
    let mut bad = Vec::new();
    for (package, name) in bundled() {
        if !packages.contains(&package.as_str()) || !bundles.contains(&name.as_str()) {
            bad.push(format!("{name} is missing from PACKAGES or BUNDLES in ci.yml"));
        }
    }
    none(&bad);
}

#[test]
fn a_release_leaves_out_only_what_is_held_back() {
    let packages = workflow_list("release.yml", "PACKAGES");
    let packages: Vec<&str> = packages.split(" -p ").map(|p| p.trim_start_matches("-p ").trim()).collect();
    let bad: Vec<String> = bundled().into_iter().map(|(p, _)| p).filter(|p| packages.contains(&p.as_str()) == HELD_BACK.contains(&p.as_str())).map(|p| format!("{p}: release.yml and HELD_BACK disagree")).collect();
    none(&bad);
}

#[test]
fn every_plugin_runs_the_shared_gates() {
    let mut bad = Vec::new();
    for dir in plugin_dirs() {
        for (file, must) in [("gates.rs", "_tests!("), ("ux.rs", "ux_tests!("), ("params.rs", ""), ("state.rs", "")] {
            let path = dir.join("tests").join(file);
            if !std::fs::read_to_string(&path).is_ok_and(|t| t.contains(must)) {
                bad.push(format!("{}: missing, or without its gates", path.display()));
            }
        }
    }
    none(&bad);
}

/// A gate's `skip` is a known fault or a false alarm: the line above says which.
#[test]
fn every_skipped_gate_gives_its_reason() {
    let mut bad = Vec::new();
    for dir in plugin_dirs() {
        let text = std::fs::read_to_string(dir.join("tests/gates.rs")).unwrap_or_default();
        let Some(at) = text.find("skip = [") else { continue };
        let list = &text[at..];
        let list = &list[..list.find(']').unwrap_or(list.len())];
        let mut above = "";
        for line in list.lines().map(str::trim) {
            if line.starts_with('"') && !(above.starts_with("//") || above.starts_with('"')) {
                bad.push(format!("{}: {line} is skipped without a reason", dir.display()));
            }
            above = line;
        }
        if list.lines().next().is_some_and(|l| l.contains('"')) {
            bad.push(format!("{}: a skip on the macro's own line has no reason", dir.display()));
        }
    }
    none(&bad);
}

/// The framework stays in `mite-plugin` and the plugins' own crates.
#[test]
fn the_shared_crates_do_not_know_the_framework() {
    let mut bad = Vec::new();
    let manifests: [(&str, &[&str]); 3] = [("mite-dsp", &["nih_plug", "baseview", "wgpu", "vello"]), ("mite-core", &["nih_plug", "baseview", "wgpu", "vello"]), ("mite-ui", &["nih_plug"])];
    for (dir, banned) in manifests {
        let text = read(format!("crates/{dir}/Cargo.toml"));
        for b in banned {
            if text.lines().any(|l| l.trim_start().starts_with(b)) {
                bad.push(format!("{dir}: depends on {b}"));
            }
        }
    }
    none(&bad);
}

/// What ships: each file up to its tests.
fn shipped() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    for dir in plugin_dirs().into_iter().flat_map(|d| [d.join("src"), d.join("core/src")]).chain([root().join("crates/mite-dsp/src"), root().join("crates/mite-core/src")]) {
        for p in sources(&dir) {
            let text = std::fs::read_to_string(&p).expect("a source");
            let end = text.find("#[cfg(test)]\nmod ").unwrap_or(text.len());
            files.push((p, text[..end].to_owned()));
        }
    }
    files
}

#[test]
fn nothing_unfinished_or_chatty_ships() {
    let mut bad = Vec::new();
    for (path, text) in shipped() {
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            for word in ["println!(", "eprintln!(", "dbg!(", "todo!(", "unimplemented!("] {
                if code.contains(word) {
                    bad.push(format!("{}:{}: {word}…)", path.display(), n + 1));
                }
            }
            // A host's bypass flag makes REAPER stop processing: it could not be turned off again.
            if code.contains(".make_bypass(") {
                bad.push(format!("{}:{}: make_bypass()", path.display(), n + 1));
            }
        }
    }
    none(&bad);
}

/// A saved value outside its range reached the engines as it was, and most put out NaN.
#[test]
fn every_plugin_keeps_a_loaded_state_in_range() {
    let bad: Vec<String> = plugin_dirs().into_iter().filter(|d| !std::fs::read_to_string(d.join("src/lib.rs")).is_ok_and(|t| t.contains("keep_in_range("))).map(|d| format!("{}: filter_state does not call keep_in_range", d.display())).collect();
    none(&bad);
}

/// Rule 1: `process()` aborts on an allocation in debug builds and CI.
#[test]
fn allocations_in_process_are_caught() {
    let manifest = read("Cargo.toml");
    let line = manifest.lines().find(|l| l.starts_with("nih_plug =")).expect("nih_plug");
    assert!(line.contains("\"assert_process_allocs\""), "{line}");
}

/// `assert_no_alloc` does nothing without debug assertions: under `fasttest`, which has the
/// release settings, every no-alloc test once passed without looking.
#[test]
fn the_test_profile_checks_allocations() {
    let manifest = read("Cargo.toml");
    let profile = manifest.split("[profile.fasttest]").nth(1).expect("the profile").split("\n[").next().unwrap_or_default();
    assert!(profile.contains("debug-assertions = true"), "{profile}");
}

/// A thread nobody joins goes through `mite_core::background`, which keeps the library loaded:
/// on Windows a host that unloads the plugin while one runs crashes.
#[test]
fn no_thread_outlives_its_plugin() {
    let mut bad = Vec::new();
    for (path, text) in shipped() {
        if path.ends_with("mite-core/src/background.rs") {
            continue;
        }
        let joined = text.contains(".join()");
        for (i, line) in text.lines().enumerate() {
            if line.contains("thread::spawn(") || (line.contains("thread::Builder::new()") && !joined) {
                bad.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// One version for the suite: 0.1.0 once stood for weeks of different builds.
#[test]
fn every_crate_has_the_suites_version() {
    let mut manifests: Vec<PathBuf> = plugin_dirs().into_iter().flat_map(|d| [d.join("Cargo.toml"), d.join("core/Cargo.toml")]).filter(|p| p.exists()).collect();
    manifests.extend(std::fs::read_dir(root().join("crates")).expect("crates").map(|e| e.expect("an entry").path().join("Cargo.toml")).filter(|p| p.exists()));
    let mut bad: Vec<String> = manifests.iter().filter(|p| !read(p).lines().any(|l| l == "version.workspace = true")).map(|p| format!("{} has a version of its own", p.display())).collect();
    for dir in plugin_dirs() {
        if !read(dir.join("src/lib.rs")).contains("const VERSION: &'static str = env!(\"CARGO_PKG_VERSION\");") {
            bad.push(format!("{} tells hosts another version", dir.display()));
        }
    }
    none(&bad);
}

/// The changelog's top section is the version being worked on, or the release just made, and it
/// speaks only of plugins people can download.
#[test]
fn the_changelog_matches_the_version() {
    let manifest = read("Cargo.toml");
    let version = manifest.split("[workspace.package]").nth(1).and_then(|s| s.lines().find_map(|l| l.strip_prefix("version = \"")?.strip_suffix('"'))).expect("the workspace's version");
    let changelog = read("CHANGELOG.md");
    let top = changelog.lines().find_map(|l| l.strip_prefix("## ")).expect("a version");
    let mut bad = Vec::new();
    match version.strip_suffix("-dev") {
        Some(next) if top != format!("{next} (unreleased)") => bad.push(format!("Cargo.toml is at {version}, the changelog at {top}")),
        None if !top.starts_with(&format!("{version} (2")) => bad.push(format!("{version} has no dated section on top: cargo xtask version {version}")),
        _ => {}
    }
    for (package, name) in bundled() {
        if HELD_BACK.contains(&package.as_str()) && changelog.contains(&name) {
            bad.push(format!("the changelog speaks of {name}, which is held back"));
        }
    }
    let names: Vec<String> = bundled().into_iter().map(|(_, name)| name).collect();
    bad.extend(changelog.lines().filter_map(|l| l.strip_prefix("### ")).filter(|h| h.starts_with("Mite ") && !names.iter().any(|n| n == h)).map(|h| format!("the changelog's \"{h}\" is no plugin")));
    none(&bad);
}

/// The website shows what the downloads hold: the same plugins, counted right, every picture there.
#[test]
fn the_website_matches_the_release() {
    let page = read("site/index.html");
    let shots = read("site/shots.json");
    let released: Vec<String> = workflow_list("release.yml", "PACKAGES").split_whitespace().filter(|w| *w != "-p").map(|p| p.replace('_', "-")).collect();
    let shown: Vec<&str> = page.lines().filter_map(|l| l.trim().strip_prefix("[\"mite-")).filter_map(|l| l.split('"').next()).collect();
    let mut bad: Vec<String> = released.iter().filter(|p| !shown.iter().any(|s| format!("mite-{s}") == **p)).map(|p| format!("{p} is released, not on the site")).collect();
    bad.extend(shown.iter().filter(|s| !released.contains(&format!("mite-{s}"))).map(|s| format!("mite-{s} is on the site, not released")));
    if !page.contains(&format!("data-count=\"{}\"", released.len())) {
        bad.push(format!("the site does not count {} plugins", released.len()));
    }
    let mut pictures: Vec<String> = shown.iter().map(|s| format!("img/mite-{s}.webp")).collect();
    pictures.extend(shots.split('"').filter(|s| s.starts_with("img/")).map(str::to_owned));
    bad.extend(pictures.iter().filter(|p| !root().join("site").join(p).is_file()).map(|p| format!("{p} is missing")));
    none(&bad);
}
