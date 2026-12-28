//! Native, content-free status sounds for the desktop monitor.
//!
//! Sounds are synthesized at playback time so the application does not ship
//! copyrighted samples. Keeping playback native also lets alerts work while
//! the webview is hidden or only the notification-area monitor is enabled.

use std::f32::consts::TAU;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "windows"))]
use rodio::{OutputStream, Sink, Source};

use crate::tray::WidgetPreferences;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const PLAYBACK_COOLDOWN: Duration = Duration::from_millis(250);

static LAST_PLAYBACK: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorSound {
    Running,
    Waiting,
    Completed,
    Error,
    Cancelled,
}

impl MonitorSound {
    pub fn from_id(value: &str) -> Option<Self> {
        match value {
            "running" => Some(Self::Running),
            "waiting" => Some(Self::Waiting),
            "completed" => Some(Self::Completed),
            "error" => Some(Self::Error),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn priority(self) -> u8 {
        match self {
            Self::Error => 5,
            Self::Waiting => 4,
            Self::Completed => 3,
            Self::Running => 2,
            Self::Cancelled => 1,
        }
    }

    fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Running => 420,
            Self::Waiting => 680,
            Self::Completed => 920,
            Self::Error => 960,
            Self::Cancelled => 380,
        })
    }
}

pub fn enabled(preferences: &WidgetPreferences, sound: MonitorSound) -> bool {
    preferences.sound_enabled
        && match sound {
            MonitorSound::Running => preferences.sound_running,
            MonitorSound::Waiting => preferences.sound_waiting,
            MonitorSound::Completed => preferences.sound_completed,
            MonitorSound::Error => preferences.sound_error,
            MonitorSound::Cancelled => preferences.sound_cancelled,
        }
}

pub fn play(sound: MonitorSound, volume: f32) {
    play_inner(sound, volume, false);
}

fn play_inner(sound: MonitorSound, volume: f32, bypass_cooldown: bool) {
    if !bypass_cooldown {
        let now = Instant::now();
        let Ok(mut last) = LAST_PLAYBACK.get_or_init(|| Mutex::new(None)).lock() else {
            return;
        };
        if last.is_some_and(|previous| now.duration_since(previous) < PLAYBACK_COOLDOWN) {
            return;
        }
        *last = Some(now);
    }

    let volume = volume.clamp(0.0, 1.0);
    std::thread::spawn(move || {
        if let Err(error) = play_blocking(sound, volume) {
            tracing::warn!("monitor sound skipped: {error}");
        }
    });
}

#[tauri::command]
pub async fn preview_monitor_sound(kind: String, volume: f32) -> Result<(), String> {
    let sound =
        MonitorSound::from_id(&kind).ok_or_else(|| "unsupported monitor sound".to_string())?;
    if !volume.is_finite() {
        return Err("invalid monitor sound volume".into());
    }
    tauri::async_runtime::spawn_blocking(move || play_blocking(sound, volume.clamp(0.0, 1.0)))
        .await
        .map_err(|error| format!("monitor sound preview failed: {error}"))?
}

#[cfg(not(target_os = "windows"))]
fn play_blocking(sound: MonitorSound, volume: f32) -> Result<(), String> {
    let (_stream, handle) = OutputStream::try_default()
        .map_err(|error| format!("no audio output is available: {error}"))?;
    let sink = Sink::try_new(&handle)
        .map_err(|error| format!("audio sink could not be created: {error}"))?;
    sink.append(StatusSoundSource::new(sound, volume));
    sink.sleep_until_end();
    Ok(())
}

#[cfg(target_os = "windows")]
fn play_blocking(sound: MonitorSound, volume: f32) -> Result<(), String> {
    use std::ffi::c_void;

    const SND_NODEFAULT: u32 = 0x0002;
    const SND_MEMORY: u32 = 0x0004;

    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(sound: *const u16, module: *mut c_void, flags: u32) -> i32;
    }

    // PlaySoundW accepts an in-memory RIFF buffer when SND_MEMORY is set. A
    // u16 backing allocation provides the alignment expected by its pointer
    // type while preserving the WAV bytes on little-endian Windows.
    let wav = render_pcm_wav(sound, volume);
    let aligned = wav
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect::<Vec<_>>();
    let played = unsafe {
        PlaySoundW(
            aligned.as_ptr(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_NODEFAULT,
        )
    };
    (played != 0)
        .then_some(())
        .ok_or_else(|| "Windows rejected the generated monitor sound".to_string())
}

// Only the Windows playback path renders to a WAV buffer.
#[cfg_attr(not(windows), allow(dead_code))]
fn render_pcm_wav(sound: MonitorSound, volume: f32) -> Vec<u8> {
    const BITS_PER_SAMPLE: u16 = 16;
    const HEADER_SIZE: usize = 44;

    let source = StatusSoundSource::new(sound, volume);
    let data_size = source.total_samples as u32 * u32::from(BITS_PER_SAMPLE / 8);
    let byte_rate = SAMPLE_RATE * u32::from(CHANNELS) * u32::from(BITS_PER_SAMPLE / 8);
    let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);
    let mut wav = Vec::with_capacity(HEADER_SIZE + data_size as usize);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());

    for sample in source {
        let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

struct StatusSoundSource {
    sound: MonitorSound,
    volume: f32,
    sample_index: u64,
    total_samples: u64,
}

impl StatusSoundSource {
    fn new(sound: MonitorSound, volume: f32) -> Self {
        let frames = (sound.duration().as_secs_f32() * SAMPLE_RATE as f32).round() as u64;
        Self {
            sound,
            volume,
            sample_index: 0,
            total_samples: frames * u64::from(CHANNELS),
        }
    }

    fn sample_at(&self, time: f32, channel: u16) -> f32 {
        let pan = if channel == 0 { 0.97 } else { 1.0 };
        let raw = match self.sound {
            MonitorSound::Running => running_tone(time),
            MonitorSound::Waiting => waiting_tone(time),
            MonitorSound::Completed => completed_tone(time),
            MonitorSound::Error => error_tone(time),
            MonitorSound::Cancelled => cancelled_tone(time),
        };
        (raw * self.volume * pan * 1.4).tanh()
    }
}

impl Iterator for StatusSoundSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.sample_index >= self.total_samples {
            return None;
        }
        let frame = self.sample_index / u64::from(CHANNELS);
        let channel = (self.sample_index % u64::from(CHANNELS)) as u16;
        self.sample_index += 1;
        Some(self.sample_at(frame as f32 / SAMPLE_RATE as f32, channel))
    }
}

#[cfg(not(target_os = "windows"))]
impl Source for StatusSoundSource {
    fn current_frame_len(&self) -> Option<usize> {
        Some((self.total_samples - self.sample_index) as usize)
    }

    fn channels(&self) -> u16 {
        CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        Some(self.sound.duration())
    }
}

fn sine(frequency: f32, time: f32) -> f32 {
    (TAU * frequency * time).sin()
}

fn voice(time: f32, start: f32, length: f32, frequency: f32, gain: f32) -> f32 {
    let local = time - start;
    if !(0.0..length).contains(&local) {
        return 0.0;
    }
    let attack = (local / 0.035).min(1.0);
    let release = ((length - local) / (length * 0.62)).clamp(0.0, 1.0);
    let envelope = attack * release * release;
    let fundamental = sine(frequency, local);
    let upper = sine(frequency * 2.01, local) * 0.18;
    (fundamental + upper) * envelope * gain
}

fn running_tone(time: f32) -> f32 {
    let glide = 145.0 + 80.0 * (time / 0.42).clamp(0.0, 1.0);
    voice(time, 0.0, 0.42, glide, 0.34) + voice(time, 0.08, 0.31, 290.0, 0.12)
}

fn waiting_tone(time: f32) -> f32 {
    voice(time, 0.0, 0.42, 293.66, 0.32)
        + voice(time, 0.24, 0.44, 392.0, 0.3)
        + voice(time, 0.31, 0.37, 440.0, 0.09)
}

fn completed_tone(time: f32) -> f32 {
    voice(time, 0.0, 0.7, 146.83, 0.25)
        + voice(time, 0.1, 0.72, 220.0, 0.22)
        + voice(time, 0.27, 0.65, 293.66, 0.24)
        + voice(time, 0.43, 0.49, 440.0, 0.12)
}

fn error_tone(time: f32) -> f32 {
    let impact = voice(time, 0.0, 0.48, 82.41, 0.42);
    let warning = voice(time, 0.08, 0.58, 233.08, 0.3) + voice(time, 0.34, 0.62, 207.65, 0.3);
    impact + warning
}

fn cancelled_tone(time: f32) -> f32 {
    let glide = 190.0 - 78.0 * (time / 0.38).clamp(0.0, 1.0);
    voice(time, 0.0, 0.38, glide, 0.28)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_ids_are_strict() {
        assert_eq!(
            MonitorSound::from_id("completed"),
            Some(MonitorSound::Completed)
        );
        assert_eq!(MonitorSound::from_id("unknown"), None);
    }

    #[test]
    fn generated_source_has_a_finite_stereo_duration() {
        let source = StatusSoundSource::new(MonitorSound::Completed, 0.6);
        assert_eq!(CHANNELS, 2);
        assert_eq!(SAMPLE_RATE, 48_000);
        assert_eq!(source.sound.duration(), Duration::from_millis(920));
        assert!(source.total_samples > 0);
    }

    #[test]
    fn generated_wav_has_valid_pcm_header_and_payload_size() {
        let wav = render_pcm_wav(MonitorSound::Waiting, 0.65);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        let data_size = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(wav.len(), 44 + data_size);
        assert!(wav[44..].iter().any(|sample| *sample != 0));
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "requires a real Windows audio output device"]
    fn windows_playback_smoke_test() {
        play_blocking(MonitorSound::Completed, 0.8).unwrap();
    }

    #[test]
    fn simultaneous_events_choose_the_attention_priority() {
        assert!(MonitorSound::Error.priority() > MonitorSound::Waiting.priority());
        assert!(MonitorSound::Waiting.priority() > MonitorSound::Completed.priority());
        assert!(MonitorSound::Completed.priority() > MonitorSound::Running.priority());
        assert!(MonitorSound::Running.priority() > MonitorSound::Cancelled.priority());
    }
}
