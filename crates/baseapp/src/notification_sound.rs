//! Locally synthesized notification tones; audio work never blocks the UI.
use crate::notifications::Sound;
use rodio::{OutputStream, Sink, buffer::SamplesBuffer};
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
struct Profile {
    notes: &'static [(f32, f32)],
    duration: f32,
    decay: f32,
    harmonic: f32,
    bend: f32,
}
fn profile(sound: Sound) -> Profile {
    match sound {
        Sound::Chime => Profile {
            notes: &[(659.25, 0.), (880., 0.12)],
            duration: 0.65,
            decay: 6.5,
            harmonic: 0.12,
            bend: 0.,
        },
        Sound::Bell => Profile {
            notes: &[(1046.5, 0.)],
            duration: 0.75,
            decay: 5.,
            harmonic: 0.25,
            bend: 0.,
        },
        Sound::Bubble => Profile {
            notes: &[(587.33, 0.), (783.99, 0.09)],
            duration: 0.45,
            decay: 9.,
            harmonic: 0.06,
            bend: -250.,
        },
        Sound::Ping => Profile {
            notes: &[(880., 0.)],
            duration: 0.38,
            decay: 10.,
            harmonic: 0.03,
            bend: 0.,
        },
        Sound::Warm => Profile {
            notes: &[(523.25, 0.), (659.25, 0.1), (783.99, 0.2)],
            duration: 0.85,
            decay: 6.,
            harmonic: 0.1,
            bend: 0.,
        },
    }
}
fn synthesize(sound: Sound) -> Vec<f32> {
    let profile = profile(sound);
    let mut samples: Vec<f32> = (0..(SAMPLE_RATE as f32 * profile.duration).round() as usize)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let release = ((profile.duration - t) / 0.12).clamp(0., 1.);
            profile
                .notes
                .iter()
                .map(|(frequency, start)| {
                    let t = t - start;
                    if t < 0. {
                        return 0.;
                    }
                    let phase = std::f32::consts::TAU * (frequency * t + profile.bend * t * t);
                    let attack = (t / 0.018).clamp(0., 1.);
                    (phase.sin() + profile.harmonic * (phase * 2.).sin())
                        * attack
                        * (-profile.decay * t).exp()
                        * release
                })
                .sum()
        })
        .collect();
    let peak = samples
        .iter()
        .fold(0f32, |peak, sample| peak.max(sample.abs()));
    if peak > 0. {
        for sample in &mut samples {
            *sample *= 0.25 / peak;
        }
    }
    samples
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
                let bank = Sound::ALL.map(synthesize);
                while let Ok(request) = receive.recv() {
                    let result = (|| -> anyhow::Result<()> {
                        let (_stream, handle) = OutputStream::try_default()?;
                        let sink = Sink::try_new(&handle)?;
                        sink.set_volume(gain(request.volume));
                        sink.append(SamplesBuffer::new(
                            1,
                            SAMPLE_RATE,
                            bank[request.sound.index()].clone(),
                        ));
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
    fn notification_tones_have_consistent_peaks_and_smooth_short_envelopes() {
        let mut previous = Vec::new();
        for sound in Sound::ALL {
            let samples = synthesize(sound);
            assert_eq!(samples[0], 0.);
            assert!(samples.len() < SAMPLE_RATE as usize);
            assert!(
                samples
                    .iter()
                    .all(|sample| sample.is_finite() && sample.abs() <= 0.251)
            );
            assert!(samples.iter().any(|sample| sample.abs() > 0.24));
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
