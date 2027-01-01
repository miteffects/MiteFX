//! The suite's version as the editors show it.

/// "0.2.0" in a release. Between releases "0.3-dev a47d86c" (short: the presets begin right after it): the commit it was built from comes
/// from `cargo xtask` (`MITEFX_BUILD`), with a `+` if something was not committed.
pub fn version_label() -> String {
    label(env!("CARGO_PKG_VERSION"), option_env!("MITEFX_BUILD"))
}

fn label(version: &str, build: Option<&str>) -> String {
    match build {
        Some(build) if version.ends_with("-dev") && !build.is_empty() => format!("{} {build}", version.replace(".0-dev", "-dev")),
        _ => version.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::label;

    #[test]
    fn only_a_build_between_releases_names_its_commit() {
        assert_eq!(label("0.2.0", Some("a47d86c")), "0.2.0");
        assert_eq!(label("0.3.0-dev", Some("a47d86c+")), "0.3-dev a47d86c+");
        assert_eq!(label("0.3.1-dev", Some("a47d86c")), "0.3.1-dev a47d86c");
        assert_eq!(label("0.3.0-dev", None), "0.3.0-dev");
        assert_eq!(label("0.3.0-dev", Some("")), "0.3.0-dev");
    }
}
