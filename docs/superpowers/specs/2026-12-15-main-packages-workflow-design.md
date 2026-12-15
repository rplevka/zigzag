# Main-branch packages workflow with Fedora RPM

Date: 2026-12-15
Status: proposed

## Intent

Every push to `main` builds Linux packages and publishes them to the
GitHub release for the version in `Cargo.toml`. A Fedora RPM is added
alongside the existing Linux tarball and is also attached to normal
`vX.Y.Z` releases. The person chose the current-version release
(option 2), accepting that this creates/updates the `vX.Y.Z` release
before the Mac release script would otherwise do so.

## Goals

- On `push` to `main` (and manual dispatch), build the Linux tarball and
  Fedora RPM for the `Cargo.toml` version.
- Publish both assets, plus their checksum files, to the `v<version>`
  GitHub release. Create the release/tag at the pushed commit when it
  does not exist; otherwise upload assets with `--clobber` without moving
  the existing tag or changing its notes.
- Add the RPM asset to the existing Linux release workflow too.
- Package a usable Fedora RPM: binaries, bundled fonts, desktop entry,
  AppStream metainfo, icons, licenses/notices, and a doc README.
- Keep the existing Linux tarball smoke tests.

## Non-goals

- No Windows/macOS/web packaging in the main-push workflow; their
  existing release workflows stay as they are.
- No automatic version bumping or release-note generation beyond using
  `packaging/releases/<version>.md` when present.
- No ARM or non-x86_64 RPM.

## Approaches

1. Rolling prerelease tag (e.g. `main`/`continuous`): avoids touching
   `vX.Y.Z`, but the person asked for the current version's release.
2. Current-version `v<Cargo.toml version>` release (chosen): matches
   option 2; assets are always on the version release. Accepted tradeoff:
   the Mac release script refuses to replace an existing tag/release.
3. Main pushes only upload workflow artifacts, RPM only on normal
   releases: least disruptive, but does not publish main builds.

## Design

### Workflows

- New `.github/workflows/main-packages.yml`:
  - `on: push: branches: [main]` plus `workflow_dispatch`.
  - Top-level `permissions: contents: read`; publish job has
    `contents: write`. Concurrency group prevents overlapping publishes.
  - `build` job (ubuntu:22.04 container, same dependencies and
    `cargo build --locked --release --features gui,ble --target
    x86_64-unknown-linux-gnu --bin zigzag-studio --bin zigzag --bin
    zigzag-mcp` as `linux-release.yml`, with `ZIGZAG_OFFICIAL_BUILD`):
    - resolves `version` from `Cargo.toml` and `tag = v<version>`;
    - runs `packaging/linux/package.sh source <version>` (tar.gz, smoke
      tests);
    - uploads the tarball/checksum and the three built binaries as
      artifacts.
  - `rpm` job (`needs: build`, `container: fedora:latest`):
    - installs `rpm-build` and minimal tools;
    - downloads the binaries artifact and checks out source/packaging;
    - runs `packaging/rpm/package.sh <source> <version> <bin-dir>`;
    - uploads `ZigZag-<version>-x86_64-fedora.rpm` and
      `SHA256SUMS-rpm.txt`.
  - `publish` job (`needs: [build, rpm]`, `runs-on: ubuntu-24.04`):
    - downloads both artifacts; verifies both checksum files;
    - checks out source for `packaging/releases/<version>.md`;
    - if `gh release view "$TAG"` succeeds, `gh release upload "$TAG"
      --clobber` the four assets;
    - otherwise creates the tag/release at `$GITHUB_SHA` with
      `gh release create "$TAG" --target "$GITHUB_SHA" --title
      "ZigZag <version>"` and notes from the release notes file if
      present, else a one-line automated-build note, uploading the four
      assets.
- `.github/workflows/linux-release.yml`:
  - build job also uploads the three binaries artifact;
  - new `rpm` job (same Fedora packaging step, source at the release tag);
  - publish job downloads RPM artifact too, verifies
    `SHA256SUMS-rpm.txt`, and uploads the RPM and its checksum alongside
    the tarball and `SHA256SUMS-linux.txt`.

### RPM packaging

- `packaging/rpm/zigzag.spec.in`: template substituted with version by
  `package.sh`. Metadata: `Name: zigzag`, `Version: <version>`,
  `Release: 1%{?dist}`, `Summary`, `License: Apache-2.0`,
  `ExclusiveArch: x86_64`, `URL: https://zigzag.diy/`.
- Files installed:
  - `/usr/bin/zigzag-studio`, `/usr/bin/zigzag`, `/usr/bin/zigzag-mcp`
  - `/usr/share/zigzag/fonts/` (`fonts.json` + `*.ttf`)
  - `/usr/share/applications/io.github.simpsoka.zigzag.desktop`
  - `/usr/share/metainfo/io.github.simpsoka.zigzag.metainfo.xml`
    (`@VERSION@`/`@DATE@` substituted)
  - `/usr/share/icons/hicolor/256x256/apps/io.github.simpsoka.zigzag.png`
  - `/usr/share/icons/hicolor/512x512/apps/io.github.simpsoka.zigzag.png`
  - `%license` LICENSE, NOTICE, THIRD-PARTY-NOTICES.md
  - `%doc` packaging/linux/README.txt
- `packaging/rpm/package.sh`: creates staging tree, runs `rpmbuild -bb`
  into a temp topdir, copies the resulting `.rpm` to
  `dist/ZigZag-<version>-x86_64-fedora.rpm`, writes
  `dist/SHA256SUMS-rpm.txt`, checks `rpm -qip` / `rpm -qlp` for the
  expected paths. Does not install the RPM.
- `src/svg.rs::bundled_font_dir`: also look in
  `/usr/share/zigzag/fonts` so the installed RPM finds its fonts.

### Asset names

- Existing: `ZigZag-<version>-x86_64-linux.tar.gz`,
  `SHA256SUMS-linux.txt`.
- New: `ZigZag-<version>-x86_64-fedora.rpm`, `SHA256SUMS-rpm.txt`.

## Testing

- Shellcheck-free bash `-n` syntax checks on packaging scripts locally.
- Local RPM syntax cannot run in this container (no rpmbuild/docker);
  workflow is validated by `actionlint` if available, YAML parse, and
  reviewing commands against Fedora rpmbuild behavior.
- `cargo test --features gui --bin zigzag-studio` for font-path change
  (existing tests; no network/font-dependent new behavior).
- GHA test after push: `workflow_dispatch`/push and verify release
  `v<version>` has all four assets and checksums verify.
