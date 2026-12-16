# Main-branch packages workflow with Fedora RPM Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build Linux tarball + Fedora RPM on every push to `main` and publish both to the `v<Cargo.toml version>` GitHub release; also add the RPM to normal Linux releases.

**Architecture:** Reuse Ubuntu 22.04 Linux binary build/package job; add a Fedora-container `rpmbuild` job consuming those binaries; publish both artifacts with `gh release create`/`upload`. Add a reusable RPM packaging script/spec and make the app find fonts at `/usr/share/zigzag/fonts`.

**Tech Stack:** GitHub Actions, Bash, rpmbuild (Fedora), existing Rust packaging, gh CLI.

**Spec:** `docs/superpowers/specs/2026-12-15-main-packages-workflow-design.md`

## Global Constraints

- Trigger main workflow on `push: branches: [main]` and `workflow_dispatch`.
- Release tag is `v<Cargo.toml version>`; existing release gets `gh release upload --clobber`; missing release is created at `$GITHUB_SHA`.
- Assets: existing `ZigZag-<version>-x86_64-linux.tar.gz` + `SHA256SUMS-linux.txt`, new `ZigZag-<version>-x86_64-fedora.rpm` + `SHA256SUMS-rpm.txt`.
- `ZIGZAG_OFFICIAL_BUILD` is `1` only when repository is `simpsoka/zigzag`.
- No Windows/macOS/web packaging changes.

## Review Focus

1. Push when `v<version>` release does not exist: workflow creates tag/release at pushed commit with assets.
2. Push when release already exists: assets replaced with `--clobber`, tag not moved, notes untouched.
3. RPM job fails if binaries artifact missing or `rpmbuild` produces no expected RPM.
4. Existing Linux release/manual dispatch still builds/publishes tarball when RPM job succeeds.
5. Installed RPM finds bundled fonts via `/usr/share/zigzag/fonts`.

---

### Task 1: RPM packaging and font lookup

**Files:**
- Create: `packaging/rpm/zigzag.spec.in`
- Create: `packaging/rpm/package.sh`
- Modify: `src/svg.rs` (font lookup)
- Test: unit test in `src/svg.rs`; `bash -n`; RPM metadata check in script

**Interfaces:**
- Produces: `bash packaging/rpm/package.sh <source checkout> <version> <binary dir>` writing `source/dist/ZigZag-<version>-x86_64-fedora.rpm` and `SHA256SUMS-rpm.txt`.
- Consumes: binaries `zigzag-studio`, `zigzag`, `zigzag-mcp` in `<binary dir>`; source assets fonts, licenses, icons; packaging/linux desktop/metainfo/README.

- [ ] **Step 1: Add failing font-path test**

In `src/svg.rs` tests, add a test that a helper `bundled_font_places(Path::new("/usr/bin/zigzag"))` includes `/usr/share/zigzag/fonts`. Currently helper doesn't exist; implement minimal helper after test fails.

- [ ] **Step 2: Implement font lookup helper**

Extract candidate list into `fn bundled_font_places(exe: &Path) -> Vec<PathBuf>` including exe-relative `../Resources/fonts`, `fonts`, and `/usr/share/zigzag/fonts`; `bundled_font_dir` uses it plus debug source path and `ZIGZAG_FONT_DIR`.

- [ ] **Step 3: Add spec and script**

`zigzag.spec.in`: rpmbuild spec with `Name: zigzag`, `Version: @VERSION@`, `Release: 1%{?dist}`, `ExclusiveArch: x86_64`, `License: Apache-2.0`, `Requires: hicolor-icon-theme`, `%install` copies `%{zigzag_stage}` into buildroot, `%files` includes binaries under `%{_bindir}`, fonts at `%{_datadir}/zigzag/fonts`, desktop/metainfo/icons, `%license` LICENSE/NOTICE/THIRD-PARTY-NOTICES.md, `%doc` README.txt; `%changelog` dated `@DATE@`.

`package.sh`: validate args/version/x86_64; stage files:
- `/usr/bin/{zigzag-studio,zigzag,zigzag-mcp}`
- `/usr/share/zigzag/fonts/{fonts.json,*.ttf}`
- `/usr/share/applications/io.github.simpsoka.zigzag.desktop`
- `/usr/share/metainfo/io.github.simpsoka.zigzag.metainfo.xml` (substitute `@VERSION@`/`@DATE@`)
- `/usr/share/icons/hicolor/256x256/apps/io.github.simpsoka.zigzag.png` (src/studio/AppIcon-256.png)
- `/usr/share/icons/hicolor/512x512/apps/io.github.simpsoka.zigzag.png` (packaging/linux/AppIcon-512.png)
- `/usr/share/licenses/zigzag/{LICENSE,NOTICE,THIRD-PARTY-NOTICES.md}`
- `/usr/share/doc/zigzag/README.txt` (packaging/linux/README.txt)
Run `rpmbuild -bb --define "_topdir $topdir" --define "zigzag_stage $stage"`; copy RPM to `dist/ZigZag-<version>-x86_64-fedora.rpm`; write/verify `SHA256SUMS-rpm.txt`; verify with `rpm -qip` metadata (Name zigzag, Version, x86_64) and `rpm -qlp` required paths.

- [ ] **Step 4: Verify**

Run in container: `bash -n packaging/rpm/package.sh packaging/linux/package.sh`; `cargo test --features gui --bin zigzag-studio svg::tests::` (font test). Note local container lacks rpmbuild; script logic reviewed and GHA Fedora job exercises it.

- [ ] **Step 5: Commit**

```bash
git add packaging/rpm/zigzag.spec.in packaging/rpm/package.sh src/svg.rs
git commit -m "feat: package Fedora RPM"
```

---

### Task 2: Main packages workflow

**Files:**
- Create: `.github/workflows/main-packages.yml`
- Test: YAML parse; static review vs `linux-release.yml`

**Interfaces:**
- Consumes: `packaging/linux/package.sh`, `packaging/rpm/package.sh`.
- Produces: GitHub release `v<Cargo.toml version>` assets on push `main`.

- [ ] **Step 1: Write workflow**

Triggers `push` branches `main`, `workflow_dispatch`. `permissions: contents: read`; concurrency group `main-packages`, cancel false. Jobs:
- `build` on `ubuntu-24.04`, `container: ubuntu:22.04`, same apt deps as linux-release; checkout source at the repo root; read version from `Cargo.toml`; install Rust + cache; build `--locked --release --features gui,ble --target x86_64-unknown-linux-gnu --bin zigzag-studio --bin zigzag --bin zigzag-mcp` with `ZIGZAG_OFFICIAL_BUILD`; run `bash packaging/linux/package.sh . "$VERSION"`; upload `dist/ZigZag-${version}-x86_64-linux.tar.gz` + `dist/SHA256SUMS-linux.txt` artifact and `target/x86_64-unknown-linux-gnu/release/{zigzag-studio,zigzag,zigzag-mcp}` binaries artifact.
- `rpm` on `ubuntu-24.04`, `container: fedora:latest`, `needs: build`: `dnf install -y rpm-build`; checkout source; download binaries artifact to `bin`; run `bash packaging/rpm/package.sh . "$VERSION" bin`; upload RPM+checksum artifact.
- `publish` on `ubuntu-24.04`, `needs: [build, rpm]`, `permissions: contents: write`: download both assets artifacts to `dist`; `sha256sum --check` both; checkout source for notes; `TAG=v$VERSION`; if `gh release view "$TAG"` succeeds `gh release upload "$TAG" --clobber` four assets; else determine if tag exists with `gh api repos/$GH_REPO/git/ref/tags/$TAG`, create with `gh release create "$TAG" --title "ZigZag $VERSION"` + `--target "$GITHUB_SHA"` when tag absent + `--notes-file packaging/releases/$VERSION.md` when present else `--notes "Automated build from main ($GITHUB_SHA)."` and upload assets.

- [ ] **Step 2: Validate YAML and shell snippets**

Run Python YAML parse (`python3 -c 'import yaml; yaml.safe_load(open(...))'`; use installed parser or Ruby if PyYAML absent). Check embedded `run` scripts with `bash -n` using extracted script blocks. Verify action versions match existing workflows.

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/main-packages.yml
git commit -m "ci: build and publish packages from main"
```

---

### Task 3: Add RPM to Linux release workflow and docs

**Files:**
- Modify: `.github/workflows/linux-release.yml`
- Modify: `README.md` (Linux download note; optional brief Fedora RPM mention)
- Modify: `docs/agents.md` if needed? no.

**Interfaces:**
- Consumes: Task 1 packaging/RPM script, Task 2 workflow pattern.
- Produces: normal Linux release also attaches RPM + `SHA256SUMS-rpm.txt`.

- [ ] **Step 1: Extend linux-release.yml**

Build job uploads binaries artifact (`ZigZag-${version}-binaries-linux`). Add `rpm` job matching Task 2 Fedora step, with checkout packaging at workflow revision and tagged source at `source`; uses `packaging/rpm/package.sh source "$VERSION" bin`; uploads RPM artifact. Update `publish` job `needs: [build, rpm]`, downloads both artifacts to `dist`, checks both checksum files, uploads four assets.

- [ ] **Step 2: Update docs**

README Linux section: note Fedora RPM asset `ZigZag-<version>-x86_64-fedora.rpm` is also attached to releases (install with `sudo dnf install ./ZigZag-<version>-x86_64-fedora.rpm`). Keep existing text.

- [ ] **Step 3: Validate YAML/scripts and check diff**

Parse both workflow YAML; `bash -n` packaging scripts; `git diff --check`.

- [ ] **Step 4: Commit**

```bash
git add .github/workflows/linux-release.yml README.md
git commit -m "ci: publish Fedora RPM with Linux releases"
```

---

## Self-Review

- Spec coverage: push-main workflow create/update release (Task 2), Fedora RPM (Task 1), RPM in existing release workflow (Task 3), font path (Task 1), docs (Task 3).
- Review Focus: missing/existing release handling in publish script (Task 2); RPM validation in script (Task 1); Linux release regression in workflow diff (Task 3); font-path unit test (Task 1).
- Local verification limits: no rpmbuild/docker/actionlint in container; YAML/bash checks + logic review; Fedora job validates rpmbuild in GHA.
