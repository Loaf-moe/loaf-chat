//! The sound a screen share sends: the playback of the apps it shares,
//! linked into a capture node of Loaf's own, which anyone can patch
//! further in a graph tool.

/// Which links the share's node wants.
mod patch;

use alloc::rc::Rc;
use core::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::process;

use pipewire::channel::{Receiver, Sender, channel};
use pipewire::client::{Client, ClientListener};
use pipewire::context::ContextRc;
use pipewire::core::{CoreRc, PW_ID_CORE};
use pipewire::keys;
use pipewire::link::Link;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::registry::{GlobalObject, Listener as RegistryListener, RegistryRc};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::sys::{SPA_AUDIO_CHANNEL_FL, SPA_AUDIO_CHANNEL_FR};
use pipewire::spa::utils::dict::DictRef;
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{StreamBox, StreamFlags, StreamState};
use pipewire::types::ObjectType;

use self::patch::{Change, Patch, Seen};
use super::client::{PipeWireError, Started, StreamThread, load, on_thread, take_captured};
use super::pipeline::to_sixteen_bits;
use crate::platform::screen_capture::{SOUND_CHANNELS, SOUND_RATE, SoundSource};

/// What Loaf's share sound node is called.
const NODE: &str = "loaf-share-sound";

/// Samples in 10 ms of the share's sound, every channel's.
#[expect(clippy::as_conversions, reason = "a small u32; `TryFrom` isn't const")]
const CHUNK_SAMPLES: usize = SOUND_RATE.div_euclid(100).saturating_mul(SOUND_CHANNELS) as usize;

/// The shared apps' sound, captured on a thread of its own while this is
/// kept. The links Loaf made don't linger: they go with its connection to
/// `PipeWire` when it is dropped.
pub(in crate::platform::media_engine) struct ShareSoundCapture {
    /// Tells the thread whose sound to take.
    sources: Sender<SoundSource>,
    /// The thread; dropped last.
    _thread: StreamThread,
}

impl ShareSoundCapture {
    /// Captures `source`'s sound, handing each 10 ms of it to `sound` on
    /// the capture's thread, as interleaved 16-bit samples at
    /// [`SOUND_RATE`] in [`SOUND_CHANNELS`] channels.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or won't make the capture.
    pub(in crate::platform::media_engine) fn start(
        source: SoundSource,
        sound: impl FnMut(&[i16]) + Send + 'static,
    ) -> Result<Self, PipeWireError> {
        Self::start_as(process::id(), source, sound)
    }

    /// Captures as [`Self::start`] says, Loaf's own process being `own`.
    ///
    /// # Errors
    ///
    /// `PipeWire` can't be reached, or won't make the capture.
    fn start_as(
        own: u32,
        source: SoundSource,
        sound: impl FnMut(&[i16]) + Send + 'static,
    ) -> Result<Self, PipeWireError> {
        let (sources, sources_received) = channel();
        let thread = on_thread(NODE, move |quit, started| {
            run(own, source, sound, sources_received, quit, started)
        })?;
        Ok(Self {
            sources,
            _thread: thread,
        })
    }

    /// Takes `source`'s sound from here on.
    pub(in crate::platform::media_engine) fn take_from(&self, source: SoundSource) {
        // A thread whose loop is gone has stopped already.
        let _gone = self.sources.send(source);
    }
}

/// Cuts 32-bit float samples into 10 ms chunks of 16-bit ones, keeping
/// what is left over for the next batch.
#[derive(Default)]
struct Chunks(Vec<i16>);

impl Chunks {
    /// Takes `floats`, from -1 to 1, and hands each whole chunk to `chunk`.
    fn take(&mut self, floats: &[f32], chunk: &mut impl FnMut(&[i16])) {
        self.0.extend(floats.iter().copied().map(to_sixteen_bits));
        let (whole, rest) = self.0.as_chunks::<CHUNK_SAMPLES>();
        for samples in whole {
            chunk(samples);
        }
        let taken = self.0.len().saturating_sub(rest.len());
        self.0.drain(..taken);
    }
}

/// What `PipeWire` reports of the node, port or link `global`, as the
/// patch takes it; `None` for what the patch has no use for. A client's
/// process is only in its info, which [`watch_client`] reads.
fn seen(global: &GlobalObject<&DictRef>) -> Option<Seen> {
    let props = global.props?;
    let number = |key: &str| props.get(key)?.parse().ok();
    if global.type_ == ObjectType::Node {
        Some(Seen::Node {
            id: global.id,
            class: props.get(*keys::MEDIA_CLASS).map(str::to_owned),
            client: number(*keys::CLIENT_ID),
        })
    } else if global.type_ == ObjectType::Port {
        Some(Seen::Port {
            id: global.id,
            node: number(*keys::NODE_ID)?,
            output: props.get(*keys::PORT_DIRECTION) == Some("out"),
            channel: props.get(*keys::AUDIO_CHANNEL).map(str::to_owned),
        })
    } else if global.type_ == ObjectType::Link {
        Some(Seen::Link {
            id: global.id,
            output: number(*keys::LINK_OUTPUT_PORT)?,
            input: number(*keys::LINK_INPUT_PORT)?,
        })
    } else {
        None
    }
}

/// The clients watched for their info, by id; each listener drops
/// before its proxy.
type Watched = HashMap<u32, (ClientListener, Client)>;

/// Watches the client `global` for its info, which says its app's
/// process, and tells the patch each time it comes. One `PipeWire` won't
/// bind is logged; that client's streams are then never taken.
fn watch_client(
    registry: &RegistryRc,
    global: &GlobalObject<&DictRef>,
    patch: &Rc<RefCell<Patch>>,
    links: &Rc<RefCell<Links>>,
    watched: &mut Watched,
) {
    let client = match registry.bind::<Client, _>(global) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, id = global.id, "a PipeWire client wasn't watched for the share's sound");
            return;
        }
    };
    let id = global.id;
    let (patch, links) = (Rc::clone(patch), Rc::clone(links));
    let listener = client
        .add_listener_local()
        .info(move |info| {
            let pid = info
                .props()
                .and_then(|props| props.get(*keys::APP_PROCESS_ID)?.parse().ok());
            let mut patch = patch.borrow_mut();
            let changes = patch.see(Seen::Client { id, pid });
            links.borrow_mut().apply(changes);
        })
        .register();
    watched.insert(id, (listener, client));
}

/// Tells the patch what `registry` reports, and makes what it wants of
/// `links`, while what this returns is kept.
fn watch_graph(registry: &RegistryRc, patch: &Rc<RefCell<Patch>>, links: &Rc<RefCell<Links>>) -> RegistryListener {
    let watched: Rc<RefCell<Watched>> = Rc::default();
    registry
        .add_listener_local()
        .global({
            let (patch, links, watched) = (Rc::clone(patch), Rc::clone(links), Rc::clone(&watched));
            let registry = registry.downgrade();
            move |global| {
                if global.type_ == ObjectType::Client
                    && let Some(registry) = registry.upgrade()
                {
                    watch_client(&registry, global, &patch, &links, &mut watched.borrow_mut());
                }
                if let Some(seen) = seen(global) {
                    let mut patch = patch.borrow_mut();
                    let changes = patch.see(seen);
                    links.borrow_mut().apply(changes);
                }
            }
        })
        .global_remove({
            let (patch, links) = (Rc::clone(patch), Rc::clone(links));
            move |id| {
                watched.borrow_mut().remove(&id);
                let mut patch = patch.borrow_mut();
                let changes = patch.see(Seen::Gone(id));
                links.borrow_mut().apply(changes);
            }
        })
        .register()
}

/// Makes and takes away Loaf's links.
struct Links {
    /// What makes and takes away links.
    core: CoreRc,
    /// What takes links away.
    registry: RegistryRc,
    /// The links made, by their (output, input) ports, held while they
    /// are wanted.
    made: HashMap<(u32, u32), Link>,
}

impl Links {
    /// Makes `changes` to the graph. A link `PipeWire` won't make is
    /// logged.
    fn apply(&mut self, changes: Vec<Change>) {
        for change in changes {
            match change {
                Change::Link { output, input } => {
                    let made = self.core.create_object::<Link>(
                        "link-factory",
                        &properties! {
                            *keys::LINK_OUTPUT_PORT => output.to_string(),
                            *keys::LINK_INPUT_PORT => input.to_string(),
                        },
                    );
                    match made {
                        Ok(link) => {
                            self.made.insert((output, input), link);
                        }
                        Err(error) => tracing::warn!(%error, output, input, "a share sound link wasn't made"),
                    }
                }
                Change::Unlink { output, input, link } => {
                    self.made.remove(&(output, input));
                    // Gone already when its ports went.
                    let _destroyed = self.registry.destroy_global(link);
                }
            }
        }
    }
}

/// The format the share's sound is captured in, as `PipeWire` takes it:
/// 32-bit floats at [`SOUND_RATE`], left and right. `PipeWire` converts to
/// it.
///
/// # Errors
///
/// It didn't serialize.
fn format_pod() -> Result<Vec<u8>, PipeWireError> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(SOUND_RATE);
    info.set_channels(SOUND_CHANNELS);
    let mut position = info.position();
    position[0] = SPA_AUDIO_CHANNEL_FL;
    position[1] = SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let object = Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(bytes, _)| bytes.into_inner())
        .map_err(|error| PipeWireError::new(format!("the share sound's format didn't serialize: {error:?}")))
}

/// Captures the share's sound on this thread as
/// [`ShareSoundCapture::start`] says, until `quit` is received or the
/// connection to `PipeWire` is lost, which is logged.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached, or won't make the capture.
fn run(
    own: u32,
    source: SoundSource,
    mut sound: impl FnMut(&[i16]) + 'static,
    sources: Receiver<SoundSource>,
    quit: Receiver<()>,
    started: Started,
) -> Result<(), PipeWireError> {
    load()?;
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let _core_listener = core
        .add_listener_local()
        .error({
            let main_loop = main_loop.downgrade();
            move |id, _, _, message| {
                if id == PW_ID_CORE {
                    tracing::warn!(message, "the share's sound lost PipeWire");
                    if let Some(main_loop) = main_loop.upgrade() {
                        main_loop.quit();
                    }
                }
            }
        })
        .register();
    let stream = StreamBox::new(
        &core,
        NODE,
        properties! {
            *keys::MEDIA_TYPE => "Audio",
            *keys::MEDIA_CATEGORY => "Capture",
            *keys::NODE_NAME => NODE,
            *keys::NODE_DESCRIPTION => "Loaf screen share sound",
            *keys::APP_NAME => "Loaf",
        },
    )?;
    let registry = core.get_registry_rc()?;
    let patch = Rc::new(RefCell::new(Patch::new(own, source)));
    let links = Rc::new(RefCell::new(Links {
        core: core.clone(),
        registry: registry.clone(),
        made: HashMap::new(),
    }));
    let mut chunks = Chunks::default();
    let _stream_listener = stream
        .add_local_listener_with_user_data(())
        .state_changed({
            let (patch, links) = (Rc::clone(&patch), Rc::clone(&links));
            move |stream, (), _, now| match now {
                StreamState::Error(message) => tracing::warn!(message, "the share's sound capture failed"),
                // Its node has an id once the stream is connected.
                StreamState::Paused | StreamState::Streaming => {
                    let mut patch = patch.borrow_mut();
                    let changes = patch.input_is(stream.node_id());
                    links.borrow_mut().apply(changes);
                }
                StreamState::Unconnected | StreamState::Connecting => {}
            }
        })
        .process(move |stream, ()| {
            take_captured(stream, &mut |floats| chunks.take(floats, &mut sound));
        })
        .register()?;
    let format = format_pod()?;
    let mut params = [Pod::from_bytes(&format)
        .ok_or_else(|| PipeWireError::new("the share sound's format didn't serialize".to_owned()))?];
    // Not linked to any device: Loaf links the apps it shares to it.
    stream.connect(Direction::Input, None, StreamFlags::MAP_BUFFERS, &mut params)?;
    let _registry_listener = watch_graph(&registry, &patch, &links);
    let _sources = sources.attach(main_loop.loop_(), {
        let (patch, links) = (Rc::clone(&patch), Rc::clone(&links));
        move |source| {
            let mut patch = patch.borrow_mut();
            let changes = patch.take_from(source);
            links.borrow_mut().apply(changes);
        }
    });
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    });
    started.tell();
    main_loop.run();
    Ok(())
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicI16, Ordering};
    use core::time::Duration;
    use std::thread;
    use std::time::Instant;

    use super::*;

    #[test]
    fn sound_goes_out_in_whole_10_ms_chunks_and_the_rest_waits() {
        let mut chunks = Chunks::default();
        let mut out: Vec<Vec<i16>> = Vec::new();

        chunks.take(&vec![0.5; CHUNK_SAMPLES + 10], &mut |chunk| out.push(chunk.to_vec()));
        assert_eq!(out.len(), 1);
        assert_eq!(out.first().map(Vec::len), Some(CHUNK_SAMPLES));

        chunks.take(&vec![-1.0; CHUNK_SAMPLES - 10], &mut |chunk| out.push(chunk.to_vec()));
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].get(..10), Some([to_sixteen_bits(0.5); 10].as_slice()));
        assert_eq!(out[1].get(10), Some(&-i16::MAX));
    }

    #[test]
    fn sound_past_full_scale_is_clipped() {
        let mut chunks = Chunks::default();
        let mut out = Vec::new();

        chunks.take(&vec![2.0; CHUNK_SAMPLES], &mut |chunk| out.extend_from_slice(chunk));

        assert!(out.iter().all(|&sample| sample == i16::MAX));
    }

    /// Plays a tone, linked to no device, on a stream of this process,
    /// until what it returns is dropped.
    fn tone() -> StreamThread {
        on_thread("loaf-test-tone", move |quit, started| {
            load()?;
            let main_loop = MainLoopRc::new(None)?;
            let context = ContextRc::new(&main_loop, None)?;
            let core = context.connect_rc(None)?;
            let stream = StreamBox::new(
                &core,
                "loaf-test-tone",
                properties! {
                    *keys::MEDIA_TYPE => "Audio",
                    *keys::MEDIA_CATEGORY => "Playback",
                    *keys::MEDIA_CLASS => "Stream/Output/Audio",
                    *keys::NODE_NAME => "loaf-test-tone",
                    *keys::NODE_ALWAYS_PROCESS => "true",
                },
            )?;
            let _listener = stream
                .add_local_listener_with_user_data(())
                .process(|stream, ()| {
                    let Some(mut buffer) = stream.dequeue_buffer() else {
                        return;
                    };
                    let Some(data) = buffer.datas_mut().first_mut() else {
                        return;
                    };
                    let Some(bytes) = data.data() else {
                        return;
                    };
                    #[expect(clippy::little_endian_bytes, reason = "the format asked for is F32LE")]
                    bytes.as_chunks_mut::<4>().0.fill(0.5_f32.to_le_bytes());
                    let size = u32::try_from(bytes.len()).unwrap();
                    let chunk = data.chunk_mut();
                    *chunk.offset_mut() = 0;
                    *chunk.stride_mut() = 8_i32;
                    *chunk.size_mut() = size;
                })
                .register()?;
            let format = format_pod()?;
            let mut params = [Pod::from_bytes(&format).unwrap()];
            stream.connect(Direction::Output, None, StreamFlags::MAP_BUFFERS, &mut params)?;
            let _quit = quit.attach(main_loop.loop_(), {
                let main_loop = main_loop.downgrade();
                move |()| {
                    if let Some(main_loop) = main_loop.upgrade() {
                        main_loop.quit();
                    }
                }
            });
            started.tell();
            main_loop.run();
            Ok(())
        })
        .unwrap()
    }

    /// The loudest sample a share sound capture heard within `wait`, Loaf
    /// being `own` and taking `source`'s sound, while this process plays a
    /// tone.
    fn loudest_heard(own: u32, source: SoundSource, wait: Duration) -> i16 {
        let _tone = tone();
        let loudest = Arc::new(AtomicI16::new(0));
        let _capture = ShareSoundCapture::start_as(own, source, {
            let loudest = Arc::clone(&loudest);
            move |samples| {
                let peak = samples.iter().map(|sample| sample.saturating_abs()).max().unwrap_or(0);
                loudest.fetch_max(peak, Ordering::Relaxed);
            }
        })
        .unwrap();
        let until = Instant::now().checked_add(wait).unwrap();
        while Instant::now() < until && loudest.load(Ordering::Relaxed) == 0 {
            thread::sleep(Duration::from_millis(20));
        }
        loudest.load(Ordering::Relaxed)
    }

    #[test]
    #[ignore = "needs PipeWire"]
    fn the_shared_apps_sound_reaches_the_share() {
        let this = process::id();
        let loaf = this.wrapping_add(1);

        let loudest = loudest_heard(loaf, SoundSource::Process(this), Duration::from_secs(5));

        assert!(loudest > 10_000, "the share heard {loudest} at most");
    }

    #[test]
    #[ignore = "needs PipeWire"]
    fn loafs_own_sound_never_reaches_the_share() {
        let own = process::id();

        let loudest = loudest_heard(own, SoundSource::Process(own), Duration::from_secs(2));

        assert_eq!(loudest, 0);
    }
}
