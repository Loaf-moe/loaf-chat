//! One Core Audio unit a call's sound goes through: Apple's
//! voice-processing unit when the microphone is captured, the plain output
//! unit when the call is only played.

use alloc::string::ToString as _;

use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::render_callback::{Args, data::Interleaved};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use objc2_audio_toolbox::{
    AUVoiceIOOtherAudioDuckingConfiguration, AUVoiceIOOtherAudioDuckingLevel,
    kAUVoiceIOProperty_OtherAudioDuckingConfiguration, kAUVoiceIOProperty_VoiceProcessingEnableAGC,
    kAudioOutputUnitProperty_CurrentDevice, kAudioUnitErr_InvalidProperty,
};

use crate::audio::{AudioError, AudioOperation, PLAYED_CHANNELS, SAMPLE_RATE};

/// Which unit is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitKind {
    /// Apple's voice-processing unit: the microphone of the device with
    /// this Core Audio id is captured, with echo and noise taken out.
    VoiceProcessing {
        /// The input device's Core Audio id.
        input: u32,
    },
    /// The plain output unit: nothing is captured.
    Output,
}

/// A unit that is open and running. Dropped, it stops and closes.
pub(super) struct Unit {
    /// Core Audio's unit, which holds both callbacks.
    _unit: AudioUnit,
}

impl Unit {
    /// Opens and starts a unit that plays on the device with the Core
    /// Audio id `output`, with 48000 Hz on both sides whatever the devices
    /// run at. `captured` is given the microphone's buffers, interleaved,
    /// with their channel count; `fill` is asked for what to play,
    /// interleaved stereo. Both are called on Core Audio's threads.
    pub(super) fn open(
        kind: UnitKind,
        output: u32,
        mut captured: impl FnMut(&[f32], usize) + Send + 'static,
        mut fill: impl FnMut(&mut [f32]) + Send + 'static,
    ) -> Result<Self, AudioError> {
        let opening = match kind {
            UnitKind::VoiceProcessing { input: _ } => AudioOperation::OpenInput,
            UnitKind::Output => AudioOperation::OpenOutput,
        };
        let mut unit = AudioUnit::new_uninitialized(match kind {
            UnitKind::VoiceProcessing { input: _ } => IOType::VoiceProcessingIO,
            UnitKind::Output => IOType::HalOutput,
        })
        .map_err(refused(opening))?;

        unit.set_property(
            kAudioOutputUnitProperty_CurrentDevice,
            Scope::Global,
            Element::Output,
            Some(&output),
        )
        .map_err(refused(AudioOperation::OpenOutput))?;
        unit.set_stream_format(format(PLAYED_CHANNELS), Scope::Input, Element::Output)
            .map_err(refused(AudioOperation::SetFormat))?;

        if let UnitKind::VoiceProcessing { input } = kind {
            unit.set_property(
                kAudioOutputUnitProperty_CurrentDevice,
                Scope::Global,
                Element::Input,
                Some(&input),
            )
            .map_err(refused(AudioOperation::OpenInput))?;
            unit.set_stream_format(format(1), Scope::Output, Element::Input)
                .map_err(refused(AudioOperation::SetFormat))?;
            control_gain(&mut unit)?;
            lower_other_sound_least(&mut unit)?;
            unit.set_input_callback(move |args: Args<Interleaved<f32>>| {
                captured(args.data.buffer, args.data.channels);
                Ok(())
            })
            .map_err(refused(AudioOperation::OpenInput))?;
        }

        unit.set_render_callback(move |args: Args<Interleaved<f32>>| {
            fill(args.data.buffer);
            Ok(())
        })
        .map_err(refused(AudioOperation::OpenOutput))?;

        unit.initialize().map_err(refused(opening))?;
        unit.start().map_err(refused(AudioOperation::StartStream))?;
        Ok(Self { _unit: unit })
    }
}

/// 32-bit float samples at 48000 Hz, interleaved, on `channels` channels.
fn format(channels: usize) -> StreamFormat {
    StreamFormat {
        sample_rate: f64::from(SAMPLE_RATE),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
        channels: u32::try_from(channels).unwrap_or(u32::MAX),
    }
}

/// Has the unit keep the microphone's level even.
fn control_gain(unit: &mut AudioUnit) -> Result<(), AudioError> {
    unit.set_property(
        kAUVoiceIOProperty_VoiceProcessingEnableAGC,
        Scope::Global,
        Element::Input,
        Some(&1_u32),
    )
    .map_err(refused(AudioOperation::OpenInput))
}

/// Has the unit lower other apps' sound by the least it can during the
/// call. A system that has no such setting keeps its own lowering.
fn lower_other_sound_least(unit: &mut AudioUnit) -> Result<(), AudioError> {
    let least = AUVoiceIOOtherAudioDuckingConfiguration {
        mEnableAdvancedDucking: false.into(),
        mDuckingLevel: AUVoiceIOOtherAudioDuckingLevel::Min,
    };
    match unit.set_property(
        kAUVoiceIOProperty_OtherAudioDuckingConfiguration,
        Scope::Global,
        Element::Output,
        Some(&least),
    ) {
        Err(error) if error.as_os_status() == kAudioUnitErr_InvalidProperty => Ok(()),
        set => set.map_err(refused(AudioOperation::SetDucking)),
    }
}

/// Core Audio's refusal of `operation`, with its code and text.
fn refused(operation: AudioOperation) -> impl FnOnce(coreaudio::Error) -> AudioError {
    move |error| AudioError::Refused {
        operation,
        code: Some(error.as_os_status()),
        text: error.to_string(),
    }
}

#[cfg(test)]
#[expect(
    clippy::arithmetic_side_effects,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::float_arithmetic,
    clippy::integer_division,
    clippy::integer_division_remainder_used,
    clippy::little_endian_bytes,
    clippy::print_stdout,
    reason = "a proof run by hand: a tone, a WAV file and a printed count"
)]
mod unit_tests {
    use alloc::sync::Arc;
    use alloc::vec::Vec;
    use core::f32::consts::TAU;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::time::Duration;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::{env, fs, thread};

    use coreaudio::audio_unit::macos_helpers::{get_default_device_id, get_device_id_from_name};

    use super::*;

    /// The Core Audio id of the device named by the environment variable
    /// `variable`, or of the system's default when it isn't set.
    fn device(variable: &str, input: bool) -> u32 {
        match env::var(variable) {
            Ok(name) => get_device_id_from_name(&name, input).unwrap_or_else(|| panic!("no device named {name}")),
            Err(_) => get_default_device_id(input).expect("the machine has a default device"),
        }
    }

    /// `samples`, one channel at 48000 Hz, as a WAV file's bytes.
    fn wav(samples: &[f32]) -> Vec<u8> {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|sample| ((sample.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
            .collect();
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

    /// The proof the call's audio is built on, run by hand: a 440 Hz tone
    /// plays for ten seconds while the microphone is recorded. `LOAF_AUDIO_IN`
    /// and `LOAF_AUDIO_OUT` name the devices; unset, the defaults are used.
    /// `LOAF_TONE_LEVEL` sets the tone's level, 0 to 1.
    #[test]
    #[ignore = "plays a tone and records the microphone; run by hand on a Mac"]
    fn the_voice_unit_plays_a_tone_and_captures_the_microphone() {
        let level: f32 = env::var("LOAF_TONE_LEVEL")
            .ok()
            .and_then(|level| level.parse().ok())
            .unwrap_or(0.2);
        let frames = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(Mutex::new(Vec::<f32>::with_capacity(48_000 * 12)));
        let (counted, recording) = (Arc::clone(&frames), Arc::clone(&recorded));
        let mut place = 0_u32;

        let unit = Unit::open(
            UnitKind::VoiceProcessing {
                input: device("LOAF_AUDIO_IN", true),
            },
            device("LOAF_AUDIO_OUT", false),
            move |samples, channels| {
                counted.fetch_add(samples.len() / channels, Ordering::Relaxed);
                let mut recording = recording.lock().unwrap();
                if recording.len() + samples.len() <= recording.capacity() {
                    recording.extend(samples.iter().step_by(channels));
                }
            },
            move |out| {
                for pair in out.chunks_mut(PLAYED_CHANNELS) {
                    pair.fill(level * (TAU * 440.0 * place as f32 / 48_000.0).sin());
                    place = (place + 1) % 48_000;
                }
            },
        )
        .expect("the unit opens and starts");

        let mut before = 0;
        for second in 1_u8..=10 {
            thread::sleep(Duration::from_secs(1));
            let now = frames.load(Ordering::Relaxed);
            println!("second {second}: {} frames captured", now - before);
            before = now;
        }
        drop(unit);

        let recorded = recorded.lock().unwrap();
        let peak = recorded.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/call-audio.wav");
        fs::write(&path, wav(&recorded)).unwrap();
        println!(
            "the microphone, peak {peak:.3}, is in {}",
            path.canonicalize().unwrap().display()
        );
        assert!((456_000..=504_000).contains(&before), "{before} frames in ten seconds");
    }
}
