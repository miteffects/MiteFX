//! The one version of the whole suite: `[workspace.package] version` in Cargo.toml.
//!
//! Between releases it ends in `-dev`, and bundles then carry the commit they were built from
//! (`MITEFX_BUILD`, shown under the plugin's name). The code goes in only here, so a commit does not
//! make the tests build anything again.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::workspace_root;

const DEV: &str = "-dev";

pub fn current() -> Result<String, String> {
    of_manifest(&read("Cargo.toml")?).ok_or_else(|| "Cargo.toml has no [workspace.package] version".into())
}

/// `cargo xtask version [new]`: prints the version, or sets it in Cargo.toml, Cargo.lock and
/// CHANGELOG.md. `0.2.0` dates the changelog's open section, `0.3.0-dev` opens the next one.
pub fn run(args: &[String]) -> Result<(), String> {
    let old = current()?;
    let Some(new) = args.get(1) else {
        println!("{old}");
        return Ok(());
    };
    if !valid(new) {
        return Err(format!("{new} is not a version: 0.2.0 for a release, 0.3.0-dev after it"));
    }
    let changelog = turn_changelog(&read("CHANGELOG.md")?, new, &today())?;
    let manifest = read("Cargo.toml")?.replacen(&format!("\nversion = \"{old}\""), &format!("\nversion = \"{new}\""), 1);
    write("Cargo.toml", &manifest)?;
    write("CHANGELOG.md", &changelog)?;
    let ok = Command::new("cargo").args(["update", "--workspace", "--offline", "--quiet"]).current_dir(workspace_root()).status().map_err(|e| e.to_string())?.success();
    if !ok {
        return Err("Cargo.lock was not updated".into());
    }
    println!("{old} -> {new}");
    Ok(())
}

/// Hands the build's code to the compiler, for a version between releases.
pub fn announce_build() {
    let code = current().ok().filter(|v| v.ends_with(DEV)).and_then(|_| build_code());
    // SAFETY: xtask has started no thread yet.
    unsafe {
        match code {
            Some(code) => std::env::set_var("MITEFX_BUILD", code),
            None => std::env::remove_var("MITEFX_BUILD"),
        }
    }
}

/// The commit, with a `+` when the tree has changes that are not committed.
fn build_code() -> Option<String> {
    let commit = git(&["rev-parse", "--short=7", "HEAD"])?;
    let changed = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    Some(if changed { format!("{commit}+") } else { commit })
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).current_dir(workspace_root()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// nih_plug_xtask writes 1.0.0 into every macOS bundle: put the real version there.
pub fn stamp_bundles() -> Result<(), String> {
    let version = current()?;
    let number = version.trim_end_matches(DEV);
    let Ok(entries) = std::fs::read_dir(workspace_root().join("target/bundled")) else { return Ok(()) };
    for bundle in entries.flatten().map(|e| e.path()) {
        let plist = bundle.join("Contents/Info.plist");
        let Ok(text) = std::fs::read_to_string(&plist) else { continue };
        let stamped = stamp(&text, number);
        if stamped != text {
            std::fs::write(&plist, stamped).map_err(|e| format!("{}: {e}", plist.display()))?;
            sign(&bundle);
        }
    }
    Ok(())
}

/// The plist is part of what was signed.
fn sign(bundle: &Path) {
    if cfg!(target_os = "macos") && !Command::new("codesign").args(["-f", "-s", "-"]).arg(bundle).status().is_ok_and(|s| s.success()) {
        eprintln!("WARNING: could not sign {}", bundle.display());
    }
}

fn stamp(plist: &str, number: &str) -> String {
    let mut out = String::with_capacity(plist.len());
    let mut version_next = false;
    for line in plist.split_inclusive('\n') {
        match (version_next, line.find("<string>"), line.find("</string>")) {
            (true, Some(a), Some(b)) => out.extend([&line[..a + "<string>".len()], number, &line[b..]]),
            _ => out.push_str(line),
        }
        version_next = line.contains("<key>CFBundleShortVersionString</key>") || line.contains("<key>CFBundleVersion</key>");
    }
    out
}

fn of_manifest(toml: &str) -> Option<String> {
    let section = toml.split("[workspace.package]").nth(1)?;
    section.lines().take_while(|l| !l.starts_with('[')).find_map(|l| Some(l.strip_prefix("version = \"")?.split('"').next()?.to_owned()))
}

fn valid(version: &str) -> bool {
    let parts: Vec<&str> = version.strip_suffix(DEV).unwrap_or(version).split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn turn_changelog(text: &str, new: &str, today: &str) -> Result<String, String> {
    let first = text.lines().find(|l| l.starts_with("## ")).ok_or("CHANGELOG.md has no version")?;
    let open = first.ends_with("(unreleased)");
    let heading = match new.strip_suffix(DEV) {
        // Still the same open section, under the number it will have.
        Some(next) if open => format!("## {next} (unreleased)"),
        Some(next) => format!("## {next} (unreleased)\n\n{first}"),
        None if open => format!("## {new} ({today})"),
        None => return Err(format!("CHANGELOG.md has no open section for {new}")),
    };
    Ok(text.replacen(first, &heading, 1))
}

/// The day in UTC, as 2027-01-31.
fn today() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400);
    date(days as i64)
}

/// Days since 1970 as a date (Howard Hinnant's `civil_from_days`, for days from 1970 on).
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

fn read(file: &str) -> Result<String, String> {
    std::fs::read_to_string(workspace_root().join(file)).map_err(|e| format!("{file}: {e}"))
}

fn write(file: &str, text: &str) -> Result<(), String> {
    std::fs::write(workspace_root().join(file), text).map_err(|e| format!("{file}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_three_numbers_with_or_without_dev() {
        assert!(valid("0.2.0") && valid("0.10.3-dev"));
        for bad in ["0.2", "v0.2.0", "0.2.0-beta", "0..1", "0.2.0.1", ""] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn only_the_workspaces_own_version_is_read() {
        assert_eq!(of_manifest("[a]\nversion = \"9.9.9\"\n[workspace.package]\nversion = \"0.2.0-dev\"\n").as_deref(), Some("0.2.0-dev"));
        assert_eq!(of_manifest("[workspace.package]\nedition = \"2024\"\n[b]\nversion = \"9.9.9\"\n"), None);
    }

    #[test]
    fn a_release_dates_the_open_section_and_dev_opens_the_next() {
        let open = "# C\n\n## 0.2.0 (unreleased)\n- a\n\n## 0.1.0 (2026-11-24)\n";
        let released = turn_changelog(open, "0.2.0", "2027-01-02").unwrap();
        assert_eq!(released, "# C\n\n## 0.2.0 (2027-01-02)\n- a\n\n## 0.1.0 (2026-11-24)\n");
        assert!(turn_changelog(&released, "0.2.1", "2027-01-03").is_err(), "nothing was written down for it");
        let next = turn_changelog(&released, "0.3.0-dev", "").unwrap();
        assert!(next.starts_with("# C\n\n## 0.3.0 (unreleased)\n\n## 0.2.0 (2027-01-02)\n- a"), "{next}");
        assert!(turn_changelog(open, "0.3.0-dev", "").unwrap().starts_with("# C\n\n## 0.3.0 (unreleased)\n- a"));
    }

    #[test]
    fn a_bundles_plist_gets_the_version_and_nothing_else_changes() {
        let plist = "<key>CFBundleName</key>\n  <string>1.0.0</string>\n<key>CFBundleShortVersionString</key>\n  <string>1.0.0</string>\n<key>CFBundleVersion</key>\n  <string>1.0.0</string>\n";
        let want = "<key>CFBundleName</key>\n  <string>1.0.0</string>\n<key>CFBundleShortVersionString</key>\n  <string>0.2.0</string>\n<key>CFBundleVersion</key>\n  <string>0.2.0</string>\n";
        assert_eq!(stamp(plist, "0.2.0"), want);
        assert_eq!(stamp(want, "0.2.0"), want);
    }

    #[test]
    fn days_are_dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(11_016), "2000-02-29");
        assert_eq!(date(20_819), "2027-01-01");
    }
}
