//! The microphone's samples from Core Audio's thread to the thread that
//! cuts them into frames.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use std::io;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle, Thread};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::audio::{FrameCutter, MicrophoneSink, first_channel};

/// The most samples that wait for the frame thread: one second. Beyond
/// it the newest are lost.
const MOST_WAITING: usize = 48_000;

/// Where Core Audio's thread leaves the microphone's samples.
pub(super) struct Captured {
    /// The samples, one channel, oldest first.
    ring: Mutex<Producer<f32>>,
    /// The thread that cuts them into frames.
    frames: Thread,
}

impl Captured {
    /// Leaves the first channel of `samples`, interleaved on `channels`
    /// channels, for the frame thread. Called on Core Audio's thread: it
    /// copies and wakes, nothing else.
    pub(super) fn leave(&self, samples: &[f32], channels: usize) {
        // One unit is open at a time, so nothing else holds the ring.
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        for sample in samples.iter().step_by(channels.max(1)) {
            if ring.push(*sample).is_err() {
                break;
            }
        }
        drop(ring);
        self.frames.unpark();
    }
}

/// The thread that makes the microphone's samples into 10 ms frames.
/// Dropped, it stops.
pub(super) struct FrameThread {
    /// Set when the thread is to stop.
    stopping: Arc<AtomicBool>,
    /// The thread, until it is joined.
    thread: Option<JoinHandle<()>>,
}

impl FrameThread {
    /// Starts the thread, which calls `microphone` with each frame. What
    /// is returned with it is where Core Audio's thread leaves samples.
    pub(super) fn start(mut microphone: MicrophoneSink) -> io::Result<(Self, Arc<Captured>)> {
        let (producer, mut consumer) = RingBuffer::new(MOST_WAITING);
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stopping);
        let thread = thread::Builder::new().name("loaf-microphone".into()).spawn(move || {
            let mut cutter = FrameCutter::default();
            let mut floats = Vec::with_capacity(MOST_WAITING);
            let mut samples = Vec::with_capacity(MOST_WAITING);
            while !stopped.load(Ordering::Acquire) {
                take(&mut consumer, &mut floats);
                first_channel(&floats, 1, &mut samples);
                cutter.cut(&samples, &mut microphone);
                // Woken by each buffer Core Audio leaves, and to stop.
                thread::park();
            }
        })?;
        let captured = Arc::new(Captured {
            ring: Mutex::new(producer),
            frames: thread.thread().clone(),
        });
        Ok((
            Self {
                stopping,
                thread: Some(thread),
            },
            captured,
        ))
    }
}

/// Makes `floats` everything that waits in `consumer`.
fn take(consumer: &mut Consumer<f32>, floats: &mut Vec<f32>) {
    floats.clear();
    while let Ok(sample) = consumer.pop() {
        floats.push(sample);
    }
}

impl Drop for FrameThread {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // A panic in the frame sink ended the thread already.
            let _joined = thread.join();
        }
    }
}
