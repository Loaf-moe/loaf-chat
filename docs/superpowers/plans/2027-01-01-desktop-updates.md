# Desktop Updates and the Rust Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Rust desktop app finds a newer release and gets onto it on macOS, AppImage and Flatpak, and a tag on `rust` builds, signs and publishes that release to get.loaf.moe.

**Architecture:** One `Entity<gpui_updater::Updater>` built at startup from whichever backend the running build has (Sparkle driver, the crate's engine for an AppImage, our Flatpak portal driver), or nothing for an unstamped build. The shell maps its status into a small notice enum and draws the title bar button, its popover and the failure banner. The release is bash `mise` tasks plus one Rust binary that writes the feeds.

**Tech Stack:** `gpui-updater-pre` 0.5.4, `gpui-updater-sparkle` 0.5.4, `gpui-updater-release` 0.5.4 (library), `ashpd` 0.13 (`flatpak` feature), Sparkle 2.10.0, appimagetool, flatpak-builder, GitHub Actions.

**Spec:** `docs/superpowers/specs/2027-01-01-desktop-updates-design.md`

## Global Constraints

- Feed: `https://get.loaf.moe/appcast.xml`. Sparkle public key: the contents of `tool/release/keys/sparkle.pub` (copied from `origin/main`).
- A build without `LOAF_VERSION` at compile time has no updater and shows no update button.
- Features under `features/` draw only with `ui/` components. All on-screen text lives in `messages.rs`. No emoji in Loaf's copy.
- Errors are typed; a banner is chosen by `ErrorKind` and by which step failed, never by an error's text.
- Workspace lints: no `unwrap`/`expect`/`panic`, float arithmetic or `as` casts outside tests.
- Dependencies are pinned exactly (`=0.5.4`) with a comment that the version was read. Before Task 1, read `gpui-updater-pre` and `gpui-updater-sparkle` in full, and of `gpui-updater-core` the engine, `source/appcast*`, `verify.rs`, `http.rs`, `install/{mod,linux,ownership,stage_dir}.rs` and `staging.rs`.
- Every runnable step is a `mise` task; the workflow only calls `mise run`. `ci.yml` is not touched.
- No secret is ever read, printed or written by the agent. Scripts take secrets from the environment, unset them before anything downloaded runs, and delete any file they wrote one to.
- No tests of constants: no test asserts a label against its own literal.
- Run tools through `mise exec --`. Single tests while working; `mise run check` once before handing back.
- The debug Mac build shares its bundle id and data with the installed Loaf Chat: `pgrep -lf "Loaf Chat"` before running any bundle, never both.
- Commit trailer: `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.

## Review Focus

- A release whose feed entry is the running version or older: no button, no banner (Task 2).
- The Flatpak portal signals `UpdateAvailable` twice for one commit while an install runs: one install, one notice (Task 3).
- The version cannot be read from the feed under Flatpak: the update installs, and the notice appears when a later read succeeds (Task 3).
- "restart to update" pressed during a call: the call is left before the relaunch (Task 5).
- A banner dismissed for 0.2.1 does not return at the next hourly check; one for 0.2.2 does show (Task 5).

---

## File Structure

| Path | Responsibility |
|---|---|
| `crates/loaf-desktop/src/updates.rs` | `ReleaseVersion`, `UpdateBackend`, `build_updater`, the hourly check for the engine |
| `crates/loaf-desktop/src/updates/notice.rs` | `UpdateNotice`, `UpdateFailure`: what the shell shows for a status |
| `crates/loaf-desktop/src/updates/flatpak.rs` | `FlatpakDriver`, the `UpdatePortal` trait |
| `crates/loaf-desktop/src/updates/flatpak/portal.rs` | `UpdatePortal` over `ashpd` (Linux only) |
| `crates/loaf-desktop/src/features/shell/update_button.rs` | The title bar button and its popover |
| `crates/loaf-desktop/src/features/shell/update_banner.rs` | The failure banner, once per version |
| `crates/loaf-release/` | Binary `loaf-release`: writes `appcast.xml` and `latest.json` |
| `tool/release/*.sh`, `tool/release/keys/` | Release steps and public keys |
| `crates/loaf-desktop/macos/Loaf Chat.entitlements` | Hardened runtime entitlements |
| `crates/loaf-desktop/linux/moe.loaf.chat.{yml,metainfo.xml,svg}` | Flatpak manifest and its files |
| `.github/workflows/release.yml` | The tag workflow |

---

### Task 1: The release stamp and which backend a build has

**Files:**
- Modify: `crates/loaf-desktop/Cargo.toml`, `crates/loaf-desktop/src/lib.rs`
- Create: `crates/loaf-desktop/src/updates.rs`

**Interfaces:**
- Produces:
  - `pub struct ReleaseVersion(semver::Version)` with `ReleaseVersion::stamped() -> Option<Self>` (reads `option_env!("LOAF_VERSION")`) and `impl FromStr`.
  - `pub struct Surroundings { pub release: Option<ReleaseVersion>, pub sparkle_embedded: bool, pub flatpak_id: Option<String>, pub appimage: Option<PathBuf> }` with `Surroundings::read() -> Self`.
  - `pub enum UpdateBackend { Sparkle, Flatpak, AppImage { file: PathBuf } }` with `UpdateBackend::for_build(&Surroundings) -> Option<(ReleaseVersion, Self)>`.

- [ ] **Step 1: Add the dependencies.** `gpui-updater = { package = "gpui-updater-pre", version = "=0.5.4" }`, `gpui-updater-sparkle = "=0.5.4"` (macOS target), `semver = "1"`, and `"flatpak"` in `ashpd`'s features. Run `mise exec -- cargo check -p loaf-desktop`; expected: builds.

- [ ] **Step 2: Write the failing tests** in `updates.rs` (`unit_tests`), one per row of the spec's table:

```rust
#[test] fn an_unstamped_build_has_no_backend()            // release: None, appimage: Some(..) => None
#[test] fn a_mac_bundle_with_sparkle_uses_sparkle()       // sparkle_embedded => Some((v, Sparkle))
#[test] fn a_flatpak_uses_the_portal()                    // flatpak_id: Some("moe.loaf.chat") => Flatpak
#[test] fn a_flatpak_wins_over_an_appimage_variable()     // both set => Flatpak
#[test] fn an_appimage_replaces_its_own_file()            // appimage: Some("/x/Loaf.AppImage") => AppImage { file }
#[test] fn a_stamped_build_run_bare_has_no_backend()      // release only => None
#[test] fn a_stamp_that_is_no_version_is_refused()        // "0.2".parse::<ReleaseVersion>() is Err
```

- [ ] **Step 3: Run** `mise exec -- cargo nextest run -p loaf-desktop updates::` and see them fail to compile.
- [ ] **Step 4: Implement** the three types. `sparkle_embedded` is whether `<bundle>/Contents/Frameworks/Sparkle.framework` exists beside the running executable; `Surroundings::read` is the only code that touches the environment.
- [ ] **Step 5: Run the tests; expected: pass.**
- [ ] **Step 6: Commit** `feat(desktop): a release build knows its version and how it updates`.

### Task 2: What the shell shows for a status

**Files:**
- Create: `crates/loaf-desktop/src/updates/notice.rs`
- Modify: `crates/loaf-desktop/src/messages.rs`

**Interfaces:**
- Consumes: `UpdateBackend` (Task 1); `gpui_updater::{UpdateStatus, ErrorKind}`.
- Produces:
  - `pub enum UpdateNotice { Downloading { version: Version, progress: DownloadProgress }, Ready { version: Version }, ThroughFlatpak { version: Version } }`
  - `pub enum DownloadProgress { Known { arrived: u32, expected: u32 }, Unknown }`
  - `pub enum UpdateFailure { NotVerified, FolderNotWritable, NotInstalled, FlatpakFailed }` with `title(&self, version: &Version) -> String` and `body(&self) -> &'static str` in `messages.rs`.
  - `UpdateNotice::of(backend: &UpdateBackend, status: &UpdateStatus, available: Option<&Version>) -> Option<Self>`
  - `UpdateFailure::of(backend: &UpdateBackend, status: &UpdateStatus, step: FailedStep) -> Option<Self>` with `pub enum FailedStep { Downloading, Restarting }`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test] fn checking_and_up_to_date_show_nothing()
#[test] fn a_download_of_known_size_shows_its_share()        // Downloading{downloaded: 42, total: Some(100)} => Known{42,100}
#[test] fn a_sparkle_download_has_no_share()                 // total: None => Unknown
#[test] fn installing_still_reads_as_downloading()           // Installing => Downloading{Unknown} with the available version
#[test] fn a_staged_update_is_ready()
#[test] fn an_update_flatpak_holds_back_goes_through_flatpak() // (Flatpak, Available(v)) => ThroughFlatpak
#[test] fn an_available_update_elsewhere_shows_nothing_yet() // (AppImage, Available(v)) => None: the download starts at once
#[test] fn a_network_failure_is_silent()                     // Errored(Network) => UpdateFailure::of is None
#[test] fn a_bad_signature_is_not_verified()                 // Errored(Verification) => NotVerified
#[test] fn an_unwritable_folder_says_so()                    // (AppImage, Errored(Permission | Location)) => FolderNotWritable
#[test] fn a_failed_restart_is_not_installed()               // any non-network kind with FailedStep::Restarting => NotInstalled
#[test] fn a_flatpak_failure_is_flatpaks()                   // (Flatpak, Errored(Install)) => FlatpakFailed
```

- [ ] **Step 2: Run; expected: fail to compile.**
- [ ] **Step 3: Implement.** Kinds with no row of their own (`Metadata`, `Unsupported`, `Cancelled`, `Other`) are silent while downloading and `NotInstalled` while restarting. Copy, exactly:

| Failure | Title | Body |
|---|---|---|
| `NotVerified` | `couldn't verify loaf {version}` | `The download didn't match its signature, so loaf didn't install it.` |
| `FolderNotWritable` | `couldn't download loaf {version}` | `loaf can't write to the folder its AppImage is in.` |
| `NotInstalled` | `couldn't install loaf {version}` | `loaf will try again the next time it quits.` |
| `FlatpakFailed` | `couldn't install loaf {version}` | `Flatpak reported an error installing it.` |

Popover copy in `messages.rs`: `loaf {version}`, `downloading`, `{n}%`, `loaf {version} is ready`, `restart to update`, `loaf {version} is available`, and `loaf is installed with Flatpak. Use ` + code `flatpak update` + ` to update it.` Tooltips/labels: `update downloading`, `update ready`, `update available`.

- [ ] **Step 4: Run; expected: pass.**
- [ ] **Step 5: Commit** `feat(desktop): an update's status reads as what the shell shows`.

### Task 3: The Flatpak driver

**Files:**
- Create: `crates/loaf-desktop/src/updates/flatpak.rs`, `crates/loaf-desktop/src/updates/flatpak/portal.rs`

**Interfaces:**
- Consumes: `gpui_updater::{UpdateDriver, DriverEvents, DriverEvent, UpdateError, ErrorKind, Release}`.
- Produces:
  - `pub trait UpdatePortal: 'static { fn commits(&self) -> BoxStream<'static, Commits>; fn install(&self) -> BoxStream<'static, InstallStep>; fn relaunch(&self) -> BoxFuture<'static, Result<(), PortalFailure>>; }`
  - `pub struct Commits { pub running: String, pub local: String, pub remote: String }`
  - `pub enum InstallStep { Running { percent: u32 }, Done, Refused, Failed(PortalFailure) }` (`Refused` is `org.freedesktop.DBus.Error.NotSupported`).
  - `pub struct PortalFailure { pub step: &'static str, pub text: String }` with `From<ashpd::Error>` built in `portal.rs`.
  - `pub struct FlatpakDriver<P, F>` with `FlatpakDriver::new(portal: P, read_version: F, spawner: BackgroundExecutor)` where `F: Fn() -> BoxFuture<'static, Option<Version>>` reads the newest version from the feed; `impl UpdateDriver`.
  - `portal::connect() -> impl Future<Output = Option<AshpdPortal>>`: `None` when nothing answers as the portal (`platform::portal::is_missing`) or its version is below 2.

- [ ] **Step 1: Write the failing tests** against a fake `UpdatePortal` fed from channels, collecting `DriverEvent`s through `DriverEvents::new`:

```rust
#[test] fn an_update_the_system_installed_is_ready()          // local != running => ReadyToRelaunch(version)
#[test] fn a_newer_remote_is_installed_and_then_ready()       // Found, Downloading{40,Some(100)}, ReadyToRelaunch
#[test] fn a_refused_install_stays_available()                // Found, then Settled; no Failed
#[test] fn a_failed_install_reports_flatpaks_error()          // Failed(kind Install, message has the portal's text)
#[test] fn a_second_signal_mid_install_starts_nothing()       // install() called once
#[test] fn an_unreadable_version_waits_for_the_next_signal()  // read_version None => no Found yet; next Commits with Some => Found
#[test] fn the_same_commits_everywhere_report_nothing()
#[test] fn relaunch_asks_the_portal_for_the_latest_version()
```

- [ ] **Step 2: Run; expected: fail to compile.**
- [ ] **Step 3: Implement `FlatpakDriver`.** `check`, `install` and `cancel` do nothing: the portal keeps its own schedule and the driver installs as soon as it finds. The `Release` it reports carries the version; its asset fields are placeholders the UI never reads (`Updater::available` documents this for drivers).
- [ ] **Step 4: Implement `portal.rs`** (`cfg(target_os = "linux")`): `Flatpak::new`, `create_update_monitor`, `receive_update_available`, `update(None, ..)` with `receive_progress`, and `spawn` with `SpawnFlags::LatestVersion` running `/app/bin/loaf-desktop`. It is thin and has no unit tests; Task 9 proves it on the Linux machine.
- [ ] **Step 5: Run the tests; expected: pass.** On the Mac the `portal.rs` half is checked by the Linux Docker image (`loaf-native-linux:dev`, `--build-jobs 1`): `cargo check -p loaf-desktop`.
- [ ] **Step 6: Commit** `feat(desktop): Flatpak installs an update through its portal`.

### Task 4: Building the updater

**Files:**
- Modify: `crates/loaf-desktop/src/updates.rs`, `crates/loaf-desktop/src/startup.rs`
- Test: `crates/loaf-desktop/tests/integration/updates.rs` (add to `main.rs`)

**Interfaces:**
- Consumes: Tasks 1 and 3.
- Produces:
  - `pub const FEED_URL: &str`, `pub const SPARKLE_PUBLIC_KEY: &str` (`include_str!` of `tool/release/keys/sparkle.pub`, trimmed).
  - `pub struct Updates { pub updater: Entity<Updater>, pub backend: UpdateBackend }`, `impl Global`, set only when a backend exists.
  - `pub fn install(cx: &mut App)`: reads `Surroundings`, builds the entity, sets the global.
  - `pub fn engine_updater(feed: &str, key: &str, current: &ReleaseVersion, file: &Path, cx: &mut App) -> Entity<Updater>` (public for the integration test).

- [ ] **Step 1: Copy `tool/release/keys/sparkle.pub`** from `origin/main` (`git show origin/main:tool/release/keys/sparkle.pub`).
- [ ] **Step 2: Write the failing integration tests.** A test Sparkle key (`gpui_updater_release::SparkleKey::generate()`, a dev-dependency) signs a stand-in AppImage; wiremock serves an appcast with one `sparkle:os="linux"` enclosure; `engine_updater` runs with `install_root` a temp file.

```rust
#[gpui::test] async fn a_signed_newer_appimage_replaces_the_file()  // after check + download_and_install_on_quit + quit hook: file bytes == new
#[gpui::test] async fn a_badly_signed_appimage_leaves_the_file()    // status Errored(kind Verification); file bytes unchanged
#[gpui::test] async fn the_same_version_downloads_nothing()         // status UpToDate; no GET of the enclosure
```

If the engine refuses `http://127.0.0.1` (it is HTTPS-only for real hosts), read `HttpOptions` for its loopback rule before writing the server side; do not weaken the production configuration to make the test pass.

- [ ] **Step 3: Run; expected: fail to compile.**
- [ ] **Step 4: Implement `engine_updater`:** `AppcastSource::new(feed).os("linux")`, `EngineConfig::new(version).ed25519_public_key(key).install_root(file)`, `Verification::Strict`. An observer starts `download_and_install_on_quit` when the status becomes `Available`. A task checks at once and then every hour, skipping while `Staged`.
- [ ] **Step 5: Implement `install`:** Sparkle through `SparkleDriver::load(SparkleOptions::new().staged_updates(StagedUpdatePolicy::HostRelaunches))` (a load error is logged and means no updater); Flatpak through `portal::connect` and `FlatpakDriver`, whose `read_version` is an `UpdateEngine::check` on the same feed; AppImage through `engine_updater`. Call it from `startup.rs` beside the other globals.
- [ ] **Step 6: Run the tests; expected: pass.**
- [ ] **Step 7: Commit** `feat(desktop): the app starts its updater`.

### Task 5: The title bar button, its popover and the banner

**Files:**
- Create: `crates/loaf-desktop/src/features/shell/update_button.rs`, `crates/loaf-desktop/src/features/shell/update_banner.rs`
- Modify: `crates/loaf-desktop/src/features/shell.rs`, `crates/loaf-desktop/src/ui/icon.rs`, `crates/loaf-desktop/src/ui/window_chrome.rs`, `crates/loaf-desktop/src/quit.rs`
- Test: `crates/loaf-desktop/tests/integration/updates.rs`

**Interfaces:**
- Consumes: `Updates` global, `UpdateNotice`, `UpdateFailure`, `FailedStep`.
- Produces:
  - `IconName::RefreshCw` (Lucide `refresh-cw`).
  - `TitleBarRow::trailing(self, control: impl IntoElement) -> Self`: a control at the row's end, placed as the Updates wires place the update button on each platform.
  - `pub struct UpdateButton` (an entity: it holds whether its popover is open and observes the updater). It renders nothing when `Updates` is unset or `UpdateNotice::of` is `None`.
  - `pub struct UpdateBanner` (an entity): the failure banner in the main pane's `BannerSlot`, remembering the version it was dismissed for.
  - `quit::leave_call_then(cx: &mut App, then: impl FnOnce(&mut App) + 'static)`, which `leave_call_and_quit` now uses.

Before writing, open the Updates page of the wires canvas (`UpdateReady.dc.html`, `UpdateDownloading.dc.html`, `FlatpakUpdateAvailable.dc.html`, `UpdateFailed.dc.html`) and the Popover, IconButton, Progress and Banner specs, and quote sizes and variants from them.

- [ ] **Step 1: Write the failing tests.** Tests set a `Updates` global whose updater runs a scripted `UpdateDriver` (emitting the events a test names):

```rust
#[gpui::test] fn no_update_draws_no_button()
#[gpui::test] fn a_download_draws_the_button_and_its_share()       // open popover: "loaf 0.2.1", "downloading", "42%"
#[gpui::test] fn a_ready_update_offers_the_restart()               // "loaf 0.2.1 is ready" and the button
#[gpui::test] fn restart_leaves_the_call_then_relaunches()         // order recorded: leave, then driver.relaunch
#[gpui::test] fn an_update_flatpak_holds_back_names_flatpak_update()
#[gpui::test] fn a_bad_signature_shows_the_verify_banner()
#[gpui::test] fn a_network_failure_shows_no_banner()
#[gpui::test] fn a_dismissed_banner_stays_away_for_that_version()  // Failed again for 0.2.1: none; for 0.2.2: shown
#[gpui::test] fn a_failed_restart_shows_the_install_banner()
```

- [ ] **Step 2: Run; expected: fail.**
- [ ] **Step 3: Implement** with `ui::IconButton` (active while downloading, accent when ready or through Flatpak), `ui::Popover`, `ui::Progress`, `ui::Button`, `ui::Banner`. `DownloadProgress::Unknown` draws the words with no bar until the design system's indeterminate Progress lands (Task 10). The banner tracks `FailedStep::Restarting` from the moment the restart is pressed until the status leaves `Errored`.
- [ ] **Step 4: Run; expected: pass.**
- [ ] **Step 5: Commit** `feat(desktop): the title bar offers a ready update`.

### Task 6: The feed writer

**Files:**
- Create: `crates/loaf-release/Cargo.toml`, `crates/loaf-release/src/main.rs`, `crates/loaf-release/src/feed.rs`
- Modify: `Cargo.toml` (workspace member)

**Interfaces:**
- Produces: `loaf-release feeds --version 0.2.0 --build 1431 --dmg <file> --appimage <file> --out <dir>`, reading `SPARKLE_PRIVATE_KEY` and `APPIMAGE_PRIVATE_KEY` from the environment. Writes `<out>/appcast.xml` and `<out>/latest.json`. Download URLs are `https://github.com/Loaf-moe/loaf-chat/releases/download/v{version}/{file name}`.
- `feed::appcast(release: &ReleaseFiles, key: &SparkleKey) -> Result<String, FeedError>` and `feed::latest_json(release: &ReleaseFiles, key: &AppImageKey) -> Result<String, FeedError>`.

- [ ] **Step 1: Write the failing tests** in `feed.rs`:

```rust
#[test] fn the_engine_reads_the_appimage_from_the_appcast()   // gpui_updater_core's AppcastSource parser, os "linux": version 0.2.0, the AppImage URL, a signature that verifies with the test key
#[test] fn the_mac_item_is_marked_arm64_and_carries_the_build() // sparkle:version == "1431", shortVersionString "0.2.0", hardwareRequirements "arm64"
#[test] fn latest_json_is_signed_the_way_the_dart_app_checks() // Ed25519 over "loaf-chat-appimage\n0.2.0\n1431\n<sha256>" verifies; fields version, build, appimage.{url,sha256,size,signature}
#[test] fn a_missing_key_is_named()                            // FeedError::KeyMissing("SPARKLE_PRIVATE_KEY")
```

The signed text and field names are `origin/main:tool/release/appimage.sh` and `lib/update/release_feed.dart`; read both first.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run -p loaf-release`; expected: fail to compile.
- [ ] **Step 3: Implement** over `gpui_updater_release::{Appcast, AppcastItem, Enclosure, SparkleKey}`: two items (the DMG, and the AppImage with `.os("linux")`), each enclosure from `Enclosure::for_file`. The AppImage key is a PKCS#8 PEM Ed25519 key, as `keygen.sh` on `main` makes; pick the crate for it from what is already in the lock file.
- [ ] **Step 4: Run; expected: pass.**
- [ ] **Step 5: Commit** `feat(release): one binary writes the signed feeds`.

### Task 7: The release tasks

**Files:**
- Create: `tool/release/{version,tag,macos,linux,flatpak-repo,flatpak,pages,site,publish}.sh`, `tool/release/site/index.html`, `tool/release/keys/flatpak.asc`, `crates/loaf-desktop/macos/Loaf Chat.entitlements`, `crates/loaf-desktop/linux/moe.loaf.chat.{yml,metainfo.xml,svg}`
- Modify: `mise.toml`, `crates/loaf-desktop/macos/Info.plist`

Start from `origin/main`'s script of the same name and cut it to this build. What differs:

- [ ] **Step 1: `version.sh <tag>`** prints `name=` and `build=`: the tag must be `vN.N.N` and on `origin/rust`; build is `1000 + git rev-list --count`.
- [ ] **Step 2: `tag.sh`** tags `origin/rust`. Unchanged otherwise.
- [ ] **Step 3: `macos.sh <version> <build> <out>`:**
  - `LOAF_VERSION="$version" cargo build --release -p loaf-desktop --locked`.
  - Assemble `Loaf Chat.app` as `mise run bundle` does, with `CFBundleShortVersionString` = version and `CFBundleVersion` = build.
  - Copy every non-system dylib the binary links into `Contents/Frameworks` and point the binary at them (`otool -L`, `install_name_tool`).
  - `gpui-updater-release sparkle embed --app … --feed-url https://get.loaf.moe/appcast.xml --automatic-checks true --allows-automatic-updates true --allow-any-bundle-version`, then set `SUAutomaticallyUpdate` true and `SUScheduledCheckInterval` 3600 with `plutil` if `embed` has no flag for them (read `sparkle/bundle.rs` for what it writes).
  - `sparkle codesign`, sign the copied dylibs, then the app with `--options runtime --timestamp --entitlements`.
  - Gates: `sparkle verify`, `codesign --verify --strict`, Developer ID authority, the runtime flag, version and build read back.
  - DMG, sign, notarise, staple: as `main`, minus the provisioning profile and the App Store Connect lookups.
- [ ] **Step 4: Entitlements:** `com.apple.security.device.audio-input` and `com.apple.security.device.camera`, both true.
- [ ] **Step 5: `linux.sh <version> <build> <out>`:** release build with `LOAF_VERSION`; an app folder with the binary, the desktop entry, the icon, and the shared libraries a clean Ubuntu 24.04 lacks (start from `ldd`, leave out glibc, the graphics stack and PipeWire); the AppImage from it with the pinned appimagetool and runtime from `main`; `bundle.tar` of the folder.
- [ ] **Step 6: The Flatpak manifest:** `org.freedesktop.Platform` (read the current stable version from Flathub's docs), `command: loaf-desktop`, the folder copied to `/app`. `finish-args`: `--share=network`, `--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--device=dri`, `--socket=pulseaudio`, `--device=all`, `--talk-name=org.freedesktop.secrets`, `--filesystem=xdg-run/pipewire-0`. `metainfo.xml` and the SVG icon come from `origin/main:linux/packaging/`.
- [ ] **Step 7: `flatpak-repo.sh`, `flatpak.sh`, `pages.sh`, `site.sh`, `publish.sh`:** as `main`, with `loaf-release feeds` writing both feeds in `publish.sh`, no Windows assets and no Windows link on the page.
- [ ] **Step 8: `mise.toml`:** tasks `release`, `release:version`, `release:macos`, `release:linux`, `release:flatpak`, `release:publish`, `release:site`; the tool `"cargo:gpui-updater-release" = { version = "0.5.4", features = "cli" }`; `lint` also runs shellcheck and `shfmt --diff` over `tool/release`.
- [ ] **Step 9: Verify what can be verified here.**
  - `mise run lint`: expected clean.
  - `mise run release:version v0.2.0` on a throwaway local tag (deleted after): expected `name=0.2.0` and a build above 1000.
  - `APPLE_SIGNING_IDENTITY=-` dry run of the macOS steps up to and including `sparkle verify` with ad hoc signing: expected a bundle that launches and loads Sparkle (used again in Task 9).
  - The Linux script in the `loaf-native-linux:dev` image up to the AppImage: expected a file that starts with `--appimage-extract-and-run`.
- [ ] **Step 10: Commit** `build: release tasks for the Rust desktop app`.

### Task 8: The workflow

**Files:**
- Create: `.github/workflows/release.yml`

- [ ] **Step 1: Write it** from `origin/main`'s: `on: push: tags: ['v*']`, `concurrency: release`, `permissions: contents: read`. Jobs `version`, `macos` (`macos-latest`), `linux` (`ubuntu-24.04`, `mise run linux-deps` first), `flatpak` (the Flathub actions container whose runtime matches the manifest), `publish` (`contents: write`). No `ios`, no `windows`. Each job's `env` names only the secrets its task reads:

| Job | Secrets |
|---|---|
| `macos` | `MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `NOTARY_KEY_P8`, `NOTARY_KEY_ID`, `NOTARY_ISSUER_ID` |
| `flatpak` | `FLATPAK_GPG_PRIVATE_KEY` |
| `publish` | `SPARKLE_PRIVATE_KEY`, `APPIMAGE_PRIVATE_KEY`, `GH_TOKEN` |

- [ ] **Step 2: Check it parses:** `mise exec -- ruby -ryaml -e 'YAML.load_file(".github/workflows/release.yml")'`; expected: no error. It cannot be run before a tag.
- [ ] **Step 3: Commit** `ci: a tag on rust releases the desktop app`.

### Task 9: By hand, and the specs

- [ ] **Step 1: The Mac.** `pgrep -lf "Loaf Chat"` first. With Task 7's ad hoc bundles at 0.2.0 and 0.2.1, a feed from `loaf-release` with a test key on `127.0.0.1`, and `SUFeedURL` pointed at it: launch 0.2.0, watch the button appear, open the popover, press "restart to update", confirm 0.2.1 is running and that no Sparkle window showed. Screenshot each state, light and dark.
- [ ] **Step 2: A bad signature on the Mac feed:** confirm the verify banner.
- [ ] **Step 3: Update the architecture spec:** remove the `Updater` row from the ports table and fold "desktop updates; releases" into what is done. Update the design doc wherever the build settled something it left open.
- [ ] **Step 4: Write `docs/superpowers/specs/desktop-updates-findings.md`:** what was verified by hand, and the Linux checks Chris's machine still owes (the AppImage against a local feed; the Flatpak portal: the first `Update()`, its progress, the relaunch).
- [ ] **Step 5: `mise run check`; expected: green. Commit.**

### Task 10: When the design system's indeterminate Progress lands

- [ ] **Step 1:** Refresh the `loaf-design` copy, read the new Progress spec, and add the state to `ui/progress.rs` with a test of its output.
- [ ] **Step 2:** `DownloadProgress::Unknown` draws it in the popover; screenshot on the Mac.
- [ ] **Step 3: Commit.**
