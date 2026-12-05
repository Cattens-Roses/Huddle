//! Bundled, softened UI samples; audio work never blocks the UI.
use crate::notifications::Sound;
use rodio::{OutputStream, Sink, Source, buffer::SamplesBuffer};
use std::io::Cursor;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const SAMPLE_RATE: u32 = 48_000;
static WORKER: OnceLock<Option<mpsc::SyncSender<Request>>> = OnceLock::new();
static GATE: Mutex<Gate> = Mutex::new(Gate { last: None });

#[derive(Default)]
struct Gate {
    last: Option<Instant>,
}
impl Gate {
    fn accept(&mut self, now: Instant, interval: u8) -> bool {
        if self.last.is_some_and(|last| {
            now.duration_since(last) < Duration::from_secs(interval.min(10) as u64)
        }) {
            return false;
        }
        self.last = Some(now);
        true
    }
}
fn decode(sound: Sound) -> anyhow::Result<Vec<f32>> {
    // Persisted sound IDs stay stable when the sample collection changes.
    let bytes: &[u8] = match sound {
        Sound::Chime => include_bytes!("../../../assets/sounds/notifications/chime.wav"),
        Sound::Bell => include_bytes!("../../../assets/sounds/notifications/bell.wav"),
        Sound::Bubble => include_bytes!("../../../assets/sounds/notifications/bubble.wav"),
        Sound::Ping => include_bytes!("../../../assets/sounds/notifications/ping.wav"),
        Sound::Warm => include_bytes!("../../../assets/sounds/notifications/warm.wav"),
    };
    let decoder = rodio::Decoder::new(Cursor::new(bytes))?;
    anyhow::ensure!(
        decoder.channels() == 1 && decoder.sample_rate() == SAMPLE_RATE,
        "Notification sample must be mono at 48 kHz"
    );
    Ok(decoder.convert_samples::<f32>().collect())
}
fn gain(volume: u8) -> f32 {
    volume.min(100) as f32 / 100.
}
struct Request {
    sound: Sound,
    volume: u8,
}

pub fn play(sound: Sound, volume: u8, interval: u8) {
    if volume == 0 {
        return;
    }
    let Ok(mut gate) = GATE.try_lock() else {
        return;
    };
    if !gate.accept(Instant::now(), interval) {
        return;
    }
    drop(gate);
    submit(sound, volume);
}
/// An explicit preview bypasses the incoming-alert cooldown without changing it.
pub fn preview(sound: Sound, volume: u8) {
    submit(sound, volume);
}
fn submit(sound: Sound, volume: u8) {
    if volume == 0 {
        return;
    }
    if let Some(worker) = WORKER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Request>(1);
        match std::thread::Builder::new()
            .name("notification-sound".into())
            .spawn(move || {
                let bank = Sound::ALL.map(decode);
                while let Ok(request) = receive.recv() {
                    let result = (|| -> anyhow::Result<()> {
                        let samples = bank[request.sound.index()]
                            .as_ref()
                            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
                        let (_stream, handle) = OutputStream::try_default()?;
                        let sink = Sink::try_new(&handle)?;
                        sink.set_volume(gain(request.volume));
                        sink.append(SamplesBuffer::new(1, SAMPLE_RATE, samples.clone()));
                        sink.sleep_until_end();
                        Ok(())
                    })();
                    if let Err(error) = result {
                        log::debug!("Notification sound unavailable: {error:#}");
                    }
                }
            }) {
            Ok(_) => Some(send),
            Err(error) => {
                log::warn!("Could not start notification audio: {error}");
                None
            }
        }
    }) {
        let _ = worker.try_send(Request { sound, volume });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_samples_are_short_soft_and_distinct() {
        let mut previous = Vec::new();
        for sound in Sound::ALL {
            let samples = decode(sound).unwrap();
            assert_eq!(samples[0], 0.);
            assert!(samples.len() > SAMPLE_RATE as usize / 20);
            assert!(samples.len() < SAMPLE_RATE as usize / 2);
            let active: Vec<_> = samples
                .iter()
                .filter(|sample| sample.abs() > 0.013)
                .collect();
            let rms = (active.iter().map(|sample| **sample * **sample).sum::<f32>()
                / active.len() as f32)
                .sqrt();
            assert!(
                (0.07..0.11).contains(&rms),
                "Uneven loudness for {sound:?}: {rms}"
            );
            assert!(
                samples
                    .iter()
                    .all(|sample| sample.is_finite() && sample.abs() <= 0.321)
            );
            assert!(samples.iter().any(|sample| sample.abs() > 0.15));
            assert!(
                samples[samples.len() - 100..]
                    .iter()
                    .all(|sample| sample.abs() < 0.001)
            );
            assert_ne!(samples, previous);
            previous = samples;
        }
    }
    #[test]
    fn notification_volume_supports_mute_and_is_clamped() {
        assert_eq!(gain(0), 0.);
        assert_eq!(gain(40), 0.4);
        assert_eq!(gain(100), 1.);
        assert_eq!(gain(255), 1.);
    }
    #[test]
    fn notification_cooldown_can_be_changed_or_disabled() {
        let now = Instant::now();
        let mut gate = Gate::default();
        assert!(gate.accept(now, 3));
        assert!(!gate.accept(now + Duration::from_secs(2), 3));
        assert!(gate.accept(now + Duration::from_secs(3), 3));
        assert!(gate.accept(now + Duration::from_secs(3), 0));
        assert!(!gate.accept(now + Duration::from_secs(4), 10));
    }
}
