# Call Audio Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Loaf captures the microphone and plays a call itself on macOS and Linux, from `loaf-codecs`, so libwebrtc's audio device module is never opened.

**Architecture:** `loaf-codecs` gains an `audio` module: the machine's devices and a watch on them, a mix of every remote track, and `CallAudio`, one value opened on a chosen input and output that hands out cleaned 10 ms microphone frames and plays the mix. macOS runs Apple's voice-processing audio unit; Linux runs two PipeWire streams with a cleaning step the caller supplies. `loaf-desktop` wires it to LiveKit: a `NativeAudioSource` per connection for the microphone, a `NativeAudioStream` per remote track into the mix.

**Tech Stack:** Rust; `coreaudio-rs` 0.14.2 (over `objc2-audio-toolbox` and `objc2-core-audio`, both already locked) on macOS; `pipewire` 0.10.1 on Linux; `rtrb` 0.3.6 (already locked) for the rings; `livekit` 0.15.0 and the pinned `Loaf-moe/rust-sdks` fork, unchanged.

**Spec:** `docs/superpowers/specs/2027-01-01-call-audio-design.md`. Read it first; this plan argues from it.

## Global Constraints

- What crosses the crate's edge is 48000 Hz: microphone frames of 480 samples, 1 channel, `i16`; played samples 2 channels interleaved, `f32`.
- `loaf-codecs` depends on none of LiveKit, GPUI or Matrix (the rule the hardware codecs plan set). The Linux cleaning step is a trait the crate defines and `loaf-desktop` implements with WebRTC's `AudioProcessingModule`.
- `unsafe` only in `crates/loaf-codecs/src/audio/macos/unit.rs`, lifted with `#[expect(unsafe_code, reason = "...")]`, and only where `coreaudio-rs` has no safe call. None on Linux.
- No timer, retry, sleep or poll of ours. A system callback or a channel drives every step. A stopped stream is opened again once, then reported.
- On a system audio thread: no allocation, no log line, no lock held across anything but a copy.
- The two device rules, Chris's words: "If our device isn't available we fallback to the default device. If we're on the default and the default changes, we switch to the new default." "System default" and the device that is the default are two choices; a backend never stores a name in place of "default".
- A format change or a new default shows nothing. The existing fallback notice (`MediaEvent::DeviceFellBack`) stays for a named device that goes away.
- Errors are typed enums that keep the system's code and text whole; conversions are `From` impls; functions are named for what they do; struct names are nouns.
- User text lives in `crates/loaf-desktop/src/messages.rs`. Two new sentences, proposed: `{output} stopped playing: {reason}` and `can't play the call: PipeWire isn't running on this computer`.
- No test checks a label, a rate or a duration against its own literal.
- Core's `MediaEngine` and `MediaConnection` keep their methods. `MediaEvent` gains one variant.
- Commands: `mise exec -- cargo nextest run -p <crate> <filter>`, `mise run lint`, `mise run test`. Linux runs go over `ssh -o BatchMode=yes faore@chris-pc sh -s < script` (its login shell is Nushell).
- The debug macOS build shares its bundle id and data with the installed Loaf Chat: check `pgrep -lf loaf-desktop` and never run both.
- **Asked of Chris before it happens, every time:** any push; any move of the rust-sdks pin; falling back from the audio unit to `AVAudioEngine`; who draws the stopped-playback banner and its final words.
- Commit messages say what the change does and end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.
- Move the Basecamp card (10651024201) to In progress before the first edit, and to Code Review when the PR opens.

## Review Focus

Most likely to bite a person, each pinned by a test in the task named:

1. The headset's format flaps four times in 300 ms as it opens: the call must end on the last format, opened once more, not once per flap, and never crash (Task 4, `a_burst_of_format_changes_ends_on_the_last_one`).
2. A call has two connections open at once, sharing one `CallAudio`: tracks with the same id on each must play apart, and one closing must leave the other's sound running (Task 7, `tracks_of_two_connections_play_apart`, `one_connection_closing_keeps_the_sound`).
3. A remote track arrives faster than the device plays, or stalls: it must never fall more than 100 ms behind, and a stalled one is silence, not a repeat (Task 1, `a_track_that_falls_behind_loses_its_oldest`, `a_track_with_nothing_is_silent`).
4. Nobody takes the microphone's frames (not published yet, or a slow task): they must be dropped, not queued without end (Task 7, `frames_nobody_takes_are_dropped`).
5. A machine with no input, then a headset is connected mid-call: the call plays from the start and the microphone comes in without a rejoin (Task 7, `an_input_that_appears_is_opened`).

---

## File Structure

`crates/loaf-codecs/src/`
- `audio.rs`: the module's doc, re-exports, `SAMPLE_RATE`, `FRAME_SAMPLES`, `PLAYED_CHANNELS`.
- `audio/error.rs`: `AudioError`, `AudioOperation`.
- `audio/devices.rs`: `DeviceChoice`, `AudioDevices`, `resolve`.
- `audio/mix.rs`: `Mix`, `TrackId`.
- `audio/frames.rs`: `FrameCutter` (any buffer size to 480-sample frames), `first_channel`.
- `audio/cleaner.rs`: the `Cleaner` trait.
- `audio/following.rs`: `Following`, the pure decision of when to open again.
- `audio/macos.rs`, `audio/macos/unit.rs`, `audio/macos/devices.rs`: the Core Audio backend.
- `audio/linux.rs`, `audio/linux/streams.rs`, `audio/linux/devices.rs`: the PipeWire backend.
- `examples/call_audio.rs`: plays a tone and records the microphone through `CallAudio`; the manual proof on both platforms.

`crates/loaf-desktop/src/platform/media_engine/`
- `audio.rs`: `EngineAudio` (moved out of `media_engine.rs`), opening and closing `CallAudio` with the connections, the microphone's fan-out.
- `audio/reader.rs`: `TrackReader`, a remote track read into the mix.
- `audio/cleaner.rs` (Linux): `WebRtcCleaner`.
- `devices.rs`: kept; `Listed::read` takes the crate's `AudioDevices`.
- `voices.rs`: `track_volume` and `capture_gain` become gains for the mix and the microphone.

`crates/loaf-core/src/`: `MediaEvent::PlaybackStopped`, `Call`'s state for it.

---

### Task 1: The audio module's types, the mix and the frame cutter

**Files:**
- Create: `crates/loaf-codecs/src/audio.rs`, `audio/error.rs`, `audio/devices.rs`, `audio/mix.rs`, `audio/frames.rs`, `audio/cleaner.rs`
- Modify: `crates/loaf-codecs/src/lib.rs` (`pub mod audio;`, and the crate doc's first line: "Loaf's video encoders and decoders, and a call's audio devices.")

**Interfaces, produced:**

```rust
pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: usize = 480;
pub const PLAYED_CHANNELS: usize = 2;

pub enum DeviceChoice { SystemDefault, Named(String) }

pub struct AudioDevices {
    pub inputs: Vec<String>, pub default_input: Option<String>,
    pub outputs: Vec<String>, pub default_output: Option<String>,
}
/// The name to open for `choice` among `names` with `default`: the named
/// device when listed, else the default; `None` when there is none.
pub fn resolve<'a>(choice: &DeviceChoice, names: &'a [String], default: Option<&'a str>) -> Option<&'a str>;

pub enum AudioOperation { ListDevices, WatchDevices, OpenInput, OpenOutput, StartStream, SetFormat, SetDucking }
pub enum AudioError {
    NoInput, NoOutput,
    MicrophoneAccessRefused,
    NoPipeWire { text: String },
    Refused { operation: AudioOperation, code: Option<i32>, text: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)] pub struct TrackId(pub u64);
#[derive(Clone, Default)] pub struct Mix(/* Arc<Mutex<..>> */);
impl Mix {
    pub fn push(&self, track: TrackId, samples: &[f32]);      // interleaved stereo
    pub fn set_gain(&self, track: TrackId, gain: f32);        // kept for a track not pushed yet
    pub fn remove(&self, track: TrackId);
    pub fn fill(&self, out: &mut [f32]);                      // sums, clamps to -1..=1
}

pub struct FrameCutter { /* carry */ }
impl FrameCutter {
    pub fn cut(&mut self, samples: &[i16], frame: impl FnMut(&[i16; FRAME_SAMPLES]));
}
pub fn first_channel(interleaved: &[f32], channels: usize, out: &mut Vec<i16>);

pub trait Cleaner: Send {
    /// Cleans one microphone frame in place; `played` is what the speakers
    /// got over the same 10 ms, interleaved stereo.
    fn clean(&mut self, microphone: &mut [i16; FRAME_SAMPLES], played: &[i16]);
}
```

`AudioError` derives `thiserror::Error`; its `Display` names the operation and carries the code and text. A track holds at most 100 ms (`SAMPLE_RATE / 10 * PLAYED_CHANNELS` samples) unplayed.

- [ ] **Step 1: Write the failing tests** in `mix.rs`, `frames.rs`, `devices.rs`:
  - `tracks_play_together`: two tracks pushed `[0.25; 4]` and `[0.5; 4]` fill `[0.75; 4]`.
  - `a_track_is_played_once`: after one fill of everything pushed, the next fill is `0.0`.
  - `a_gain_applies_and_waits_for_its_track`: `set_gain(t, 0.5)` before any push, then push `[0.8; 2]`, fills `[0.4; 2]`.
  - `a_sum_too_loud_is_held_at_full_scale`: two tracks of `[0.9; 2]` fill `[1.0; 2]`.
  - `a_track_that_falls_behind_loses_its_oldest`: push 150 ms of a ramp; the first sample filled is the ramp's value at 50 ms.
  - `a_track_with_nothing_is_silent`: fill after the track's samples ran out gives `0.0`, with another track still heard.
  - `a_removed_track_is_silent`.
  - `buffers_of_any_size_become_whole_frames`: cutting 700 then 260 samples yields exactly 2 frames, in order, nothing lost.
  - `three_channels_become_the_first`: `first_channel(&[0.5, 0.1, 0.1, -0.5, 0.1, 0.1], 3, ..)` gives two samples of opposite sign.
  - `a_named_device_that_is_listed_is_itself`, `a_named_device_that_is_absent_is_the_default`, `the_default_choice_is_the_default_even_when_named_alike`, `no_device_resolves_to_none`.
- [ ] **Step 2: Run** `mise exec -- cargo nextest run -p loaf-codecs audio::`. Expected: does not compile.
- [ ] **Step 3: Implement** the types above. `Mix` keeps tracks in a `BTreeMap<TrackId, ..>` so a sum is the same each time.
- [ ] **Step 4: Run** the same command. Expected: all pass. Run `mise run lint`.
- [ ] **Step 5: Commit** `feat(codecs): a call's mix, frames and device choice`.

### Task 2: Prove the voice-processing unit on the headset (gate)

The spike heard right-speed sound only through `AVAudioEngine`. This task proves the unit itself before anything is built on it.

**Files:**
- Modify: `crates/loaf-codecs/Cargo.toml` (macOS: `coreaudio-rs = { version = "=0.14.2", default-features = false, features = ["audio_unit", "core_audio"] }`)
- Create: `crates/loaf-codecs/src/audio/macos.rs`, `audio/macos/unit.rs`, `crates/loaf-codecs/examples/call_audio.rs`

**Interfaces, produced (crate-private):**

```rust
pub(super) enum UnitKind { VoiceProcessing, Output }
pub(super) struct Unit;
impl Unit {
    /// Opens and starts a unit on the devices with these Core Audio ids;
    /// both sides at 48000 Hz. `captured` gets the microphone's buffers,
    /// `fill` is asked for what to play.
    pub(super) fn open(
        kind: UnitKind, input: Option<u32>, output: u32,
        captured: impl FnMut(&[f32], usize /* channels */) + Send + 'static,
        fill: impl FnMut(&mut [f32]) + Send + 'static,
    ) -> Result<Self, AudioError>;
}
```

The unit is `kAudioUnitSubType_VoiceProcessingIO` or `kAudioUnitSubType_HALOutput`. Devices are set with `kAudioOutputUnitProperty_CurrentDevice` (global scope, element 1 the input, element 0 the output), as the spike did. Gain control on. Ducking: `kAUVoiceIOProperty_OtherAudioDuckingConfiguration` with advanced ducking off and the least level, set only where the system has it (macOS 14). Check `coreaudio-rs`'s source in `~/.cargo/registry` for each call before writing `unsafe`; where it has a safe one, use it.

- [ ] **Step 1: Write** `Unit::open` and the example: it opens the unit on the system's default input and output, plays a 440 Hz tone for 10 s, writes the microphone to `call-audio.wav` beside the binary, and prints the frames captured each second.
- [ ] **Step 2: Build** with `mise exec -- cargo build -p loaf-codecs --example call_audio`. Expected: builds, `mise run lint` clean.
- [ ] **Step 3: Ask Chris to run it** with his AirPods as input and output, twice in a row, speaking. Pass: the tone at its true pitch from the first moment, 48000 frames each second, his voice in the file at normal speed with no tone behind it, both runs.
- [ ] **Step 4: If it fails, stop.** Report what was heard and logged to Chris and ask before using `AVAudioEngine`.
- [ ] **Step 5: Commit** `feat(codecs): Apple's voice-processing unit, opened on chosen devices`.

### Task 3: macOS devices and their watch

**Files:**
- Create: `crates/loaf-codecs/src/audio/macos/devices.rs`
- Modify: `crates/loaf-codecs/src/audio.rs`

**Interfaces, produced (public, the same on both platforms):**

```rust
pub fn list_devices() -> Result<AudioDevices, AudioError>;
pub struct DeviceWatch;               // dropped: stops watching
impl DeviceWatch {
    /// `changed` is called, on a thread of the system's, each time the
    /// list or a default changes.
    pub fn start(changed: impl Fn() + Send + Sync + 'static) -> Result<Self, AudioError>;
}
```

Crate-private: `device_id(name: &str, direction) -> Option<u32>`, `default_id(direction) -> Option<u32>`, `FormatWatch::start(device: u32, changed: impl Fn() + Send + Sync + 'static)` over `kAudioDevicePropertyStreamFormat` and `kAudioDevicePropertyNominalSampleRate`.

A device is an input when it has input streams, an output when it has output streams; the AirPods are two devices of one name and are listed once in each list. Listeners are Core Audio property listeners on `kAudioHardwarePropertyDevices`, `kAudioHardwarePropertyDefaultInputDevice` and `kAudioHardwarePropertyDefaultOutputDevice`.

- [ ] **Step 1: Write the test** `the_machine_lists_its_default_among_its_devices` (`#[ignore]`d off macOS hardware like the crate's other machine tests; on a Mac it asserts each default, when present, is in its list).
- [ ] **Step 2: Implement.** **Step 3: Run** `mise exec -- cargo nextest run -p loaf-codecs audio::macos --run-ignored all` on the Mac. Expected: pass.
- [ ] **Step 4: Commit** `feat(codecs): the Mac's audio devices and their changes`.

### Task 4: `CallAudio` on macOS

**Files:**
- Create: `crates/loaf-codecs/src/audio/following.rs`
- Modify: `crates/loaf-codecs/src/audio.rs`, `audio/macos.rs`, `examples/call_audio.rs`

**Interfaces, produced (public):**

```rust
pub struct Stopped { pub device: String, pub error: AudioError }
pub struct CallAudioSinks {
    /// Each cleaned 10 ms microphone frame, on a thread of the crate's,
    /// never the system's audio thread.
    pub microphone: Box<dyn FnMut(&[i16; FRAME_SAMPLES]) + Send>,
    /// Playback stopped and could not be opened again.
    pub playback_stopped: Box<dyn Fn(Stopped) + Send + Sync>,
    /// Capture stopped and could not be opened again.
    pub capture_stopped: Box<dyn Fn(Stopped) + Send + Sync>,
}
pub struct CallAudio;                  // dropped: closes both directions
impl CallAudio {
    #[cfg(target_os = "macos")]
    pub fn open(input: Option<DeviceChoice>, output: DeviceChoice, sinks: CallAudioSinks) -> Result<Self, AudioError>;
    pub fn mix(&self) -> Mix;
    pub fn move_input(&self, input: Option<DeviceChoice>) -> Result<(), AudioError>;
    pub fn move_output(&self, output: DeviceChoice) -> Result<(), AudioError>;
}
```

Crate-private, in `following.rs`, shared by both backends:

```rust
pub(super) enum Told { FormatChanged, DevicesChanged, StreamStopped }
pub(super) enum Step { Nothing, Open, Report }
pub(super) struct Following { /* what is open, whether an open is pending, whether the last open was a second try */ }
impl Following {
    pub(super) fn take_in(&mut self, told: Told, chosen: &DeviceChoice, devices: &AudioDevices) -> Step;
    pub(super) fn opened(&mut self, name: &str);
    pub(super) fn open_failed(&mut self) -> Step;   // Report after the one try
}
```

Behaviour:
- One worker thread owns the unit. System listeners only send a `Told` to it over a channel; everything told while an open is in progress is taken in once it finishes, as one.
- `input` of `None`, or a machine with no input, opens `UnitKind::Output`. With an input it opens `UnitKind::VoiceProcessing`. `move_input` between the two closes one and opens the other.
- The unit's captured buffers go through a `rtrb` ring to the worker's sibling thread, which runs `first_channel` and `FrameCutter` and calls `sinks.microphone`.
- `fill` is `Mix::fill`.
- `DevicesChanged` opens again only when the resolved name differs from what is open: the chosen device went away (the default takes over), came back is not followed here (desktop decides and calls `move_*`), or the choice is `SystemDefault` and the default is another device now.
- `MicrophoneAccessRefused` when `AVCaptureDevice`'s authorisation for audio is denied; `loaf-desktop` already asks through `device_access`, so the crate only reads the status.

- [ ] **Step 1: Write the failing tests** in `following.rs`:
  - `a_burst_of_format_changes_ends_on_the_last_one`: four `FormatChanged` taken in while an open is pending yield one `Open`, then `Nothing`.
  - `a_new_default_is_followed_when_the_default_was_chosen`: `Open`.
  - `a_new_default_changes_nothing_for_a_named_device_still_there`: `Nothing`.
  - `a_named_device_that_went_away_opens_the_default`: `Open`.
  - `a_stopped_stream_is_opened_once_then_reported`: `StreamStopped` gives `Open`; `open_failed` gives `Report`; a later `StreamStopped` after a good `opened` gives `Open` again.
  - `the_last_device_going_away_reports`: no output resolves, `Report`.
- [ ] **Step 2: Run** `mise exec -- cargo nextest run -p loaf-codecs audio::following`. Expected: fail to compile.
- [ ] **Step 3: Implement** `Following`, then `CallAudio` for macOS on it. Point the example at `CallAudio::open` with `--in` and `--out` names.
- [ ] **Step 4: Run** the tests and `mise run lint`. Expected: pass.
- [ ] **Step 5: Run the example on the Mac** with the built-in devices, switching the system's output in Control Center while it plays. Expected: the tone moves to the new output with no message printed.
- [ ] **Step 6: Commit** `feat(codecs): a call's audio on macOS, following its devices`.

### Task 5: `CallAudio` on Linux

**Files:**
- Modify: `crates/loaf-codecs/Cargo.toml` (Linux: `pipewire = { version = "=0.10.1", features = ["v0_3_49"] }`)
- Create: `crates/loaf-codecs/src/audio/linux.rs`, `audio/linux/streams.rs`, `audio/linux/devices.rs`

**Interfaces, produced:** `list_devices` and `DeviceWatch` as in Task 3, and

```rust
#[cfg(target_os = "linux")]
impl CallAudio {
    pub fn open(input: Option<DeviceChoice>, output: DeviceChoice, cleaner: Box<dyn Cleaner>, sinks: CallAudioSinks) -> Result<Self, AudioError>;
}
```

- Devices: PipeWire's registry for `Audio/Source` and `Audio/Sink` nodes by `node.description`, and the `default` metadata's `default.audio.source` and `default.audio.sink` for the defaults. No PipeWire daemon is `AudioError::NoPipeWire` with its text.
- Streams: `loaf-microphone` (capture, 48000 Hz, 1 channel) and `loaf-playback` (playback, 48000 Hz, 2 channels, `media.role = Communication`), each on a thread with its own PipeWire loop. A named device is targeted by `target.object`; `SystemDefault` sets no target, so PipeWire moves the stream with the default by itself. PipeWire converts to the stream's format.
- Each 10 ms the capture thread has a frame and the matching 10 ms the playback thread last filled (kept in a `rtrb` ring as `i16`); it calls `cleaner.clean`, then `sinks.microphone`.
- A stream's `state_changed` to error or unconnected sends `Told::StreamStopped` to the same `Following` Task 4 wrote; a named target that disappears sends `DevicesChanged`.
- Borrow from `origin/claude/linux-voice-chat:crates/loaf-desktop/src/platform/media_engine/audio/pipewire/client.rs` for the registry and stream set-up. Do not bring its `supervise`, its waits or RNNoise.

- [ ] **Step 1: Write the test** `the_machine_lists_its_default_among_its_devices` for Linux (`#[ignore]`d, run on chris-pc).
- [ ] **Step 2: Implement.** Extend the example to pass a cleaner that does nothing.
- [ ] **Step 3: Run on chris-pc** over ssh: `mise run lint`, `mise exec -- cargo nextest run -p loaf-codecs audio:: --run-ignored all` with `XDG_RUNTIME_DIR` of Chris's session. Expected: pass. If libwebrtc's own PipeWire symbols clash at link or load, stop and ask Chris about the fork's loader commit (`0f04696`).
- [ ] **Step 4: Commit** `feat(codecs): a call's audio on Linux, through PipeWire`.

### Task 6: WebRTC's cleaning for Linux

**Files:**
- Create: `crates/loaf-desktop/src/platform/media_engine/audio/cleaner.rs` (`#[cfg(target_os = "linux")]`)

**Interfaces, produced:** `pub(super) struct WebRtcCleaner; impl WebRtcCleaner { pub(super) fn new() -> Self } impl loaf_codecs::audio::Cleaner for WebRtcCleaner`.

`livekit::webrtc::native::apm::AudioProcessingModule::new(true, true, true, true)` (echo cancelling, gain control, high-pass, noise suppression; check the argument order in the fork's `libwebrtc/src/native/apm.rs`). `clean` calls `process_reverse_stream(played, 48000, 2)` then `process_stream(microphone, 48000, 1)`. An error from either is logged once and the frame sent as captured.

- [ ] **Step 1: Write the failing test** `what_the_speakers_played_comes_out_of_the_microphone_quieter`: feed 2 s of a 440 Hz tone as `played` and the same tone at half level as the microphone; the last second's RMS out is below a tenth of its RMS in.
- [ ] **Step 2: Run** on chris-pc. Expected: fails to compile. **Step 3: Implement.** **Step 4: Run.** Expected: pass.
- [ ] **Step 5: Commit** `feat(desktop): the Linux microphone is cleaned by WebRTC's processing`.

### Task 7: The engine on `CallAudio`

**Files:**
- Create: `crates/loaf-desktop/src/platform/media_engine/audio.rs`, `audio/reader.rs`
- Modify: `media_engine.rs`, `media_engine/devices.rs`, `media_engine/voices.rs`, `crates/loaf-desktop/src/messages.rs`, `crates/loaf-desktop/Cargo.toml` (nothing new: `loaf-codecs` is already a dependency)

**Consumes:** everything public from Tasks 1, 3, 4, 5, and `WebRtcCleaner`.

**Produces (in `media_engine`):**

```rust
pub(super) struct ConnectionId(u64);
impl EngineAudio {
    /// Opens the call's audio with the first connection and closes it
    /// with the last. What it returns keeps it open.
    pub(super) fn open(self: &Arc<Self>) -> Result<OpenConnection, MediaError>;
    pub(super) fn audio_devices() -> Result<AudioDevices, AudioDevicesError>;   // core's type
    pub(super) fn choose(&self, direction: AudioDirection, choice: &DeviceChoice) -> Result<(), DeviceNotUsed>;
    pub(super) fn set_microphone_volume(&self, volume: Volume);
    /// The microphone's frames for one connection's source, from now.
    pub(super) fn take_microphone(&self, connection: ConnectionId, source: NativeAudioSource);
    pub(super) fn follow_devices(&self) -> Vec<MediaEvent>;
}
pub(super) struct TrackReader;         // dropped: stops and leaves the mix
impl TrackReader {
    pub(super) fn start(track: RtcAudioTrack, id: TrackId, mix: Mix) -> Self;
}
```

- `EngineAudio` moves from `media_engine.rs` to `audio.rs` with its state and its existing tests; `PlatformAudio`, `list_devices`, `switch_device`, `set_capture_gain` and `set_devices_updated_handler` go. `devices_changed` is marked by a `DeviceWatch` the engine starts with its first connection.
- `open`: the input is the chosen one when access to the microphone is already granted (`device_access`) and the machine has an input, else `None`. `publish_microphone`, after access is granted, calls `move_input(Some(choice))`.
- The microphone: the crate's frames go into a bounded `tokio::sync::mpsc` of 50 frames (`try_send`, a full channel drops the frame); one task multiplies by the volume's gain and calls `capture_frame` on every registered source. The track is made from `NativeAudioSource::new(AudioSourceOptions { echo_cancellation: false, noise_suppression: false, auto_gain_control: false }, 48_000, 1, 0)`.
- Remote tracks: on `RoomEvent::TrackSubscribed` with an audio track, `TrackReader::start` with `NativeAudioStream::new(track, 48_000, 2)`, pushing each frame's samples as `f32` into the mix; on `TrackUnsubscribed`, dropped. `TrackId` is the connection's id in the high 32 bits and a counter per connection in the low.
- Volumes: `play_at` calls `mix.set_gain` for that identity's tracks of that sound, now and as they start; `track.rtc_track().set_volume` goes. `voices.rs`'s `track_volume` becomes `played_gain(PlayedVolume) -> f32` and `capture_gain` keeps its name, returning the factor for the microphone task.
- `follow_devices` keeps its logic on `Listed`, built from the crate's `AudioDevices`; where it called `switch_device` it calls `move_input` / `move_output`. A chosen `SystemDefault` is left to the crate and only `in_use`'s name is refreshed.
- `From<loaf_codecs::audio::AudioError>` for `MediaError` (`NoAudioOutput`), `MicrophoneError` (`NotTaken` / the refused variant that exists), `DeviceNotUsed`, `AudioDevicesError`. `AudioError::NoPipeWire` reads through `messages::no_pipewire()`: `can't play the call: PipeWire isn't running on this computer`.
- `sinks.capture_stopped` becomes `MediaEvent::MicrophoneNotSent` with the reason. `sinks.playback_stopped` is held for Task 8.

- [ ] **Step 1: Write the failing tests** in `audio.rs` and `reader.rs`, against a fake in place of `CallAudio` behind a small private trait (`open`, `move_input`, `move_output`, `mix`):
  - `tracks_of_two_connections_play_apart`: the same counter on two connections gives two `TrackId`s and both are heard in one fill.
  - `one_connection_closing_keeps_the_sound`: two `open`s, one dropped, the fake is still open; the second dropped closes it.
  - `frames_nobody_takes_are_dropped`: 500 frames sent with no task reading leave 50 waiting.
  - `an_input_that_appears_is_opened`: opened with no input, then a devices change listing one with the microphone published calls `move_input(Some(..))`.
  - `a_chosen_device_that_went_away_moves_to_the_default_and_says_so`: `move_output(SystemDefault)` and one `MediaEvent::DeviceFellBack`.
  - `a_new_default_moves_nothing_here`: chosen `SystemDefault`, default changes, no `move_*` call and no event.
  - `each_audio_error_reaches_its_core_error`: one assertion per `From`.
  - The moved `EngineAudio` and `devices.rs` tests still pass.
- [ ] **Step 2: Run** `mise exec -- cargo nextest run -p loaf-desktop media_engine`. Expected: fail to compile.
- [ ] **Step 3: Implement.** **Step 4: Run** `mise run test` and `mise run lint` on the Mac and on chris-pc. Expected: pass on both.
- [ ] **Step 5: Run the app on the Mac** (check `pgrep` first), join a call with a second client on the built-in devices: both directions heard, mute works, a person's volume slider changes how loud they are, the picker moves the output mid-call. Take a screenshot of the call in progress.
- [ ] **Step 6: Commit** `feat(desktop): a call's audio is captured and played by Loaf`.

### Task 8: Playback that stopped

**Files:**
- Modify: `crates/loaf-core/src/ports/media_engine.rs` (or where `MediaEvent` is defined), `crates/loaf-core/src/calls/connections.rs`, `calls/link.rs`, `calls.rs`, `crates/loaf-desktop/src/platform/media_engine/audio.rs`, `messages.rs`, and the call's banner in `features/shell/`

**Interfaces, produced:** `MediaEvent::PlaybackStopped { output: DeviceName, reason: String }`; on `Call`, what the app reads to show it, on the pattern `MicrophoneNotSent` already follows there (read `connections.rs:743` and mirror it); cleared when the output plays again: the next `DeviceFellBack` for the output, or an output chosen that opens.

- [ ] **Step 1: Ask Chris** who draws the banner and its final words (proposed: `{output} stopped playing: {reason}`). Build the core half while waiting; do not draw.
- [ ] **Step 2: Write the failing core tests:** `playback_that_stopped_keeps_the_call_and_reaches_the_app`, `an_output_picked_afterwards_clears_it`.
- [ ] **Step 3: Implement** core and the desktop's event from `sinks.playback_stopped`. **Step 4: Run** `mise run test`. Expected: pass.
- [ ] **Step 5: Draw the banner** as Chris answered, with Loaf components from `ui/` only; screenshot it with the fake engine reporting a stop.
- [ ] **Step 6: Commit** `feat: a call says when its sound stopped`.

### Task 9: Specs, the checks in Chris's hands, the pull request

**Files:**
- Modify: `docs/superpowers/specs/2026-12-24-voice-audio-design.md` (every statement that WebRTC's device module captures, plays or lists devices; its "The patch" section where `set_capture_gain`, `set_volume` and the device report are no longer used), `docs/superpowers/specs/2027-01-01-call-audio-design.md` (anything the build decided)

- [ ] **Step 1: Correct the specs.** `grep -n "audio device module\|PlatformAudio\|set_capture_gain\|devices_updated" docs/superpowers/specs/*.md` and fix each.
- [ ] **Step 2: Hand Chris the spec's "In Chris's hands" list**, macOS then Linux, and fix what it finds.
- [ ] **Step 3: Rebase onto #12** when Chris says it is finished.
- [ ] **Step 4: Ask Chris before pushing.** Open the PR against `claude/screenshare-wayland-f48c65` (or #12's branch once rebased), card URL in the body, move the card to Code Review, bind the PR and leave it for review.
