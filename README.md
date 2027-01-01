# MiteFX

Free, open-source audio plugins: 19 of them, VST3 and CLAP, for Windows, macOS and Linux.

**Website and downloads:** https://miteffects.github.io/MiteFX/ · **Releases:** [latest](https://github.com/miteffects/MiteFX/releases/latest)

| Mixing | Dynamics | Space and time | Tools |
|---|---|---|---|
| Mite EQ | Mite Comp | Mite Verb | Mite Pitch |
| Mite Sat | Mite Limit | Mite Delay | Mite Tuner |
| Mite Shape | Mite Multiband | Mite Mod | Mite Analyzer |
| Mite Double | Mite Gate | | Mite Gain |
| Mite Tape | Mite DeEss | | Mite Kit |
| | Mite DeNoise | | |

This is an early release. What changed in each version: [`CHANGELOG.md`](CHANGELOG.md).

## Build

Rust (stable). Every plugin is a crate under `plugins/`; package names use underscores.

```bash
cargo test --workspace                       # every test
cargo xtask bundle mite_sat --release        # CLAP + VST3 into target/bundled/
cargo xtask install mite_sat                 # release bundle, copied into ~/.clap and ~/.vst3
cargo run -p mite_sat --example preview      # the editor in a standalone window
```

On Linux the editors need the X11/XCB development packages (see `.github/workflows/ci.yml`).

How the project is put together: [`BLUEPRINT.md`](BLUEPRINT.md); measurements against commercial
plugins: [`docs/compare/`](docs/compare/).

## Releases

All plugins share one version, in `Cargo.toml`. Between releases it ends in `-dev`, and the plugins'
windows then name the commit too (`0.2.0-dev a47d86c`; a `+` means changes that were not committed).
0.x.0 brings features or changes how existing projects sound, 0.x.y only fixes.

A push to `main` is tested on Linux only and publishes nothing. The rest is started by hand, on the
platforms you choose (GitHub: Actions → pick the workflow → Run workflow; or with `gh`). A release:

```bash
cargo xtask version 0.2.0        # sets the version and dates the changelog; commit and push that
gh workflow run release.yml -f windows=true -f macos=false -f linux=true                # build and publish
gh workflow run release.yml --ref v0.2.0 -f windows=false -f macos=true -f linux=false   # then macOS, from the same commit
cargo xtask version 0.3.0-dev    # opens the next version; commit and push that
```

A published file is never replaced: a fix is a new version. The website serves a release once it has
every platform's files. Without publishing:

```bash
gh workflow run ci.yml -f windows=true -f macos=false -f linux=false                    # tests and validators
gh workflow run release.yml -f windows=true -f macos=false -f linux=false -f publish=false   # build only
```

A release packs installers (Windows Setup.exe, macOS .pkg, Linux install.sh and .deb; `packaging/`);
its notes are `packaging/RELEASE_NOTES.md` and the version's section of the changelog. The website in
`site/` is deployed with GitHub Pages (`.github/workflows/pages.yml`).

## License

GPL-3.0-or-later (see [`LICENSE`](LICENSE)). The Manrope font is under the SIL Open Font License.
Mite Organ's console measurements are Kon Zissis's compilation, by way of
[RF-Organ](https://github.com/kalexis1994/RF-Organ) (GPL-2.0-or-later).
VST is a trademark of Steinberg Media Technologies GmbH.
