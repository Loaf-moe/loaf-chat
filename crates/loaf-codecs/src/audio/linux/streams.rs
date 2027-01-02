//! The two streams of a call's audio in `PipeWire`: what it plays and
//! what it captures.

use alloc::string::{String, ToString as _};
use alloc::vec::Vec;
use core::cell::RefCell;

use kodecs_pipewire::core::CoreRc;
use kodecs_pipewire::keys;
use kodecs_pipewire::properties::properties;
use kodecs_pipewire::spa::param::ParamType;
use kodecs_pipewire::spa::param::audio::{AudioChannel, AudioFormat, AudioInfoRaw, MAX_CHANNELS};
use kodecs_pipewire::spa::pod::{Object, PodBuf, Value};
use kodecs_pipewire::spa::utils::SpaTypes;
use kodecs_pipewire::stream::{
    Connect, Direction, Input, InputStream, Output, OutputStream, StreamFlags, StreamListener, StreamRc, StreamState,
};

use super::connection::words;
use crate::audio::{PLAYED_CHANNELS, SAMPLE_RATE};

/// What the playback's node is called.
const PLAYBACK: &str = "loaf-playback";

/// What the capture's node is called.
const CAPTURE: &str = "loaf-microphone";

/// How much `PipeWire` is asked to carry at a time: 10 ms.
const LATENCY: &str = "480/48000";

/// Bytes in one played sample, a 32-bit float.
const PLAYED_SAMPLE_BYTES: usize = 4;

/// Bytes in one played frame: a sample for each ear.
const PLAYED_FRAME_BYTES: usize = PLAYED_SAMPLE_BYTES * PLAYED_CHANNELS;

/// A stream and what hears it, kept until dropped.
pub(super) struct Running<D: Direction> {
    /// Hears the stream's buffers and state.
    _listener: StreamListener<D>,
    /// The stream.
    _stream: StreamRc<D>,
}

/// The format a stream with `channels` channels of `format` samples is
/// made in, at the rate the crate's edge has. `PipeWire` converts from
/// and to it.
fn format_of(format: AudioFormat, channels: &[AudioChannel]) -> Result<PodBuf, String> {
    let mut info = AudioInfoRaw::new();
    info.set_format(format);
    info.set_rate(SAMPLE_RATE);
    info.set_channels(u32::try_from(channels.len()).unwrap_or(u32::MAX))
        .map_err(|error| words(&error.into()))?;
    let mut position = [AudioChannel::Unknown; MAX_CHANNELS];
    for (place, channel) in position.iter_mut().zip(channels) {
        *place = *channel;
    }
    info.set_position(position);
    PodBuf::new(&Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    }))
    .map_err(|error| error.to_string())
}

/// A stream named `name` of `category`, on the node `target` or on the
/// system's default for `None`.
fn stream<D>(core: &CoreRc, name: &str, category: &str, target: Option<&str>) -> Result<StreamRc<D>, String>
where
    D: Direction,
{
    let mut props = properties! {
        *keys::MEDIA_TYPE => "Audio",
        *keys::MEDIA_CATEGORY => category,
        *keys::MEDIA_ROLE => "Communication",
        *keys::NODE_NAME => name,
        *keys::NODE_LATENCY => LATENCY,
        *keys::APP_NAME => "Loaf",
    };
    if let Some(target) = target {
        props
            .insert(*keys::TARGET_OBJECT, target)
            .map_err(|error| words(&error))?;
    }
    StreamRc::new(core.clone(), name, props).map_err(|error| words(&error))
}

/// Plays on the node `target`, or the system's default for `None`:
/// stereo at the crate's rate. `fill` is asked for each batch of
/// interleaved samples as it is played, and `state` told each state the
/// stream comes to, both on the connection's thread.
///
/// # Errors
///
/// `PipeWire` doesn't make or connect the stream, in its own words.
pub(super) fn play(
    core: &CoreRc,
    target: Option<&str>,
    fill: impl Fn(&mut [f32]) + 'static,
    state: impl Fn(StreamState) + 'static,
) -> Result<Running<Output>, String> {
    let stream: OutputStream = stream(core, PLAYBACK, "Playback", target)?;
    let samples = RefCell::new(Vec::new());
    let listener = stream
        .add_listener_local()
        .state_changed(move |_, _, now| state(now))
        .process(move |process| {
            let Some(mut buffer) = process.dequeue_buffer() else {
                return;
            };
            let requested = usize::try_from(buffer.requested()).unwrap_or(usize::MAX);
            let Some(bytes) = buffer.data_mut(0) else {
                return;
            };
            let (frames, _) = bytes.as_chunks_mut::<PLAYED_FRAME_BYTES>();
            // Asked for nothing in particular, the whole buffer is filled.
            let count = if requested == 0 {
                frames.len()
            } else {
                requested.min(frames.len())
            };
            let mut samples = samples.borrow_mut();
            samples.clear();
            samples.resize(count.saturating_mul(PLAYED_CHANNELS), 0.0_f32);
            fill(&mut samples);
            let played = frames
                .iter_mut()
                .flat_map(|frame| frame.as_chunks_mut::<PLAYED_SAMPLE_BYTES>().0);
            for (sample, bytes) in samples.iter().zip(played) {
                #[expect(clippy::little_endian_bytes, reason = "the format asked for is little-endian floats")]
                let le = sample.to_le_bytes();
                *bytes = le;
            }
            if let Some(chunk) = buffer.chunk_mut(0) {
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = i32::try_from(PLAYED_FRAME_BYTES).unwrap_or(i32::MAX);
                *chunk.size_mut() = u32::try_from(count.saturating_mul(PLAYED_FRAME_BYTES)).unwrap_or(u32::MAX);
            }
        })
        .register();
    let format = format_of(AudioFormat::F32LE, &[AudioChannel::FL, AudioChannel::FR])?;
    stream
        .connect(Connect {
            id: None,
            flags: StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            params: &[&*format],
        })
        .map_err(|error| words(&error))?;
    Ok(Running {
        _listener: listener,
        _stream: stream,
    })
}

/// Captures the node `target`, or the system's default for `None`: one
/// channel of 16-bit samples at the crate's rate. `captured` is given each
/// batch of samples, and `state` told each state the stream comes to, both
/// on the connection's thread.
///
/// # Errors
///
/// `PipeWire` doesn't make or connect the stream, in its own words.
pub(super) fn capture(
    core: &CoreRc,
    target: Option<&str>,
    captured: impl Fn(&[i16]) + 'static,
    state: impl Fn(StreamState) + 'static,
) -> Result<Running<Input>, String> {
    let stream: InputStream = stream(core, CAPTURE, "Capture", target)?;
    let samples = RefCell::new(Vec::new());
    let listener = stream
        .add_listener_local()
        .state_changed(move |_, _, now| state(now))
        .process(move |process| {
            while let Some(buffer) = process.dequeue_buffer() {
                let Some(data) = buffer.datas().first() else {
                    continue;
                };
                let (Some(bytes), Some(chunk)) = (data.data(), data.chunk()) else {
                    continue;
                };
                let filled = usize::try_from(chunk.offset())
                    .ok()
                    .zip(usize::try_from(chunk.size()).ok())
                    .and_then(|(offset, size)| bytes.get(offset..offset.checked_add(size)?));
                let Some(filled) = filled else {
                    continue;
                };
                let mut samples = samples.borrow_mut();
                samples.clear();
                #[expect(
                    clippy::little_endian_bytes,
                    reason = "the format asked for is little-endian 16-bit samples"
                )]
                samples.extend(filled.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)));
                captured(&samples);
            }
        })
        .register();
    let format = format_of(AudioFormat::S16LE, &[AudioChannel::Mono])?;
    stream
        .connect(Connect {
            id: None,
            flags: StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            params: &[&*format],
        })
        .map_err(|error| words(&error))?;
    Ok(Running {
        _listener: listener,
        _stream: stream,
    })
}

/// Why a stream that came to the state `now` stopped; `None` while it
/// hasn't.
pub(super) fn stop_reason(now: &StreamState) -> Option<String> {
    if let StreamState::Error(text) = now {
        Some(text.clone())
    } else {
        None
    }
}
