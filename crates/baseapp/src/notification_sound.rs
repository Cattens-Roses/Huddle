//! A quiet, locally synthesized two-note chime; no asset downloads or UI blocking.
use rodio::{OutputStream, Sink, buffer::SamplesBuffer};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const SAMPLE_RATE: u32 = 48_000;
const DURATION: f32 = 0.65;
static WORKER: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
static LAST_PLAYED: Mutex<Option<Instant>> = Mutex::new(None);

fn chime() -> Vec<f32> {
    (0..(SAMPLE_RATE as f32 * DURATION).round() as usize)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let release = ((DURATION - t) / 0.12).clamp(0., 1.);
            [(659.25, 0.), (880., 0.12)]
                .into_iter()
                .map(|(frequency, start)| {
                    let t = t - start;
                    if t < 0. {
                        return 0.;
                    }
                    let phase = std::f32::consts::TAU * frequency * t;
                    let attack = (t / 0.018).clamp(0., 1.);
                    (phase.sin() + 0.12 * (phase * 2.).sin())
                        * attack
                        * (-6.5 * t).exp()
                        * release
                        * 0.065
                })
                .sum()
        })
        .collect()
}

pub fn play() {
    let now = Instant::now();
    let Ok(mut last) = LAST_PLAYED.try_lock() else {
        return;
    };
    if last.is_some_and(|last| now.duration_since(last) < Duration::from_secs(1)) {
        return;
    }
    *last = Some(now);
    drop(last);
    if let Some(worker) = WORKER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("notification-sound".into())
            .spawn(move || {
                let samples = chime();
                while receive.recv().is_ok() {
                    let result = (|| -> anyhow::Result<()> {
                        let (_stream, handle) = OutputStream::try_default()?;
                        let sink = Sink::try_new(&handle)?;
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
        let _ = worker.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notification_chime_is_short_quiet_and_fades_without_clipping() {
        let samples = chime();
        assert_eq!(samples.len(), 31_200);
        assert_eq!(samples[0], 0.);
        assert!(
            samples
                .iter()
                .all(|sample| sample.is_finite() && sample.abs() < 0.15)
        );
        assert!(samples.iter().any(|sample| sample.abs() > 0.03));
        assert!(
            samples[samples.len() - 100..]
                .iter()
                .all(|sample| sample.abs() < 0.001)
        );
    }
}
