# Speaking in a call: microphone, volume, devices

Date: 2026-12-24
Status: approved by Chris 2026-12-24
Plan: [voice audio](../plans/2026-12-24-voice-audio.md)
Wires: the "Voice channels" page of the Loaf Chat wires canvas
(https://claude.ai/artifact/RNoJvwxyFrXHeyutm3Dgbf), version
1798100419-61c8, boards approved by Chris 2026-12-24: AudioMuted,
AudioSpeaking, AudioSpeakingText, AudioPersonVolume, AudioPersonVolumeRow,
AudioPanel, AudioPicker, AudioMicBlocked, AudioNoMic, AudioNotSent,
AudioDeviceGone, and CallJoining, CallJoined, CallEncrypted,
CallReconnecting and CallText redrawn, each light and dark
Component specs: Slider, Select and Menu (new), Popover, Avatar, People
grid, List row, IconButton and CallSection (changed) in the Loaf design
system (https://claude.ai/artifact/VLqWvdRRxLSKTmU7Gy7Bkx), version
1798105311-d8f8
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10635663313
Builds on: [joining a voice channel's call](2026-12-23-voice-join-design.md)

## Why

A call on the desktop app is listen-only: the device publishes nothing and
nothing about its audio can be set. This slice lets a person speak in a
call and control what they send and hear.

## Goals

- Joining a call sends the person's microphone, in encrypted calls too.
- The person can mute and unmute their microphone.
- One volume for the microphone, one for playback, and one for each other
  person in the call.
- The person picks the input and the output device, also during a call.
- Who is speaking shows, and who is muted.
- The devices and volumes are remembered between runs.

## Non-goals

- Video, webcam, screen share, and the audio of a screen, a window or an
  application. Chris named these as later slices; this design leaves their
  path open (see Approaches) and builds none of it.
- Push-to-talk, a microphone test or level meter, switches for noise
  suppression, echo cancellation or automatic gain.
- A settings store for anything but this slice's values.
- Keys sent as room events; the spec-form membership (as in the join
  slice).
- The iOS app, Windows.

## Anti-goals

- A microphone that is sent when the app says it is muted.
- `unsafe` in Loaf's workspace: the patch's new calls are reached through
  safe Rust methods in the fork (Chris, 2026-12-23).
- A timer, retry or queue of ours over one LiveKit or matrix-sdk runs.
- A LiveKit or matrix-sdk type in core's public API.
- An app-wide or system-wide audio level changed to set a call's volume.

## Constraints

- `CLAUDE.md`'s design rules, `docs/rust-style.md`, the workspace lints.
- matrix-sdk stays at 0.19.1. New feature flag, approved by Chris
  2026-12-23: `experimental-send-custom-to-device`, the only way in 0.19.1
  to send an Olm-encrypted custom to-device event.
- C++ approved by Chris 2026-12-23, for the `webrtc-sys` patch only.
- Fork, approved by Chris 2026-12-24: https://github.com/Loaf-moe/rust-sdks
  (of livekit/rust-sdks), as the Dart app carries `Loaf-moe/flutter-webrtc`.
  `livekit` 0.15.0, `libwebrtc` 0.5.2 and `webrtc-sys` 0.4.2 were all
  released from commit `3e9c6ef`; the patch branch starts there.
- The filter that keeps LiveKit's tokens and TURN credentials out of the
  log stays as it is.
- Only what the wires show is built.

## What speaking in a call takes

Read in the sources of `livekit` 0.15.0, `libwebrtc` 0.5.2, `webrtc-sys`
0.4.2, matrix-sdk 0.19.1, the prebuilt WebRTC headers and matrix-js-sdk's
`RTCEncryptionManager.ts` and `ToDeviceKeyTransport.ts` (main, 2026-12-24).
Nothing here was run. The inventory in full is `voice-audio-findings.md` in
the shared notes folder.

### What is already there

- `livekit`: publishing the microphone
  (`LocalAudioTrack::create_audio_track("mic", audio.rtc_source())`,
  `publish_track`), captured by WebRTC's audio device module, which the
  join slice already turns on for playout; echo cancellation, noise
  suppression and automatic gain on by default. `LocalAudioTrack::mute` /
  `unmute`; `PlatformAudio::stop_recording` / `start_recording`, which turn
  the OS microphone indicator off and on. `recording_devices()` and
  `playout_devices()` (id, name), `set_*_device`, and
  `switch_recording_device` / `switch_playout_device` during a call.
  `RoomEvent::ActiveSpeakersChanged`, `TrackMuted`, `TrackUnmuted`;
  `Participant::is_speaking()` and `audio_level()`, for the others and for
  this device. Encrypting what is sent with the `KeyProvider` the join
  slice builds (`set_key` for this device's own identity).
- matrix-sdk: `Encryption::encrypt_and_send_raw_to_device` (behind the
  feature above); the state store's `set_custom_value` /
  `get_custom_value`, a key-value store in the account's encrypted
  database.
- gpui-component 0.11.0: `slider.rs`, `select.rs`, `menu`, `popover.rs`.
- macOS: its own microphone permission prompt, shown the first time
  capture starts when the bundle's `Info.plist` has
  `NSMicrophoneUsageDescription`.

### What is missing

- **Volume.** No crate in the stack sets one. WebRTC has
  `AudioTrackInterface::SetVolume` (per track, 0 to 10) and
  `AudioProcessing::Config::capture_level_adjustment` (`pre_gain_factor`,
  `post_gain_factor`; the post gain applies after automatic gain control).
  `webrtc-sys`'s bridge exposes neither.
- **Device changes.** Nothing announces a device being plugged in or
  removed; the lists are read on demand.
- **Sending the media key**: making it, sending it to each device in the
  call, and rotating it, as Element Call does.
- **Always being on our own backend.** Today the device connects to the
  other people's backends, and to its homeserver's only when alone. To be
  heard it must be connected to the backend its membership names, and
  publish there.
- **Microphone permission**: the `Info.plist` key, and knowing that macOS
  refused.
- **Remembering** devices and volumes: the app keeps nothing between runs.
- **Components**: `ui/` has no slider, select, menu or popover.

## Approaches

### Getting volume

1. **Patch `webrtc-sys` (picked).** About 30 lines of C++ that forward to
   WebRTC's own per-track volume and capture gain, bridge entries, and safe
   methods in `libwebrtc`; carried in the fork until upstream takes it.
   LiveKit's capture, playout and echo cancellation stay. Volume is per
   track, so a person's screen share audio later gets its own with no new
   C++; a second pushed audio track (`NativeAudioSource`) for screen or
   application audio needs no patch.
2. **Our own audio path in Rust.** Each person's PCM scaled, mixed and
   played through `cpal`, the microphone read and pushed by us, echo
   cancellation wired by us. No C++; several hundred lines of ours
   replacing what LiveKit does, and more with each later stream.
3. **Ship without volume** until upstream has it. No date.

Chris picked 1 (2026-12-23), with a safe Rust wrapper.

### Where the audio controls live

1. **Through core (this doc's call).** `Calls` gains the controls; the
   `MediaEngine` port carries them out; core keeps what is remembered. Core
   already maps LiveKit identities to people and connections, every path
   runs against the fake engine, and iOS reuses it.
2. **Desktop only.** The app calls the LiveKit adapter directly. Less code;
   the identity-to-person mapping moves into the app and iOS redoes it.

Put to Chris twice with 1 recommended; not answered, so 1 stands as this
doc's call until he says otherwise.

## What the user sees

Decided by Chris 2026-12-23 and 2026-12-24. Where each control sits and how
it looks is the Loaf Design System session's.

- **Joining a call sends the microphone.** A call is joined with the
  microphone in the state it was last in, live the first time in a run of
  the app. That state is forgotten when the app quits.
- **Mute** is a control of the call. A muted microphone sends nothing.
  Capture stays on for the whole call, muted or not, so unmuting is
  instant and a Bluetooth headset doesn't change mode; the macOS
  microphone indicator is lit while in a call (Chris, 2026-12-24: "Keep
  it on while in the call.").
- **Microphone volume and playback volume**: each from silence to 100%.
- **A volume per other person**: from silence to 200%, 100% being normal.
  (Settled by Chris 2026-12-24: "Stop at 100%" for the microphone and
  playback, after first saying 200% for all three.)
- **Speaking** shows on each person in the call, the person's own
  included.
- **Muted people show as muted**, the person's own included.
- **Devices**: the input and the output are picked from the machine's
  devices or left on the system default, also during a call. A chosen
  device that disappears mid-call falls back to the system default, and
  the call moves back to it when it returns.
- **Remembered between runs**: the chosen devices, the microphone volume,
  the microphone's processing, the playback volume, each person's volume.
  Not the person's own mute.

### As the wires draw it

Chris's picks on the boards, as the design system session reported them.
The component specs are the standard for every value.

- **Call section controls**, in order, all three from the start of a
  join: mute (ghost `mic`, "mute"; muted is danger `mic-off` with the
  danger-soft fill held, "unmute"), audio settings (ghost
  `sliders-horizontal`, with the active fill while its panel is open),
  leave.
- **Audio panel**: a popover above the profile card, as wide as the card.
  "microphone": the input Select and a Slider, 0 to 100%. "sound": the
  output Select and a Slider, 0 to 100%. A change applies at once.
- **Select**: "System default (<device name>)" is the first row; its Menu
  ticks the current choice; the list is read when the Menu opens. With no
  devices the Select is disabled and reads "No input device", and the
  Slider is disabled.
- **A person's volume**: a right-click on another person in the People
  grid, or on their row under a voice channel, opens a 240px popover: a
  24px avatar, the name, a Slider from 0 to 200% with a notch at 100%. A
  left click does nothing. The person's own tile and row open nothing.
- **Speaking**: a `success` ring touching the avatar (3px on the 72px
  avatar, 2px on the 24px one) and a 30% halo that grows with the level (0
  to 6px; 0 to 2px on 24px); under the voice row the name turns `ink`. The
  person's own avatar included. The ring alone under reduced motion.
- **Muted**, others and the person themself: a 22px mic-off badge on the
  72px avatar in the grid; an `icon-sm` `mic-off` in `ink-muted` at the end
  of the row under the voice channel.
- **States**, each a Banner in the slot above the card; in the first three
  the mute control is a disabled ghost `mic-off`:
  - macOS refused the microphone: Warning, "microphone blocked" / "macOS
    denied loaf access to the microphone." with a button "open settings"
    (System Settings, Privacy, Microphone). It stays while in the call.
  - No input device: Warning, "no microphone" / "This Mac has no input
    device."
  - The microphone isn't sent and the call goes on: Danger, "you can't be
    heard" / the app's one sentence naming what failed (drawn: "The call
    server refused the microphone track.").
  - The chosen device disappeared: Info, 5 seconds, "<device>
    disconnected" / "Using <device now in use>."
  - The chosen device is back: Info, 5 seconds, "<device> is back" /
    "Using <device>."
- Not drawn, so not built: any left-click action on a person, boost on the
  microphone or sound sliders, and anything for a disappearing output
  device beyond the same Info banner.

### As the shell builds it

- The audio panel closes on Escape, a click outside it, a second press of
  its control, and when the call ends. A click in a Select's menu that
  hangs under the panel's edge is not a click outside the panel.
- A person's volume can be opened and set whether or not the account is in
  a call: the setting is kept and used in the next one. It closes on
  Escape and a click outside, and when the person leaves the call it was
  opened in.
- A chosen device the machine doesn't have now is what the Select reads,
  with no row ticked.
- With no output device the output Select is disabled and reads "No output
  device" (the wires draw the input's case only).
- The "open settings" button is a `control-sm` secondary Button under the
  banner's body, `space-2` away. It opens
  `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`.
  Linux has no such page, so the banner has no button there.
- "you can't be heard" also shows while the homeserver's own call backend
  is being connected to again, with that error's sentence: nothing is sent
  then either.
- "not everyone can hear you" names people as the open lists name them,
  and by the local part of their id when no open list holds the call.
- When the machine's audio devices can't be listed, the panel opens with
  both Selects disabled and a Danger banner shows for 5 seconds:
  "couldn't list audio devices" over the error's sentence.
- Who speaks and who is muted shows only on the people of the call the
  account is in.
- A key request the homeserver refused is one `KeysNotSent` error whose
  `cause` holds the homeserver's error. It is never a second entry in
  `unsent`, so it leaves the mute control enabled.
- The desktop's media engine keeps the mute and the microphone's track
  together from the moment the track is made: a mute pressed while macOS
  still asks for the microphone, or while the track is being published,
  is the state the track is published in.
- A media key is never printed: its debug output shows its index only.

## The patch

In `Loaf-moe/rust-sdks`, on a branch from `3e9c6ef`:

- `webrtc-sys`: `AudioTrack::set_volume(double)` forwarding to
  `AudioTrackInterface::SetVolume`; a capture gain setter that applies
  `capture_level_adjustment.post_gain_factor` to the factory's audio
  processing module (`peer_connection_factory.cpp` builds it). Bridge
  entries for both.
- `libwebrtc`: safe methods over them (`RtcAudioTrack::set_volume`, and
  the gain on whatever holds the factory).
- `livekit`: only if the gain can't be reached otherwise: a
  `PlatformAudio` method over its runtime.
- Loaf's workspace `Cargo.toml` gains `[patch.crates-io]` entries for the
  patched crates, pinned to one commit of the fork: `52a1ecee` on its
  branch `loaf/audio-volume` (pushed 2026-12-24), fetched over https. `livekit` stays the
  crates.io 0.15.0 release unless it is patched too.
- Offering the patch upstream is a public pull request under Chris's
  account: asked of him once the patch works.

CI then fetches those crates from GitHub by git, once per run. That is a
change to how CI gets its dependencies: asked of Chris before the
`Cargo.toml` change is committed.

The patch is built and tried first (see Order of the work): that volume
changes loudness per person, and that the gain changes what is sent with
automatic gain on.

## Core

### The API

```rust
impl Calls {
    /// Mutes or unmutes this device's microphone, now and for the calls
    /// joined after, until the app quits.
    pub fn set_muted(&self, muted: bool);
    /// How loud the microphone is sent.
    pub fn set_microphone_volume(&self, volume: Volume);
    /// How loud every call is heard.
    pub fn set_playback_volume(&self, volume: Volume);
    /// How loud `person` is heard, in every call.
    pub fn set_volume_of(&self, person: &UserId, volume: PersonVolume);
    /// Uses `choice` as the microphone, now and in later calls.
    pub fn choose_input(&self, choice: DeviceChoice);
    /// Uses `choice` to play calls on, now and in later calls.
    pub fn choose_output(&self, choice: DeviceChoice);
    /// The machine's audio devices as they are now.
    pub fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError>;
    /// The audio settings now and as they change; `Ended` once the
    /// account is signed out, as for `status`.
    pub fn audio(&self) -> Result<AudioSettingsChanges, Ended>;
    /// Who in the account's call is speaking and who is muted, now and as
    /// it changes.
    pub fn voices(&self) -> Result<Voices, Ended>;
    /// Each device that goes away while a call uses it, with the one that
    /// took over (`DeviceSwitch::FellBack { direction, gone, now }`), and
    /// each chosen device that is in use again
    /// (`DeviceSwitch::Returned { direction, device }`), as it happens.
    pub fn device_switches(&self) -> Result<DeviceSwitches, Ended>;
}

/// The microphone's or playback's volume, from silence to 100%.
pub struct Volume(/* percent, 0..=100 */);
/// How loud one person is heard, from silence to 200%; 100% is as sent.
pub struct PersonVolume(/* percent, 0..=200 */);

pub enum DeviceChoice { SystemDefault, Device(DeviceName) }

pub struct AudioDevices {
    pub inputs: Vec<DeviceName>,
    /// The device behind "System default"; `None` with no input.
    pub default_input: Option<DeviceName>,
    pub outputs: Vec<DeviceName>,
    pub default_output: Option<DeviceName>,
}
/// The machine's audio devices couldn't be read; `text` is the media
/// engine's own.
pub struct AudioDevicesError { pub text: String }

pub struct AudioSettings {
    pub muted: bool,
    pub microphone_volume: Volume,
    pub playback_volume: Volume,
    pub input: DeviceChoice,
    pub output: DeviceChoice,
    /// The people whose volume isn't 100%.
    pub volumes: Vec<(UserId, PersonVolume)>,
}

pub struct Voice { pub user: UserId, pub speaking: Option<Level>, pub muted: bool }
/// How loud someone is speaking, from 0 to 100.
pub struct Level(/* 0..=100 */);
```

- `Volume` can only hold 0 to 100 and `PersonVolume` 0 to 200; each
  builds itself from a percent (`TryFrom<u8>`).
- A device is known by its name (`DeviceName` holds it): the ids WebRTC
  gives on macOS are CoreAudio object ids, which change when a device is
  plugged in again, so a name is what can be remembered between runs. Two
  devices with one name can't be told apart: they are listed once, and
  the first is the one used.
- Reading the devices opens the machine's audio system, which can take a
  moment: the shell reads them off the UI thread when the audio panel
  opens. When they can't be read the panel shows a Danger banner, "couldn't
  list audio devices" / "Couldn't open the audio system: <text>.", and
  both Selects are disabled.
- `Calls::retry_microphone()` publishes again in a call whose microphone
  the operating system refused or that had no input; the shell calls it
  when its window becomes active.
- The settings can be set with no call on: they apply to the next one.
- `voices` reports a person once, speaking when any of their devices is,
  muted when all of them are. It is empty outside a call. It is separate
  from `CallStatus`, which the toasts follow and which changes rarely.
  A speaking person carries their level, which the halo is drawn from.
- What a person hears of someone is playback volume times that person's
  volume, worked out in core and set per identity on every connection that
  carries them.
- A chosen device that isn't on the machine when a call starts, or leaves
  during one, is replaced by the system default; the choice stays
  remembered, and the call moves back to the device as soon as the machine
  has it again.
- Each join tells the engine the chosen devices again, with the system
  default in place of one the machine doesn't list. Only a device that
  goes away, or comes back, during a call is reported on
  `device_switches`.
- A microphone that had no input to capture from is published when the
  machine's inputs change (`MediaEvent::InputsChanged`).

### Errors

Why this device isn't heard is its own type, `NotHeard`. None of these
ends the call:

| Variant | When | The call |
|---|---|---|
| `Backend(CallError)` | the homeserver's own backend can't be connected, for the error held | goes on, listen-only, while it is tried again |
| `MicrophoneRefused` | the OS refused microphone access | goes on, listen-only |
| `NoInputDevice` | the machine has no input device | goes on, listen-only |
| `InputNotOpened { text }` | the input device couldn't be opened, or the OS couldn't be asked for access; `text` is the engine's own | goes on, listen-only |
| `MicrophoneNotSent { host, text }` | the backend refused the published track, whole | goes on, listen-only |
| `MicrophoneInterrupted` | the microphone dropped out; the engine captures it again on its own | goes on, listen-only, until it's back |
| `KeysNotSent { people, cause }` | the media key didn't reach some people's devices in the call; `cause` is the homeserver's error when it gave one | goes on; those people don't hear this one |

These are reported on `Call` beside `unheard`, as `unsent: Vec<NotHeard>`,
which the app words as toasts: `InputNotOpened` is a Danger banner that
stays while the input can't be opened, "can't be heard" / "Couldn't open
the audio input: <text>.". `MicrophoneInterrupted` is a blip the engine
gets over on its own, so it is a short Info notice instead, "microphone
dropped out" / "Reconnecting.", while it lasts; the engine logs why.
`CallError` has no microphone variants: a
connect never fails for the microphone. A call the person can hear is
never ended because they can't be heard.

Playing the call's sound can fail too, while the call goes on: the media
engine reports `MediaEvent::PlaybackLost`, logs why and keeps trying,
then `MediaEvent::PlaybackBack` once it plays again. `Call::playback` is
`Playback::Lost` while any connection's sound can't be played, else
`Playback::Playing`. The app shows a short Info notice while it lasts:
"sound dropped out" / "Reconnecting.". The call is never ended over it.

### Joining, what changes

- The backends to connect to always include the homeserver's own, which
  the membership names: the microphone is published there. The others are
  as today.
- Once the own backend's connection is up: in an encrypted call, make the
  first key, set it for this device's identity, send it; then publish the
  microphone, muted if the settings say so. `Connected` still means one
  backend is up and the membership sent; a microphone that can't be sent is
  in `unsent`.
- The own backend failing leaves the call listen-only, with its error in
  `unsent`; the rest of the call goes on as `unheard` does today.
- **macOS has not been asked yet** (first use): the adapter asks for
  access through AVFoundation, which shows macOS's prompt, and publishes
  when the person allows it; the call is joined and heard meanwhile. A
  refusal there is `MicrophoneRefused`. Capture is never started while the
  status is undetermined, so a microphone is never shown live while macOS
  sends silence.
- **Being heard again** after something in `unsent` takes no action of
  the person's (Chris, 2026-12-24: "Once permission is granted shit should
  just be working."). The microphone is published as soon as what stopped
  it is gone:
  - access allowed in macOS's own prompt: at once, as above;
  - access allowed in System Settings during a call: when the app's window
    is next active, which is when the person comes back from System
    Settings. The shell reports the window becoming active and the adapter
    reads the status again; no timer.
  - an input device appearing on a machine that had none: when the device
    list changes. `livekit` announces no such change, so its source is one
    of the first checks of the build (see Order of the work), the same one
    the "disconnected" banner needs.
  - choosing an input device publishes again too.
  A track the backend refused, and a failed own backend, are not tried
  again during the call; the next join starts fresh.

### Media keys, sending

As matrix-js-sdk's `RTCEncryptionManager` does over to-device:

- The first key is 32 random bytes at index 0, used at once.
- A key goes to every other device with a membership in the call, as an
  Olm-encrypted to-device event `io.element.call.encryption_keys` with the
  content matrix-js-sdk 45.4.0 sends (the version Element Call 0.30.2
  pins, `ToDeviceKeyTransport.ts`): `room_id`, `member_id`
  (`{user_id}:{device_id}`), `media_key: {index, key}` with the key in
  padded base64, and `member.claimed_device_id`; beside them `keys` and
  `member.id`, the older names of `media_key` and `member_id`, with the
  same values. That version sends no `sent_ts`. A received key is read
  from `media_key`, and from `keys` when there is none.
- **Someone joins:** the current key is sent to them alone when it is less
  than 10 s old; otherwise a new key is made, sent to everyone, and used
  5 s later.
- **Someone leaves:** a new key (index + 1, wrapping at 256) is made, sent
  to everyone left, and used 5 s later.
- The 5 s and 10 s are the protocol's, as the delayed leave's restart is:
  no dependency has them.
- The key goes to every device with a membership in the call, verified or
  not (`CollectStrategy::AllDevices`), as Element Call sends it.
- The people whose devices didn't get the key are `KeysNotSent { people }`
  in `unsent`: a device the crypto store knows no keys for (the
  homeserver is asked for its user's devices once), one no Olm session
  could be made with, or one whose `/sendToDevice` request the homeserver
  didn't take after matrix-sdk's own retry. matrix-sdk reports that last
  case as devices that failed and keeps the cause to its log. When the
  one-time-key claim before the send fails, its error (
  `HomeserverUnreachable`, or the refusal whole) is the `cause` of
  `KeysNotSent`. The devices that didn't get the current key are sent it
  at the next change of the call's people, the moment keys go out anyway.
  Nothing of ours retries between.
- One key is on its way at a time; a change of the call's people meanwhile
  is taken in when it is out.
- A room update that changes none of the call's devices sends no key.
- A device whose membership has a new join time has joined again, and is
  sent the key as a joiner.
- In an encrypted call the microphone is published once the first key was
  sent, whether or not it reached anyone: those who have the key hear it,
  and nobody gets media before its key.
- A rotated key is put into use 5 s after it was sent through the
  connection's frame cryptors (`Room::e2ee_manager().frame_cryptors()`,
  `FrameCryptor::set_key_index`); `livekit` never switches index by
  itself. The port's `set_key` for this device's identity carries the
  index to use.

### Remembering

The devices, the microphone and playback volume and each person's volume
are kept in the account's matrix-sdk state store (`set_custom_value`), one
value holding all of them, written when one changes and read at sign-in.
(This doc's call: it is the store the app already has, encrypted, and
needs no file of ours. It follows the account: signing out removes it.)
The mute state lives in memory.

### The port

```rust
#[async_trait]
pub trait MediaEngine: Send + Sync {
    async fn connect(&self, url: &str, token: &str, encryption: MediaEncryption)
        -> Result<Box<dyn MediaConnection>, MediaError>;
    /// The machine's inputs and outputs as they are now.
    fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError>;
    /// Captures from `choice`, in a call under way too.
    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed>;
    /// Plays on `choice`, in a call under way too.
    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed>;
    /// How loud the microphone is sent.
    fn set_microphone_volume(&self, volume: Volume);
}

#[async_trait]
pub trait MediaConnection: Send + Sync {
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>);
    /// Starts publishing this device's microphone on the connection; how
    /// it went comes as `MicrophoneSent` or `MicrophoneNotSent`.
    fn publish_microphone(&mut self, muted: bool);
    /// Stops or resumes sending the microphone.
    fn set_muted(&self, muted: bool);
    /// Plays `identity` at `percent` of how it is sent: playback times the
    /// person's own volume, 0 to 200.
    fn set_volume(&self, identity: &str, percent: PlayedVolume);
    async fn next_event(&mut self) -> Option<MediaEvent>;
    async fn disconnect(self: Box<Self>);
}

pub enum MediaEvent {
    Reconnecting, Reconnected, Ended(MediaEnd),
    /// Who on the connection is speaking and who is muted.
    Voices(Vec<MediaVoice>),
    /// This device's microphone is published, or couldn't be.
    MicrophoneSent,
    MicrophoneNotSent(MicrophoneError),
    /// The device in use went away and the system default took over.
    DeviceFellBack { direction: AudioDirection, gone: String, now: String },
    /// The chosen device is in use again.
    DeviceReturned { direction: AudioDirection, device: String },
    /// The machine's audio inputs changed.
    InputsChanged,
    /// This device's microphone dropped out; the engine captures it again,
    /// then reports `MicrophoneSent`.
    MicrophoneInterrupted,
    /// This device can't play the connection's sound; the engine keeps
    /// trying, until it plays again.
    PlaybackLost,
    PlaybackBack,
}
```

Publishing is started and reported by event, not awaited: on first use
macOS's prompt can stay open for any length of time, and the connection's
other events (keys, people, reconnects) must go on meanwhile.

The engine is told the microphone volume and the chosen devices at
sign-in and at each change; the adapter applies them when a call's audio
starts, since WebRTC's audio device and processing exist only while a
connection is open.

Why a microphone isn't sent is its own type, `MicrophoneError`:
`Refused`, `NoInputDevice`, `InputNotOpened { message }` and
`NotTaken { message }` (the backend refused the track); each becomes the
`NotHeard` of its name through `From`. `MediaError` is what a connect
fails with. A device the engine couldn't move to is
`DeviceNotUsed { message }`: the choice stays remembered and the engine
keeps what it was using. The engine uses the chosen devices when a call's
audio starts, and the system default for one the machine lacks; core
passes the choice on as it is.
`FakeMediaEngine` scripts the same: devices, refusals, failed reads and
moves, and voices, with a record of what was published, muted, chosen
and set.

## Desktop

- `platform/media_engine.rs`: publishing through `PlatformAudio`; mute as
  `LocalAudioTrack::mute` and `unmute`, with capture left running; volume through the fork's
  `set_volume` on each of an identity's audio tracks, set again when a
  track is subscribed; the gain; devices through `PlatformAudio`'s lists
  and `switch_*_device`; `ActiveSpeakersChanged`, `TrackMuted` and
  `TrackUnmuted` as `Voices`, worked out only on the events that change
  them. In an encrypted call the key index in use is set on the
  microphone's frame cryptor as soon as the track is published, and again
  when LiveKit republishes it. Nothing else in the app names `livekit`.
- macOS: `Info.plist` gains `NSMicrophoneUsageDescription` (its sentence is
  the design system's: "loaf uses the microphone so the people in your
  call can hear you.", in its CallSection spec under "The microphone"). Whether access was refused is read from
  AVFoundation's authorisation status before publishing, through a crate
  vetted at plan time (`objc2-av-foundation` is the candidate; `objc2` is
  already in the build). No `unsafe` of ours: if no crate gives it safely,
  it goes back to Chris.
- Linux: nothing asks for permission. With the `pipewire` build feature
  (on by default) the microphone is Loaf's own `PipeWire` capture stream
  (`node.name` `loaf-microphone`, media role Communication), following the system's
  default input unless one is chosen. Each 10 ms goes through WebRTC's
  echo canceller and high-pass filter, then RNNoise, then WebRTC's gain
  control, is scaled by the microphone volume and sent as a native track.
  Each of the four processes has its own switch in the settings page's
  microphone section (while signed in), under one, "microphone
  processing", that turns them all off and sends the sound as captured
  (for a filter chain of one's own); the four hold their state while it's
  off. All are on by default (`MicrophoneProcessing`, kept with the call
  settings). Only this backend can switch them, so the page draws them
  only on Linux with the feature.
  The echo canceller of each capture takes in the played mix 10 ms at a
  time as its far end; libwebrtc's own recording
  is switched off. A capture that stops, or can't move to a chosen input,
  keeps its published track, silent meanwhile: the engine logs why,
  reports `MicrophoneInterrupted` and starts the capture again after 1 s,
  doubling to 8 s, then `MicrophoneSent`. A core that publishes the
  microphone again meanwhile has it tried at once, and is told how that
  went.
  libwebrtc links its own copies of `PipeWire`'s functions,
  so the fork's `native::pipewire::initialize()` loads the library before
  Loaf's first `PipeWire` call. Inputs and outputs are listed from
  `PipeWire`'s registry and default metadata. The call is played through
  Loaf's own `PipeWire` stream too (`loaf-playback`, media role
  Communication), on the chosen output or the system's default: each
  subscribed remote audio track is read as 48 kHz mono and mixed, every
  connection's into one, each person's voice and share at its own
  volume, at most 100 ms behind. The mix plays in stereo, the same in
  both ears: a mono stream can be linked to the left ear alone.
  libwebrtc's device module isn't opened, so its synthetic device drives
  the tracks. The stream starts with the
  first connection and stops with the last; when it stops or can't be
  started, the engine logs why, reports `PlaybackLost` and starts it again after
  1 s, doubling to 8 s, then `PlaybackBack`. While a connection is open,
  `PipeWire`'s registry is watched for inputs and outputs coming and going
  and for another default; each change is followed as the device module's
  are (`DeviceFellBack`, then `InputsChanged`), the capture or playback
  starting anew on what is in use. The watch starts again the same way
  playback does, and checks the devices once it is back. Without the
  feature, both directions are the device module's.
- `ui/`: the components the wires name (a slider, the pickers' select or
  menu, the per-person control), each on gpui-component's.
- `features/shell/`: the controls where the wires put them, drawn from
  `audio()`, `voices()` and `audio_devices()`; the toasts for `unsent`. A
  change of voices marks the avatars of the rows already listed; the rows
  are built again only when the call's room changes.
- `messages.rs`: every new word, and one sentence per new error.

## Tests

- **Core, pure:** a volume outside its range is refused; what a person is
  played at from playback and their own volume; which key rule a join or a
  leave takes (send the current key, or rotate) by the key's age; the
  index wraps at 256; a person's voice from their devices'.
- **Core, on `MatrixMockServer` with `FakeMediaEngine`:**
  - joining publishes the microphone on the own backend, live, and muted
    when it was muted in the call before;
  - in an encrypted call the key is sent to every other device before the
    microphone is published; a joiner gets the current key; a leaver makes
    a new one that is used after its delay (paused clock); a device the key
    can't be encrypted for is in `unsent`;
  - a refused microphone, no input device and a refused track each leave
    the call connected with their error in `unsent`;
  - the own backend failing leaves the others heard;
  - muting reaches the connection and shows in `voices`;
  - each volume reaches the engine: the microphone's, a person's on every
    connection that carries them, playback on everyone; someone who joins
    later gets theirs;
  - a chosen device reaches the engine and stays remembered when the
    engine can't move to it; devices that can't be read are an error with
    the engine's text; a device that falls back mid-call is reported, and
    one that comes back;
  - settings changed outside a call apply to the next;
  - the settings survive signing the session out of memory and restoring
    it; mute doesn't.
- **Desktop, adapter:** what can be tested without a LiveKit server: the
  conversions between LiveKit's and the port's types; on Linux, the
  microphone's framing into 10 ms, the first frame held back, the volume
  scaling and holding samples to their range, the input and output lists
  read from `PipeWire`'s nodes and default, the playback mix (volumes,
  range, the 100 ms cap), and the playback being started again with its
  waits.
- **Desktop, `TestAppContext`, fake engine:** whatever the wires show:
  mute toggles and shows; each control sets its value; a speaking and a
  muted person are marked; a picker lists the devices and chooses one;
  each `unsent` error shows its toast.
- **By running the app:** a real call with a second client: Chris is
  heard; mute silences him; each volume
  changes what is heard; switching devices mid-call; unplugging the chosen
  device; an encrypted room. Screenshots of each wire state. Which room
  and when is Chris's call. On Linux: a call with the web client, Chris
  heard and his room noise removed; on speakers, the web client doesn't
  hear itself back.

## Order of the work

One plan. The patch comes first, with a throwaway check that the volume
and the gain do what this doc assumes and of what the device module does
when the chosen device is unplugged. If the gain can't be reached, or an
unplugged device is neither replaced nor reported, the work stops and goes
back to Chris with what was found; so does a device module that replaces
an unplugged device and says nothing, since the "disconnected" banner
would then have no source but a timer of ours, and neither would a
microphone plugged in mid-call; an OS listener through a vetted crate is
the candidate put to him then. Whether access granted in System Settings
reaches a running app without a restart is checked here too. Whether AVFoundation's
access request is reachable without `unsafe` of ours is checked here too.
Then core against the fake engine, the
adapter, and a real call with the microphone before the controls are
drawn. The components and the controls come last, from the published
wires.

## Left to the builder

- Module layout and private names.
- How `voices` and `audio` are carried (watch channels, as the status is).
- Where the one conversion from a percent to WebRTC's scale lives, given
  the workspace's lint on float arithmetic.
- How the fake engine is scripted.

## Calls made while writing this

Marked so Chris can overrule them:

- The controls go through core, not straight from the app to the adapter.
- The settings are kept in the account's matrix-sdk store, so signing out
  forgets them.
- A call the person can hear is never ended because they can't be heard:
  the reason shows as a toast and the call goes on listen-only.
- Per-person volume belongs to the person, not to the call: it holds in
  every call they are in.
- The media key is sent and rotated on matrix-js-sdk's rules, its 5 s and
  10 s included.
- This device publishes to its own homeserver's backend only. A client
  that still expects everyone on the oldest member's backend won't hear
  it; whether Element Call 0.30.2 does is checked in the real call.
- A remembered device that is absent is replaced by the system default
  for that call and kept for the next.
- An output device that disappears shows the same Info banner as an input
  does.
- "This Mac has no input device." is the board's sentence; on Linux the
  app says "This computer has no input device." Awaiting Chris's
  confirmation.
- A key that reached only some devices (`KeysNotSent`, or a failed key
  request) leaves the mute control enabled: the microphone is live to
  everyone who has the key. Its banner, settled with the design system session at
  Chris's word (2026-12-24, CallSection spec, "The microphone"): Danger,
  5 seconds, no dismiss button, "not everyone can hear you" / "Myra's
  device didn't get the call's key."; two people, "Myra and Juno's devices
  didn't get the call's key."; more, "4 people's devices didn't get the
  call's key."
- A remembered device that is absent when a call is joined shows no
  banner; the picker shows the system default in use.
- The media key goes to unverified devices in the call too.
