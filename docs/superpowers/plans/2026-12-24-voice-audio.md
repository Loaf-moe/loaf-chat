# Voice Audio Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person in a voice channel's call on Loaf Chat desktop can speak, mute, set microphone, playback and per-person volume, pick devices, and see who is speaking and muted.

**Architecture:** `loaf-core`'s `Calls` gains the audio controls and keeps the remembered settings; the `MediaEngine` port carries them out; `loaf-desktop`'s LiveKit adapter implements the port over `livekit` 0.15.0 with `webrtc-sys` and `libwebrtc` patched in the Loaf-moe fork for volume. The shell draws the controls from the published wires with new Loaf components.

**Tech Stack:** Rust 1.100, matrix-sdk 0.19.1, `livekit` 0.15.0, GPUI with gpui-component 0.11.0, C++ in the fork's `webrtc-sys` only.

**Spec:** `docs/superpowers/specs/2026-12-24-voice-audio-design.md`. Its "As the wires draw it" and the design system's component specs (version 1798105311-d8f8, loaded with the `loaf-design` skill) are the standard for every look and word.

## Global Constraints

- matrix-sdk and matrix-sdk-ui stay at `=0.19.1`; the one new feature is `experimental-send-custom-to-device`.
- `unsafe` stays forbidden in the workspace. C++ is written only in `Loaf-moe/rust-sdks`, `webrtc-sys`, branch `loaf/audio-volume` cut from `3e9c6ef`.
- Microphone and playback volume: 0 to 100. A person's volume: 0 to 200, 100 normal.
- Capture stays on for the whole call; mute stops sending only.
- A call the person can hear is never ended because they can't be heard.
- No timer, retry or queue of ours beyond the protocol's key delays (5 s to use a rotated key, 10 s key age).
- All on-screen text lives in `crates/loaf-desktop/src/messages.rs`; errors are one sentence naming what failed and why. No emoji.
- Features draw only with `ui/` components; `ui/` builds on gpui-component.
- The log filter for LiveKit's tokens and TURN credentials is untouched.
- No test of a label or constant against its own literal.
- Every runnable step is a mise task; `mise run lint`, and the pinned `cargo-nextest` binary when `mise run check` can't find `nextest`.
- Asked of Chris before it happens: the `[patch.crates-io]` commit (CI fetches by git), any push, joining any room with the debug app, an upstream pull request.
- The debug app shares data with the installed Loaf Chat: `pgrep` first, never both.

## Review Focus

1. A person who joins with two devices: their volume and their speaking and muted marks apply to both identities. Test in Task 5.
2. A person's volume set while they are not in the call, then they join: they are played at it from their first frame. Test in Task 5.
3. Mute pressed while the call is still joining: the microphone is published muted, never live for a moment. Test in Task 4.
4. Switching call while muted: the second call is joined muted. Test in Task 4.
5. A stored settings value that can't be read (an older shape, or damaged): the defaults are used and the call still joins. Test in Task 3.

---

### Task 1: The patch, and the first checks

**Files:**
- Fork `Loaf-moe/rust-sdks`, branch `loaf/audio-volume`: `webrtc-sys/include/livekit/audio_track.h`, `webrtc-sys/src/audio_track.cpp`, `webrtc-sys/src/audio_track.rs`, `webrtc-sys/src/peer_connection_factory.{cpp,rs}` and its header, `libwebrtc/src/native/audio_track.rs`, `libwebrtc/src/audio_track.rs`, and `livekit/src/platform_audio/mod.rs` only if the gain can't be reached below it.
- Modify: `Cargo.toml` (workspace `[patch.crates-io]`), `Cargo.lock`.

**Interfaces:**
- Produces: `libwebrtc::audio_track::RtcAudioTrack::set_volume(&self, volume: f64)` (WebRTC's scale, 1.0 as sent); a safe capture gain setter, named in the commit once its home is known, taking the post gain factor as `f32`.

- [ ] **Step 1:** Clone the fork into the scratchpad, branch from `3e9c6ef`, add `AudioTrack::set_volume` (forwarding to `AudioTrackInterface::SetVolume`) and the capture gain (`AudioProcessing::Config::capture_level_adjustment`, `enabled = true`, `post_gain_factor`) with their bridge entries and safe wrappers.
- [ ] **Step 2:** Point the workspace at the local clone with a path `[patch.crates-io]` (not committed) and run `cargo build -p loaf-desktop --locked` after `cargo update -p webrtc-sys -p libwebrtc`. Expected: builds.
- [ ] **Step 3:** Read `objc2-av-foundation`'s source for `AVCaptureDevice::authorizationStatusForMediaType` and `requestAccessForMediaType_completionHandler`: whether both are callable without `unsafe` of ours (with `block2`). If not, stop and bring Chris the options.
- [ ] **Step 4:** Read WebRTC's macOS and PulseAudio device modules in the prebuilt headers and `webrtc-sys`'s `adm_proxy.cpp` for what happens when the device in use is removed, and whether anything reports it.
- [ ] **Step 5:** Ask Chris: OK to push the fork branch, and OK for CI to fetch the patched crates by git. On yes, push the branch, replace the path patch with `git = "https://github.com/Loaf-moe/rust-sdks", rev = "<commit>"`, commit `Cargo.toml` and `Cargo.lock`.
- [ ] **Step 6 (with Chris, after Task 8's adapter exists):** in a real call: a person's volume at 0, 100 and 200 changes loudness; the gain at 0, 50 and 100 changes what the other client hears with automatic gain on; unplugging the chosen device; allowing the microphone in System Settings mid-call. Any of the spec's stop conditions goes back to Chris with what was seen.

### Task 2: Core's audio types, the port and the fake

**Files:**
- Create: `crates/loaf-core/src/calls/audio.rs`
- Modify: `crates/loaf-core/src/calls.rs`, `crates/loaf-core/src/ports/media_engine.rs`, `crates/loaf-core/src/fakes.rs`

**Interfaces:**
- Produces, in `loaf_core::calls`: `Volume` (`TryFrom<u8>`, 0..=100, `percent()`, `Default` 100), `PersonVolume` (`TryFrom<u8>`, 0..=200, `Default` 100), `PlayedVolume` (built only by `Volume::played_with(self, PersonVolume)`, 0..=200), `Level` (`TryFrom<u8>`, 0..=100), `AudioDeviceId(String)`, `AudioDevice { id, name }`, `AudioDevices { inputs, outputs }`, `DeviceChoice { SystemDefault, Device(AudioDeviceId) }`, `AudioDirection { Input, Output }`, `Voice { user, speaking: Option<Level>, muted }`, `AudioSettings` as in the spec, `VolumeOutOfRange`.
- Produces, on the port: the spec's `MediaEngine` and `MediaConnection` methods; `MediaVoice { identity: String, speaking: Option<Level>, muted: bool }`; `MediaEvent::Voices(Vec<MediaVoice>)`, `MediaEvent::DeviceFellBack { direction, gone: String, now: String }`, `MediaEvent::InputsChanged` (only if Task 1 Step 4 finds a source); `MediaError::MicrophoneRefused`, `MediaError::NoAudioInput { message }`.
- Produces, on `FakeMediaEngine`: `set_devices(AudioDevices)`, `refuse_microphone(MediaError)`, `allow_microphone()`, `published(host) -> Vec<bool>` (each publish's muted flag), `muted(host) -> Option<bool>`, `volumes(host) -> Vec<(String, PlayedVolume)>`, `microphone_volume() -> Volume`, `chosen() -> (DeviceChoice, DeviceChoice)`, `own_keys(host) -> Vec<(u8, Vec<u8>)>`.

- [ ] **Step 1:** Tests in `audio.rs`: `a_volume_past_its_top_is_refused` (`Volume::try_from(101)` and `PersonVolume::try_from(201)` are `Err`, 100 and 200 `Ok`); `a_person_is_played_at_playback_times_their_own` (50 with 200 is 100; 100 with 200 is 200; 0 with anything is 0; 50 with 50 is 25).
- [ ] **Step 2:** Run them: fail to compile.
- [ ] **Step 3:** Write the types, the port additions and the fake. `PlayedVolume` is `playback * person / 100` in integers.
- [ ] **Step 4:** `cargo nextest run -p loaf-core --features test-support`: pass.
- [ ] **Step 5:** Commit.

### Task 3: The settings, remembered

**Files:**
- Create: `crates/loaf-core/src/calls/settings.rs`
- Modify: `crates/loaf-core/src/calls.rs`, `crates/loaf-core/src/calls/active.rs`, `crates/loaf-core/src/calls/sdk.rs`
- Test: `crates/loaf-core/tests/integration/calls.rs`

**Interfaces:**
- Produces on `Calls`: `set_muted(&self, bool)`, `set_microphone_volume(&self, Volume)`, `set_playback_volume(&self, Volume)`, `set_volume_of(&self, &UserId, PersonVolume)`, `choose_input(&self, DeviceChoice)`, `choose_output(&self, DeviceChoice)`, `audio(&self) -> AudioSettingsChanges` (`next().await -> Option<AudioSettings>`, the current one first), `audio_devices(&self) -> Result<AudioDevices, CallError>`.
- The stored value: key `moe.loaf.call_audio`, JSON of everything in `AudioSettings` but `muted`; a person at 100 is not stored.

- [ ] **Step 1:** Integration tests: `settings_changed_outside_a_call_are_reported` (each setter, then `audio().next()` has it); `the_settings_outlast_the_session_and_mute_doesnt` (set all, drop the core, restore it: volumes, devices and a person's volume are back, `muted` is false); `a_stored_value_that_cant_be_read_gives_the_defaults` (write `b"nonsense"` under the key through the test support, restore: defaults, and `join` still connects); `a_volume_and_a_device_reach_the_engine_outside_a_call` (fake's `microphone_volume()` and `chosen()`).
- [ ] **Step 2:** Run: fail.
- [ ] **Step 3:** Implement: `CallsService` holds the settings in a `watch`, loads them at construction, writes the store on each change (`sdk.rs` owns `set_custom_value_no_read` / `get_custom_value`); a failed write is logged and the setting still applies.
- [ ] **Step 4:** Run: pass. Commit.

### Task 4: Publishing the microphone

**Files:**
- Modify: `crates/loaf-core/src/calls.rs` (`Call::unsent`, new `CallError` variants), `crates/loaf-core/src/calls/connections.rs`, `crates/loaf-core/src/calls/backends.rs`, `crates/loaf-core/src/calls/active.rs`
- Test: `crates/loaf-core/tests/integration/calls.rs`, unit tests in `backends.rs`

**Interfaces:**
- Produces: `Call { unsent: Vec<CallError>, .. }`; `CallError::{MicrophoneRefused, NoAudioInput { text }, MicrophoneNotSent { code, text }, KeysNotSent { people: Vec<UserId> }}`; `backends_to_connect` always lists `own` first; `Calls::retry_microphone(&self)` (publishes again when the microphone is in `unsent`; the shell calls it when its window becomes active).

- [ ] **Step 1:** Unit test `the_own_backend_is_always_connected` (own plus two others gives three, own once when someone is on it). Integration tests: `joining_publishes_the_microphone_on_the_own_backend`; `muting_reaches_the_connection`; `mute_before_the_call_connects_publishes_muted` (`published(own) == [true]`, never a `false`); `a_second_call_is_joined_as_muted_as_the_first`; `a_refused_microphone_leaves_the_call_listening` (`Connected`, `unsent == [MicrophoneRefused]`), the same for `NoAudioInput` and a publish the engine refuses (`MicrophoneNotSent`); `the_own_backend_failing_leaves_the_others_heard`; `allowing_the_microphone_publishes_it` (refuse, join, `allow_microphone()`, `retry_microphone()`: published, `unsent` empty); `choosing_an_input_publishes_again`.
- [ ] **Step 2:** Run: fail.
- [ ] **Step 3:** Implement in `Connections`: the own link is kept whoever is on it; when it comes up, `publish_microphone(settings.muted)`; `MediaHealth` gains `unsent`; `set_muted` goes to the own link's connection.
- [ ] **Step 4:** Run: pass. Commit.

### Task 5: Volumes and voices

**Files:**
- Modify: `crates/loaf-core/src/calls/connections.rs`, `crates/loaf-core/src/calls/active.rs`, `crates/loaf-core/src/calls.rs`
- Create: `crates/loaf-core/src/calls/voices.rs`
- Test: `crates/loaf-core/tests/integration/calls.rs`, unit tests in `voices.rs`

**Interfaces:**
- Produces: `Calls::voices(&self) -> Voices` (`next().await -> Option<Vec<Voice>>`, in the call's join order, this account included, empty outside a call).

- [ ] **Step 1:** Unit tests in `voices.rs`: `a_person_speaks_when_any_device_does` (levels 0 and 40 give `Some(40)`); `a_person_is_muted_when_every_device_is`. Integration: `each_persons_volume_reaches_every_connection_that_carries_them` (two devices of one person on two backends both get it); `playback_volume_reaches_everyone`; `someone_who_joins_later_is_played_at_their_volume` (set while absent, then their membership arrives: the fake has their `PlayedVolume` when their link comes up); `voices_follow_the_engine` (`emit(Voices)` shows in `voices()`, own mute included); `voices_are_empty_after_leaving`.
- [ ] **Step 2:** Run: fail.
- [ ] **Step 3:** Implement: on link up, on a membership change and on a settings change, `set_volume` for each identity on each connection; `Voices` merged across connections by user.
- [ ] **Step 4:** Run: pass. Commit.

### Task 6: Sending the media key

**Files:**
- Modify: `crates/loaf-core/Cargo.toml` (the feature), `crates/loaf-core/src/calls/keys.rs`, `crates/loaf-core/src/calls/sdk.rs`, `crates/loaf-core/src/calls/connections.rs`
- Create: `crates/loaf-core/src/calls/own_key.rs`
- Test: unit tests in `own_key.rs`; `crates/loaf-core/tests/integration/calls.rs`

**Interfaces:**
- Produces: `OwnKey::first() -> OwnKey` (index 0, 32 random bytes); `OwnKey::after(&self) -> OwnKey` (index + 1, wrapping at 256); `KeyStep::for_change(key_age: Duration, joined: bool, left: bool) -> KeyStep` with `KeyStep::{Nothing, SendCurrentToJoiners, Rotate}`; `MediaKey::content(&self, room: &RoomId) -> serde_json::Value`.

- [ ] **Step 1:** Read the key event's content in the matrix-js-sdk version Element Call 0.30.2 pins (`ToDeviceKeyTransport.ts`, via `gh api`) and note the exact fields in `keys.rs`'s doc.
- [ ] **Step 2:** Unit tests: `a_leaver_rotates_the_key`; `a_joiner_gets_the_current_key_while_it_is_young` (9 s: `SendCurrentToJoiners`; 10 s: `Rotate`); `index_255_is_followed_by_0`; `a_sent_key_reads_back_as_itself` (`MediaKey::read` of `content()`). Integration: `an_encrypted_call_sends_its_key_before_the_microphone`; `a_joiner_is_sent_the_key`; `a_rotated_key_is_used_five_seconds_after_it_was_sent` (paused clock, in a unit test of the key task if the core runtime can't be paused); `a_device_the_key_cant_be_encrypted_for_is_in_unsent`; `a_key_request_the_homeserver_refuses_is_sent_at_the_next_change`; `an_unencrypted_call_sends_no_key`.
- [ ] **Step 3:** Run: fail.
- [ ] **Step 4:** Implement with `Encryption::encrypt_and_send_raw_to_device(devices, "io.element.call.encryption_keys", content, CollectStrategy::AllDevices)`; the own key is handed to the own connection with `set_key` for this device's identity.
- [ ] **Step 5:** Run: pass. Commit.

### Task 7: Devices in a call

**Files:**
- Modify: `crates/loaf-core/src/calls/connections.rs`, `crates/loaf-core/src/calls/active.rs`, `crates/loaf-core/src/calls.rs`
- Test: `crates/loaf-core/tests/integration/calls.rs`

**Interfaces:**
- Produces: `Calls::device_fallbacks(&self) -> DeviceFallbacks` (`next().await -> Option<DeviceFallback { direction, gone: String, now: String }>`), one item per fallback, for the shell's 5-second banner.

- [ ] **Step 1:** Tests: `a_chosen_device_is_used_at_join`; `a_remembered_device_that_is_gone_gives_the_default_and_stays_remembered` (join: engine has `SystemDefault`; `audio()` still has the device; no fallback reported); `a_device_that_falls_back_mid_call_is_reported`; `choosing_a_device_mid_call_reaches_the_engine`; `an_input_appearing_publishes_the_microphone` (only with `InputsChanged`).
- [ ] **Step 2:** Run: fail. **Step 3:** Implement. **Step 4:** Run: pass. Commit.

### Task 8: The LiveKit adapter

**Files:**
- Modify: `crates/loaf-desktop/src/platform/media_engine.rs` (split into `media_engine/` with `devices.rs`, `voices.rs`, `microphone.rs` when it passes about 400 lines), `crates/loaf-desktop/Cargo.toml`

**Interfaces:**
- Consumes: Task 1's `set_volume` and gain; Task 2's port.
- Produces: `LiveKitEngine` implementing the whole port.

- [ ] **Step 1:** Unit tests for the conversions: `a_played_volume_is_webrtcs_scale` (0, 100, 200 give 0.0, 1.0, 2.0); `a_microphone_volume_is_the_gain`; `livekit_speakers_and_mutes_become_voices` (from plain values the adapter extracts, not LiveKit objects); `a_device_list_names_each_device`.
- [ ] **Step 2:** Run: fail.
- [ ] **Step 3:** Implement: `publish_microphone` (`LocalAudioTrack::create_audio_track("microphone", audio.rtc_source())`, `TrackSource::Microphone`, then `mute()` when asked); `set_muted`; `set_volume` on each subscribed audio track of the identity, and again on `RoomEvent::TrackSubscribed`; `Voices` from `ActiveSpeakersChanged`, `TrackMuted`, `TrackUnmuted`, `LocalTrackPublished`; devices through `PlatformAudio`; the rotated key index through `e2ee_manager().frame_cryptors()`. The one float conversion is a function with `#[expect(clippy::float_arithmetic, reason = "...")]`.
- [ ] **Step 4:** Run the desktop tests: pass. Commit.

### Task 9: Microphone permission on macOS

**Files:**
- Modify: `crates/loaf-desktop/macos/Info.plist`, `crates/loaf-desktop/Cargo.toml`
- Create: `crates/loaf-desktop/src/platform/microphone_access.rs` (macOS, and a Linux one that always allows)

**Interfaces:**
- Produces: `MicrophoneAccess::{Allowed, Refused, NotAsked}`; `fn microphone_access() -> MicrophoneAccess`; `async fn request_microphone_access() -> MicrophoneAccess`; `fn open_microphone_settings(cx: &mut App)` opening `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`.

- [ ] **Step 1:** Add `NSMicrophoneUsageDescription` with the design system's sentence (asked of that session if the CallSection spec has none).
- [ ] **Step 2:** Implement over the crate Task 1 Step 3 cleared; the adapter's `publish_microphone` awaits the request when `NotAsked` and returns `MediaError::MicrophoneRefused` when refused.
- [ ] **Step 3:** `mise run bundle`; `plutil -lint` the bundle's plist. Commit.

### Task 10: Components

**Files:**
- Create: `crates/loaf-desktop/src/ui/slider.rs`, `ui/select.rs`, `ui/menu.rs`, `ui/popover.rs` (if none exists), each registered in `ui.rs`
- Modify: `ui/avatar.rs` (speaking ring and halo, muted badge), `ui/people_grid.rs`, `ui/list_row.rs` (speaking name, trailing `mic-off`, right-click anchor), `ui/icon_button.rs` (a danger toggle keeps its fill while on), `ui/call_section.rs` (three controls), `ui/assets.rs` (`mic`, `mic-off`, `sliders-horizontal` if gpui-component's set lacks them)

**Interfaces:**
- Produces: `Slider::new(id, value: u8, top: u8)` with `.notch(u8)`, `.disabled(bool)`, `.on_change(Fn(u8, &mut Window, &mut App))`; `Select::new(id, label: SharedString, options: Vec<SelectOption { key: SharedString, label: SharedString }>, chosen: usize)` with `.disabled(bool)`, `.on_open(..)`, `.on_choose(Fn(&SharedString, ..))`; `Avatar::speaking(Option<u8>)`, `Avatar::muted(bool)`; `GridPerson { speaking: Option<u8>, muted: bool, .. }` and `PeopleGrid::on_secondary_click(Fn(&SharedString, Point<Pixels>, ..))`; `CallSection::new` taking `CallControls { muted: MicrophoneControl, audio_open: bool, on_mute, on_audio, on_leave }` with `MicrophoneControl::{Live, Muted, Unusable}`.

- [ ] **Step 1:** Load the specs with the `loaf-design` skill (Slider, Select, Menu, Popover, Avatar, PeopleGrid, ListRow, IconButton, CallSection) and read gpui-component's `slider.rs`, `select.rs`, `menu`, `popover.rs`.
- [ ] **Step 2:** For each component, a `TestAppContext` test on output first, then the component: `dragging_the_slider_reports_the_value`; `a_disabled_slider_reports_nothing`; `the_notch_sits_at_its_value` (bounds); `the_select_lists_its_options_and_ticks_the_chosen`; `choosing_an_option_reports_its_key`; `a_speaking_avatar_has_a_ring_and_a_halo_as_wide_as_its_level`; `reduced_motion_draws_the_ring_alone`; `a_muted_person_has_the_badge`; `a_muted_row_ends_in_mic_off`; `the_call_section_has_mute_audio_and_leave_in_order`; `an_unusable_microphone_disables_mute`.
- [ ] **Step 3:** Run the desktop tests: pass. Commit per component.

### Task 11: The controls in the shell

**Files:**
- Modify: `crates/loaf-desktop/src/bridge.rs` (`ObservedCall` gains the audio settings, voices and fallbacks, and the setters), `features/shell.rs`, `features/shell/call_section.rs`, `features/shell/call_toasts.rs`, `features/shell/voice_pane.rs`, `features/shell/channel_column.rs`, `crates/loaf-desktop/src/messages.rs`, `crates/loaf-core/src/fakes.rs` as tests need
- Create: `features/shell/audio_panel.rs`, `features/shell/person_volume.rs`
- Test: `crates/loaf-desktop/tests/integration/voice.rs`

- [ ] **Step 1:** Integration tests with the fake engine: `mute_toggles_and_shows_on_the_own_person`; `the_audio_button_opens_the_panel_above_the_card`; `the_panel_lists_the_devices_when_it_opens_and_ticks_the_chosen`; `each_slider_sets_its_volume` (the fake has it); `no_input_device_disables_the_input_select_and_slider`; `a_right_click_on_a_person_opens_their_volume_and_a_left_click_opens_nothing`; `the_own_tile_opens_nothing`; `a_speaking_person_is_ringed_in_the_grid_and_under_the_row`; `a_muted_person_is_marked_in_both`; `a_refused_microphone_shows_its_banner_until_the_call_ends_and_open_settings_is_there`; `no_microphone_shows_its_banner`; `a_microphone_not_sent_shows_what_failed`; `a_key_that_missed_people_names_them_for_five_seconds` (one, two and four people); `a_device_that_fell_back_names_both_for_five_seconds`; `the_window_becoming_active_retries_the_microphone`.
- [ ] **Step 2:** Run: fail.
- [ ] **Step 3:** Implement, the words in `messages.rs` exactly as the spec's "As the wires draw it" and the CallSection spec give them; on Linux "This computer has no input device."
- [ ] **Step 4:** Run: pass. Commit.

### Task 12: Gate, review, the running app, the pull request

- [ ] **Step 1:** Basecamp card to In progress happened at Task 1; `mise run check` (or lint plus the pinned nextest): all green.
- [ ] **Step 2:** superpowers:requesting-code-review over every commit of the branch; fix every Critical and Important finding and the cheap Minor ones in one batch; a second round only over that diff if it added behaviour.
- [ ] **Step 3:** `pgrep -fl "Loaf Chat|loaf-desktop"`; `mise run desktop`; screenshots of each wire state reachable without a call. Ask Chris which room to join and when; with him: Task 1 Step 6's checks, heard by a second client, an encrypted room, each control. Quit the debug app.
- [ ] **Step 4:** Update the spec with anything decided during the build, in the same commits.
- [ ] **Step 5:** superpowers:finishing-a-development-branch: with Chris's OK, push and open the PR on `claude/voice-join-96df04`, body with the card URL, what is verified and what is not; card to Code Review; bind the PR.
