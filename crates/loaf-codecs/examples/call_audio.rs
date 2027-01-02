//! Plays a tone through a call's audio while the microphone is recorded,
//! to hear and measure a backend by hand.
//!
//! `cargo run -p loaf-codecs --example call_audio -- [--in NAME] [--out NAME]
//! [--seconds N] [--level 0..1] [--no-mic]`.
//!
//! A device that isn't named is the system's default. The microphone is
//! written to `target/call-audio.wav`.

#![expect(
    clippy::arithmetic_side_effects,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::expect_used,
    clippy::float_arithmetic,
    clippy::integer_division,
    clippy::integer_division_remainder_used,
    clippy::little_endian_bytes,
    clippy::print_stdout,
    clippy::std_instead_of_alloc,
    clippy::unwrap_used,
    clippy::use_debug,
    reason = "a program run by hand: a tone, a WAV file and a printed count"
)]

use core::f32::consts::TAU;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use std::{env, fs, thread};

#[cfg(target_os = "linux")]
use loaf_codecs::audio::Cleaner;
use loaf_codecs::audio::{
    CallAudio, CallAudioSinks, DeviceChoice, DeviceWatch, SAMPLE_RATE, Stopped, TrackId, list_devices,
};

/// The value that follows `flag` among the program's arguments.
fn argument(flag: &str) -> Option<String> {
    let mut arguments = env::args().skip_while(|argument| argument != flag);
    arguments.next()?;
    arguments.next()
}

/// The device named after `flag`, or the system's default.
fn choice(flag: &str) -> DeviceChoice {
    argument(flag).map_or(DeviceChoice::SystemDefault, DeviceChoice::Named)
}

/// `samples`, one channel at 48000 Hz, as a WAV file's bytes.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
    let length = u32::try_from(data.len()).unwrap();
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + length).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(1_u16.to_le_bytes());
    file.extend(1_u16.to_le_bytes());
    file.extend(SAMPLE_RATE.to_le_bytes());
    file.extend((SAMPLE_RATE * 2).to_le_bytes());
    file.extend(2_u16.to_le_bytes());
    file.extend(16_u16.to_le_bytes());
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(data);
    file
}

/// A cleaner that leaves the microphone as captured.
#[cfg(target_os = "linux")]
struct Untouched;

#[cfg(target_os = "linux")]
impl Cleaner for Untouched {
    fn clean(&mut self, _microphone: &mut [i16; 480], _played: &mut [i16]) {}
}

fn main() {
    let seconds: u64 = argument("--seconds")
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(10);
    let level: f32 = argument("--level").and_then(|level| level.parse().ok()).unwrap_or(0.2);
    let input = (!env::args().any(|argument| argument == "--no-mic")).then(|| choice("--in"));
    println!("devices: {:?}", list_devices().expect("the devices are listed"));

    let frames = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(Mutex::new(Vec::<i16>::new()));
    let (counted, recording) = (Arc::clone(&frames), Arc::clone(&recorded));
    let said = |direction: &'static str| {
        Box::new(move |stopped: Stopped| {
            println!("{direction} stopped on {:?}: {}", stopped.device, stopped.error);
        })
    };
    let sinks = CallAudioSinks {
        microphone: Box::new(move |frame| {
            counted.fetch_add(frame.len(), Ordering::Relaxed);
            recording.lock().unwrap().extend(frame);
        }),
        playback_opened: Box::new(|device| println!("playing on {device}")),
        playback_stopped: said("playback"),
        capture_stopped: said("capture"),
    };
    #[cfg(target_os = "macos")]
    let audio = CallAudio::open(input, choice("--out"), sinks).expect("the call's audio opens");
    #[cfg(target_os = "linux")]
    let audio = CallAudio::open(input, choice("--out"), Box::new(Untouched), sinks).expect("the call's audio opens");
    let _watch = DeviceWatch::start(|| println!("the devices changed")).expect("a watch starts");

    // A 440 Hz tone, pushed as 10 ms of stereo for every 10 ms that passed.
    let mix = audio.mix();
    let started = Instant::now();
    let (mut pushed, mut before, mut second) = (0_u64, 0, 0);
    while started.elapsed() < Duration::from_secs(seconds) {
        let due = started.elapsed().as_millis() as u64 / 10;
        while pushed < due {
            let tone: Vec<f32> = (0..480_u64)
                .flat_map(|place| {
                    let at = (pushed * 480 + place) % 48_000;
                    [level * (TAU * 440.0 * at as f32 / 48_000.0).sin(); 2]
                })
                .collect();
            mix.push(TrackId(1), &tone);
            pushed += 1;
        }
        if started.elapsed().as_secs() > second {
            second = started.elapsed().as_secs();
            let now = frames.load(Ordering::Relaxed);
            println!("second {second}: {} microphone samples", now - before);
            if second == 1 {
                println!(
                    "devices while open: {:?}",
                    list_devices().expect("the devices are listed")
                );
            }
            before = now;
        }
        thread::sleep(Duration::from_millis(5));
    }
    drop(audio);

    let recorded = recorded.lock().unwrap();
    let peak = recorded.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/call-audio.wav");
    fs::write(&path, wav(&recorded)).unwrap();
    println!(
        "the microphone, peak {peak} of 32767, is in {}",
        path.canonicalize().unwrap().display()
    );
}
