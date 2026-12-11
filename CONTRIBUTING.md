# Contributing to Tsukiyo

Thanks for helping. Bug reports, source compatibility reports, fixes and features are all welcome.

## Before you start

- **Bugs:** open an issue with the bug template. Include your distro, how you run Tsukiyo (AppImage or source), the source and series if it's source-specific, and the file from **Settings → Data → Export diagnostics** (it removes cookie, token and password lines).
- **Features and bigger changes:** open an issue first so we can agree on the approach before you write code.
- **Security problems:** don't open a public issue. See [SECURITY.md](SECURITY.md).

## Development setup

You need Rust (stable, edition 2024) and the development packages for GTK 4 (≥ 4.12), libadwaita (≥ 1.5), WebKitGTK 6.0 and libarchive.

| Distro | Packages |
|---|---|
| Arch | `gtk4 libadwaita webkitgtk-6.0 libarchive` |
| Fedora | `gtk4-devel libadwaita-devel webkitgtk6.0-devel libarchive-devel` |
| Debian / Ubuntu 24.04+ | `libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libarchive-dev` |

```bash
git clone https://github.com/FelipeCalderaro/Tsukiyo.git
cd Tsukiyo
scripts/download-backend.sh   # pinned, checksum-verified Suwayomi Server + JRE into runtime/
cargo run                     # run from source
cargo test                    # unit tests
```

Useful while developing:

- `scripts/run-backend.sh` keeps one backend running across app restarts.
- Tsukiyo is a single-instance app. To run a dev build next to an installed copy, use a private D-Bus session: `dbus-run-session -- target/debug/tsukiyo`.
- Debug builds have automation hooks, listed above `debug_hooks` in `src/main.rs`. For example, `MD_TAB=browse`, `MD_MANGA=<id>`, `MD_READ=<manga>:<chapter>` and `MD_SHOTS=<dir>` (a window screenshot every 3 s).
- Tests that need a running backend are `#[ignore]`d. Run them with `cargo test -- --ignored` while `scripts/run-backend.sh` is running.

## Where things live

- `src/`: one crate, one file per screen (`library.rs`, `details.rs`, `reader.rs`, …). `main.rs` holds shared helpers.
- `resources/style.css`: the whole stylesheet. Colours come from tokens in `src/theme.rs`.
- `resources/reader/`: the ebook reader bridge to the vendored foliate-js.
- `packaging/appimage/`: AppImage build.
- `docs/SPEC.md`: what the app does and why, including design decisions (ADRs). Update it when behaviour changes.

## Design

The interface follows the **Quiet Atelier** design system: warm matte surfaces, one Prussian-blue accent, hairlines instead of boxes, and 120–200 ms fades. The rules are in `resources/style.css` and in §28 of `docs/SPEC.md`. In short:

- Spacing on a 4 px scale (4, 8, 12, 16, 24, 32, 48). Page margins go through `page_margins()`: 32 px, or 16 px on narrow windows.
- Corners: 3 px for covers, 6 px for chips and badges, 8 px for buttons and fields, 12 px for cards and popovers.
- Use the colour tokens (`@qa_text`, `@qa_accent`, …), never hex values in widgets.
- One primary (`suggested-action`) button per view. Destructive buttons use the soft style and ask for confirmation.
- Icon-only buttons need a tooltip and an accessible label.
- Check new UI at 400 px wide as well as on a full-size window.

## Code style

- Keep changes small and focused. Reuse the helpers in `main.rs` before adding new ones, and avoid new dependencies unless they clearly pay for themselves.
- Match the surrounding code. The project uses long lines and doesn't run `rustfmt`, so don't reformat files you're only touching in one place.
- Comments explain *why*, not what.
- Add a unit test for non-trivial logic, such as parsers, progress maths and filters.
- `cargo build` and `cargo test` must pass with no warnings.

## Pull requests

1. Fork the repo, create a branch from `main` (`fix/webtoon-read-state`, `feat/opds-feeds`) and commit there.
2. Write commit messages in the imperative mood, with a short summary line (`Mark webtoon chapters read at the end of the strip`) and a body that explains why when it isn't obvious.
3. Run `cargo build` and `cargo test`. For UI changes, include before/after screenshots in the PR.
4. Update `docs/SPEC.md` and `README.md` if behaviour or setup changes.
5. Open the PR and fill in the template. Keep one topic per PR.

PRs are merged once CI passes and a maintainer approves.

## Releasing (maintainers)

1. Move the `[Unreleased]` notes in `CHANGELOG.md` under the new version.
2. Either push a tag (`git tag v0.2.0 && git push origin v0.2.0`), or publish a release on GitHub with a new `v0.2.0` tag. Either way, the tag starts the **Release** workflow. You don't need to bump `Cargo.toml` first: the tag sets the version.
3. The workflow sets the version in `Cargo.toml` and `Cargo.lock` from the tag (`scripts/set-version.sh`), runs the tests, builds the AppImage on Ubuntu 24.04, and attaches the AppImage and its SHA-256 to the tag's release. If the release doesn't exist yet, it creates one with generated notes. Tags with a suffix (`v0.2.0-rc1`) become pre-releases.
   It then commits the new version to `main`. If `main` only accepts pull requests, it pushes a `release/version-X.Y.Z` branch and opens a pull request for it instead, or, when Actions can't open one, links to it in the run's warnings.
4. If a run fails, fix the cause on `main`, then go to **Actions → Release → Run workflow** and enter the tag. That rebuilds the tag and attaches the files to its existing release.

Extension compatibility reports (`*-report.md`) name the sources tested. They are git-ignored, so keep them local.

## License

Tsukiyo is licensed under [GPL-3.0-or-later](LICENSE). By contributing, you agree that your contributions are licensed under the same terms. Bundled third-party components are listed in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md). Add an entry there if you vendor something new.
