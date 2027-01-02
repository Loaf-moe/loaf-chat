# A call's audio, captured and played by Loaf

Date: 2027-01-01
Status: approved by Chris 2027-01-01
Plan: [call audio](../plans/2027-01-01-call-audio.md)
Stacked on: `claude/screenshare-wayland-f48c65` (PR 64, #11); rebased onto
#12 (`claude/musing-morse-cc0c35`) when that is finished. This is #13.
Card: https://app.basecamp.com/6302925/buckets/49261264/card_tables/cards/10651024201
Builds on: [speaking in a call](2026-12-24-voice-audio-design.md),
[Loaf's own video codec crate](2026-12-27-hardware-video-codecs-design.md)
Corrects: the "Known defect" section of the voice audio doc, which this
work closes.

## Why

On 2027-01-01 a call on AirPods Pro played everyone low and slow, and the
microphone was sent at the wrong rate too. The cause is in libwebrtc's
macOS audio device, which Loaf downloads prebuilt and cannot change (see
the voice audio doc). Chris, 2027-01-01: "We will own audio." and "lets
move our audio stack into loaf-codecs".

Today every call's audio, on macOS and on Linux, is libwebrtc's audio
device module, reached through `livekit::PlatformAudio` in
`loaf-desktop`'s `media_engine.rs`: it lists devices, captures, cancels
echo, mixes, plays and switches devices. Loaf has no audio device code of
its own on this stack.

## Goals

- Loaf captures the microphone and plays the call on macOS and Linux.
  libwebrtc's audio device module is never opened.
- The code lives in `loaf-codecs`.
- Capture and playback each follow their device's format whenever it
  changes during a call. A Bluetooth headset plays and is heard at the
  right speed and pitch.
- macOS cleans the microphone with Apple's voice processing; Linux with
  WebRTC's audio processing (Chris, 2027-01-01: "Option 1").
- On macOS other apps' sound is lowered as little as the system allows
  during a call (Chris, 2027-01-01: "Least lowering").
- What the person sees stays as it is: the same picker, volumes, mute
  and banners, with one banner added for a call whose sound stops.

## Non-goals

- Opus. libwebrtc goes on encoding and decoding the call's sound, and
  keeps the jitter buffer and the network. There is no hardware Opus on a
  desktop, and the fork has no way to take or give Opus packets.
- New controls. No switch for cleaning, gain control or noise handling in
  this slice (Chris: "We can add controls ... later"). On macOS only "all
  cleaning" and "gain control" can ever be switches; Chris accepted that.
- The Linux PipeWire voice work on the other arm of the stack (PR 54).
  It is someone else's and rebases onto this (Chris: "they'll be forced
  to rebase"). Its code may be borrowed from; nothing here builds on it.
- Sounds outside a call, iOS, Windows.

## Anti-goals

- A timer, retry or watchdog of ours around a stream. A stream that
  fails is reported once.
- A workaround that keeps libwebrtc's device code for one direction or
  one platform.
- Polling a device's format. Each backend is told of a change by its
  system and acts on that.
- A per-sample lock, allocation or log line on a system audio thread.

## Constraints

- Dart, Rust or Swift only; this is Rust. No C++ and no change to the
  LiveKit fork is planned. If the Linux build needs the fork's PipeWire
  loader commit (see "Linux"), moving the pin is Chris's call.
- `loaf-codecs` denies `unsafe` and lifts it on one named module per
  platform with `#[expect]`, as its VideoToolbox bridge does. A vetted
  crate that wraps the system API comes before any `unsafe` of ours.
- Linux works inside the Flatpak sandbox first.
- Core's `MediaEngine` and `MediaConnection` ports keep their methods.
  `MediaEvent` gains one event, for playback that stopped.

## What the spike proved

A throwaway Swift program, run on Chris's Mac with AirPods Pro 3 as the
default input and output (macOS 27.0.1), 2027-01-01. It is not product
code and is not kept.

- The headset is two Core Audio devices: an input of 1 channel and an
  output of 2. Idle, the input reports 24000 Hz and the output 48000 Hz.
- When its microphone opens the input flaps 24000, 48000, 24000, 48000 Hz
  within 300 ms and settles at 48000 Hz. The output was seen at both
  48000 Hz and 24000 Hz, 2 channels, depending on what had it open. A
  48000 to 24000 Hz change on a 2-channel output is the change libwebrtc
  refuses, and gives half-speed playback.
- A plain capture and playback through Apple's audio engine kept the
  tone's pitch and delivered exactly 48000 frames a second.
- Apple's voice-processing audio unit (`kAudioUnitSubType_VoiceProcessingIO`)
  initialised and started on: the built-in microphone and speakers, the
  system defaults, the AirPods chosen by id, and the AirPods' microphone
  with the built-in speakers.
- Through `AVAudioEngine` with voice processing on, the engine refused to
  start (`-10875` at the output node) until its mixer was joined to the
  output node explicitly at 48000 Hz stereo. With that it delivered 48000
  frames a second; the recording held Chris's voice at a healthy level
  and none of the tone that was playing in his ears, and he heard it
  back at its normal speed and pitch.
- With voice processing on, the microphone comes as 3 identical channels.
- Not proved: what the voice-processing unit does by itself when a
  device's format changes while it runs, and the engine path with
  separately chosen devices.

## Approaches

1. **Loaf owns devices, cleaning and the mix; libwebrtc keeps Opus and
   the network.** Chosen by Chris ("Approach A is looking pretty nice").
   No fork change. Frames cross to LiveKit through what the fork already
   has: `NativeAudioSource` to send, `NativeAudioStream` to read each
   remote track.
2. **The same, and Loaf encodes and decodes Opus.** Set aside: it needs
   new C++ in the fork for encoded audio in and out, and Loaf would own
   the jitter buffer and loss concealment, for the same software codec at
   the same cost.
3. **A Core Audio backend for macOS only.** Dropped: Linux would stay on
   libwebrtc's PulseAudio and ALSA module, a stack half moved.

For the microphone's cleaning: Apple's voice processing on macOS and
WebRTC's on Linux (chosen), against WebRTC's on both, which would give
each process its own switch on macOS and ignore what the system provides.

## How sound moves

### Sending the microphone

1. `loaf-codecs` captures the chosen input and cleans it.
2. It hands `loaf-desktop` 10 ms frames: 48000 Hz, 1 channel, 16-bit.
3. `loaf-desktop` multiplies by the microphone volume and gives each frame
   to the `NativeAudioSource` the microphone track is made from.

Capture runs for the whole call, muted or not, as the voice audio doc
decided. A call joined without a microphone (none on the machine, or
access refused) opens playback alone.

### Playing the call

1. `loaf-desktop` reads every subscribed remote audio track, voices and
   shares' sound, with a `NativeAudioStream` at 48000 Hz, 2 channels.
2. It pushes each track's samples into `loaf-codecs`'s mix under the
   track's key, with the gain core set for that person's voice or share.
   `RtcAudioTrack::set_volume` is no longer what sets a person's volume.
3. The backend's playback callback fills from the mix: every track
   summed, held at full scale, silence where a track has nothing.
4. A track holding more than 100 ms unplayed loses its oldest samples,
   so a track that arrives faster than the device plays never falls
   further behind. (The rule PR 54's mix uses.)

With the platform device module never acquired, LiveKit 0.15 runs
libwebrtc's playout without a device, which is what drives decoding;
PR 54 plays a call this way.

## The crate

`loaf-codecs` gains an `audio` module beside its video. Its doc line
grows to cover it: the crate still knows nothing of a call, a window or a
network.

### What it offers

Names are the builder's; the shape is this.

- **The machine's devices**: the inputs and outputs by name, and which is
  the system default of each. A watch that reports when the list or a
  default changes, told by the system (Core Audio's property listeners,
  PipeWire's registry and default metadata).
- **A call's audio, opened on a chosen input and output** (each a named
  device or the system default; the input optional). One value, because
  on macOS capture and playback are one unit. It gives:
  - the microphone's cleaned frames, as they are captured;
  - the mix: push a track's samples, set a track's gain, remove a track;
  - moving to another input or output while open;
  - a report when a stream stops for good, with the system's own reason;
  - a report each time playback opens on a device, which is how the
    desktop knows a stopped call plays again.
- **Following the device**, unseen (Chris, 2027-01-01: "We should
  transparently handle output changes."). When the device in use changes
  format, or the system default changes while the default is what was
  chosen, the backend re-opens on it itself. No event leaves the crate
  and nothing is shown: the call goes on, on the output as it now is.
  The same holds for the input. What crosses the crate's edge is always
  48000 Hz.

`loaf-desktop` keeps what it has for choosing: which device was picked,
falling back to the default when a device goes and staying there for
the rest of the call; the choice itself is kept for the next call
(`media_engine/devices.rs`), now fed by this crate's watch.

### macOS

- Apple's voice-processing audio unit, one for capture and playback,
  opened on the chosen devices. My call over `AVAudioEngine`: the spike
  started the unit on every pair of devices tried, it takes each device
  by id, and its pull and push callbacks are the shape of the mix and of
  the microphone's frames. The engine needed an undocumented connection
  to start at all.
- Loaf asks the unit for 48000 Hz on both sides; the unit converts to
  and from each device.
- Gain control on, as today's call has it. Echo cancelling and noise
  handling are the unit's own; the person's Mic Mode in Control Center
  applies.
- Other apps' sound: `kAUVoiceIOProperty_OtherAudioDuckingConfiguration`
  at its least level, advanced ducking off, on macOS 14 and later. Below
  14 the system's default lowering applies.
- The microphone's 3 identical channels are sent as 1.
- A call without a microphone opens a plain output unit on the chosen
  output: no voice processing, nothing lowered.
- **The join.** Today `connect` opens the output and `publish_microphone`
  later asks for access and opens the input. Here `connect` opens the
  voice-processing unit at once when the machine has an input and access
  to the microphone is already granted, so a join has one unit from the
  start and no gap. Otherwise it opens the plain output, and the unit is
  opened in its place when the microphone is first published (access
  just granted, or an input appeared): one re-open, heard as a short
  gap. When the last input goes mid-call the plain output takes over the
  same way. The microphone's frames are dropped until the track is
  published.
- **Proved first.** The spike heard right-speed sound through
  `AVAudioEngine`; the unit itself was only started. The backend's first
  task is the unit alone, run on Chris's AirPods: a tone out and the
  microphone in at the right speed through the headset's first 300 ms,
  and again after a close and re-open. If it fails, the builder stops
  and asks Chris before falling back to `AVAudioEngine`.
- Core Audio tells the backend of a format change on either device and
  of a new default; the backend closes and opens the unit on it.
- `unsafe` stays in one module, as `macos/bridge.rs` does for video.

### Linux

- Two PipeWire streams: capture from the chosen input, playback on the
  chosen output with the media role Communication. PipeWire converts each
  to the 48000 Hz the stream asks for, and tells the stream when its
  format or target changes.
- The cleaning step is WebRTC's audio processing module from the fork's
  `libwebrtc` crate (`AudioProcessingModule`): echo cancelling with the
  played mix as the far end, high-pass, noise suppression, gain control,
  all on, as today's call has them. No RNNoise.
- `loaf-codecs` depends on none of LiveKit, GPUI or Matrix, the rule the
  hardware codecs work set. So the crate defines the cleaning step as a
  trait, called once per 10 ms frame with what was played, and
  `loaf-desktop` supplies the one that runs WebRTC's module.
- The share's sound on Linux leaves out Loaf's own playback by Loaf's
  process (`screen_capture/linux/sound.rs`). The call's playback stream
  is Loaf's process too, so a share must still not carry the call.
- As built: the crate talks to PipeWire through `kodecs-pipewire`,
  Loaf's client that loads `libpipewire-0.3.so.0` at run time, the one
  the share already uses. Nothing of PipeWire's is needed to build, and
  libwebrtc's own copies of PipeWire's functions are never involved, so
  the fork's loader commit (`0f04696`) is not needed and the pin stays.
- As built: both streams run on one thread, `loaf-audio`, on one
  PipeWire loop. The playback callback fills from the mix and keeps the
  last 100 ms it played; the capture callback cuts 10 ms frames, hands
  each to the cleaner with the 10 ms played beside it, then to the sink.
  Each stream asks PipeWire for 10 ms at a time (`node.latency`).
- As built: a stream on "system default" names no target, and PipeWire
  moves it when the default changes. A named device is targeted by its
  node's name (`target.object`); one the machine doesn't have opens on
  the default. Devices are listed by `node.description`, and the defaults
  come from the `default` metadata, or the node PipeWire prefers most
  while none is set.
- As built: a stream PipeWire stops with an error is opened again once
  when sound had flowed through it, and reported otherwise. A lost
  connection to PipeWire reports both directions stopped.

### Errors

One typed error for the audio side, `AudioError`, a variant for each
outcome a caller handles differently: the machine has no input
(`NoInput`), no output (`NoOutput`), PipeWire isn't running
(`NoPipeWire`), and the system refused an operation (`Refused`), which
keeps what was refused and the system's code and text whole (an
`OSStatus`, PipeWire's words). A named device that isn't there is no
error: the choice resolves to the default. Access to the microphone is
asked by the desktop's `device_access` before capture is opened, so the
crate has no variant for it.
`loaf-desktop` maps them to core's `MediaError`, `MicrophoneError`,
`DeviceNotUsed` and `AudioDevicesError` with `From`. What the person
reads names the device and the cause, as those errors do today.

### Threads

The system calls the backend on its own audio thread. There the backend
only copies samples through a wait-free single-producer ring or fills
from the mix under a lock that is never held across anything but a copy.
Cleaning on Linux runs on the capture stream's thread, 10 ms at a time.
On macOS the captured samples cross a ring to a thread of the crate's,
which cuts them into frames and calls the desktop's sink with each; the
sink gives the frame straight to each connection's `NativeAudioSource`,
which queues nothing. Nothing is awaited on an audio thread.

## When the call's sound stops

Chris, 2027-01-01: "A banner", over ending the call or only logging it.

- The two rules, in Chris's words (2027-01-01): "If our device isn't
  available we fallback to the default device. If we're on the default
  and the default changes, we switch to the new default." They hold for
  the input and the output, at the join and during the call, and when a
  stopped stream is opened again.
- "Default" and the device that happens to be the default are two
  choices (Chris, 2027-01-01), as core's `DeviceChoice` and the picker
  already have them: the row "System default (MacBook Pro Speakers)" and
  the row "MacBook Pro Speakers". The first follows the default wherever
  it goes. The second stays on that device when the default moves, and
  falls back only when the device itself isn't available. The crate's
  open and move calls take the same two-way choice; a backend never
  turns "default" into a device's name and keeps that.
- Capture that stops for another reason is the event core has:
  `MediaEvent::MicrophoneNotSent`, with the system's reason.
- Playback that stops for another reason is first opened again, once,
  on the output as it is chosen now, by the backend itself and unseen.
  Only when the system refuses that open is it reported. That is new:
  `MediaEvent` gains an event carrying the output's name and the
  system's reason whole. Core keeps the call up and offers it to the app
  as it does the microphone's.
- The app shows a banner that names the output and the reason. Proposed
  sentence, on the pattern of the microphone's: "AirPods Pro stopped
  playing: {the system's text}". Its look and final words are the design
  system session's, with Chris; the builder asks before drawing it.
- Playback starts again when the person picks an output or the devices
  change, through the paths that exist. Nothing retries by itself.
- As built: the events are `MediaEvent::PlaybackStopped(PlaybackStopped)`
  and `MediaEvent::PlaybackResumed`. `PlaybackStopped` holds the output's
  name (`None` when the machine had no output left) and the system's
  reason. Core keeps it on the call as `Call::playback_stopped` until the
  engine says the sound plays again, which it does the first time
  playback opens after a stop. Every connection of the call reports it;
  the call holds one.

## Linux without PipeWire

Chris, 2027-01-01: "PipeWire only". A machine without PipeWire can't
join a call: `connect` fails with `MediaError::NoAudioOutput`.
libwebrtc's PulseAudio and ALSA module is not kept as a fallback.

As built, the person reads the sentence every output that doesn't open
has, with the crate's error as its cause: "Couldn't open the audio
output: PipeWire isn't running on this computer: {PipeWire's own
words}." The proposed "can't play the call: …" wording is not used.

## Desktop

- `media_engine.rs` loses `PlatformAudio`, `set_capture_gain`,
  `set_devices_updated_handler` and the two `switch_*_device_by_index`
  calls. Its audio moves to `media_engine/audio.rs`, a thin wiring of
  the crate to LiveKit: a source for the microphone, a reader per remote
  track, the gains.
- The microphone track is made from a `NativeAudioSource` with
  libwebrtc's own processing options off; the frames are already clean.
- `LocalAudioTrack` mute is unchanged.
- Who is speaking is unchanged: it comes from LiveKit.

## What the user sees

A call on a Bluetooth headset sounds right. One new banner, when the
call's sound stops (above). During a call
on macOS other apps stay close to their own volume. The macOS microphone
indicator is lit for the whole call, as before.

## Tests

- The mix: tracks sum, a gain applies and applies to a track that comes
  later, a track is played once, a removed track is silent, a sum too
  loud is held at full scale, a track that falls behind loses its oldest.
- Channel and frame handling: device frames of any size become 10 ms
  frames; 3 channels become 1.
- Device following in `loaf-desktop` keeps its tests, run against the
  crate's device list through a fake.
- Linux cleaning: a far-end signal fed to both sides comes out of the
  microphone's frames quieter than it went in.
- Error mapping: each crate error reaches the core error its `From`
  names.
- Core: playback that stopped keeps the call up and reaches the app; a
  new output picked afterwards plays again.
- No test of a label, a rate or a duration against its own literal.

### In Chris's hands, at the end

macOS, in a real call with a second client:

- AirPods as input and output: both directions at normal speed and pitch.
- AirPods' microphone with the built-in speakers, and the reverse.
- Built-in microphone and speakers, no headphones: the other side does
  not hear itself.
- Connect the AirPods mid-call and pick them; take them off mid-call.
- Music playing in another app stays close to its volume through a join.
- A join with microphone access refused still plays the call.

Linux (the AMD machine, Flatpak): a call both ways, speakers with no
headphones, a device picked and removed mid-call, and a share that
carries an app's sound and not the call.

## Order of the work

The [plan](../plans/2027-01-01-call-audio.md) has it task by task.

1. The `audio` module's types, the mix and the frame handling, with
   their tests.
2. The voice-processing unit proved alone on the headset.
3. macOS: the devices and their watch, then the call's audio.
4. Linux: the same through PipeWire, then WebRTC's cleaning step.
5. `loaf-desktop` on the crate, on both platforms at once;
   `PlatformAudio` gone. The crate's example program is how each backend
   is heard before this.
6. Core's event for playback that stopped, and its banner once its look
   is settled.
7. The voice audio doc's statements that WebRTC's device module captures
   and plays, corrected in the same change.

## Left to the builder

- Names, module layout, how frames and reports are carried.
- Which crates wrap Core Audio's audio unit and its property listeners,
  and which ring buffer; each vetted before any `unsafe` of ours.
- How the unit is re-opened on a format change without a gap longer
  than the system's own.
- Whether the fork's PipeWire loader commit is needed (ask before the
  pin moves).

## Decided while building

- macOS, device list: while a voice-processing unit is open in this
  process, Core Audio lists a private aggregate device and gives
  outputs an input stream (the echo reference): the call's output, and
  with a headset as the call's devices the Mac's own speakers too. The
  crate lists only devices that can be a system default, and remembers
  which devices only played before the unit opened, so the list is the
  same with a call open as without.
- macOS, format changes: the unit is opened again only when the device's
  nominal rate differs from the rate read when it was opened, so a
  headset that announces its format repeatedly doesn't re-open in a loop.
- A stream that stops after sound had flowed is opened again once; one
  that stops before any sound flowed is reported.
- A named device that comes back is followed by the crate. The desktop
  keeps the call on the fallback by passing "system default" after a
  device went away, and reports the fallback as before.
- A microphone that can't be opened leaves the call playing: the crate
  says capture stopped and opens playback alone.
- The microphone's volume is a gain the desktop applies to each frame,
  held within 16 bits. WebRTC's capture gain went with its processing.
- The desktop's audio is written against a small trait over the crate
  (`Backend`), so its rules (one call's audio shared by the connections,
  fallback, moves) are tested on a fake machine.
- A remote track's name in the mix is its connection's number and a
  count of the tracks that connection has played.

- The cleaner is given the played samples to work in (`&mut`), because
  WebRTC's processing takes its far end that way; nothing reads them
  afterwards.

## Calls made while writing this

Marked so Chris can overrule them:

- The voice-processing audio unit, not `AVAudioEngine`, on macOS.
- On Linux the cleaning step is a trait of the crate's that
  `loaf-desktop` implements with WebRTC's processing, so `loaf-codecs`
  takes no LiveKit dependency. (The draft Chris approved had the crate
  depend on `libwebrtc`; changed while planning, to keep the earlier
  rule.)
- Linux has no RNNoise: today's Linux call has none.
- A person's volume is applied in Loaf's mix, no longer by
  `RtcAudioTrack::set_volume`.
- The microphone volume is applied by `loaf-desktop` after cleaning.
- A call with no microphone plays through a plain output unit on macOS.
- On macOS a join opens capture at `connect` when access is already
  granted, moments before the microphone is published.
- Below macOS 14 other apps are lowered by the system's default.
- No retry of a stream that stops: it is reported, as a device that
  fails is today.
- The two proposed sentences: the stopped-playback banner's, and the
  one for a machine without PipeWire.
- "Transparently" is read as: a change of format or of the system
  default shows nothing, and a stopped stream is opened again once
  before any banner. A chosen device that disappears still shows the
  fallback notice the voice audio doc decided.
