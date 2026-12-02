use crate::motion::{Motion, ease_out_cubic};
use gpui::{Pixels, Point, TextRun, px};
use std::{ops::Range, time::Instant};

#[derive(Default)]
pub(super) struct Typing {
    pub enabled: bool,
    edited: Option<Instant>,
    reveal: Option<Range<usize>>,
    caret: Option<(Point<Pixels>, Point<Pixels>, Instant)>,
}
impl Typing {
    pub fn reset(&mut self) {
        self.edited = None;
        self.reveal = None;
        self.caret = None;
    }
    pub fn edit(&mut self, range: Range<usize>, now: Instant) {
        self.edited = Some(now);
        self.reveal = (!range.is_empty()).then_some(range);
    }
    pub fn running(&self, now: Instant) -> bool {
        self.enabled
            && (self.edited.is_some_and(|at| progress(at, now) < 1.)
                || self
                    .caret
                    .is_some_and(|(from, to, at)| from != to && progress(at, now) < 1.))
    }
    pub fn reveal(&self, now: Instant) -> Option<(Range<usize>, f32)> {
        let progress = progress(self.edited?, now);
        (self.enabled && progress < 1.)
            .then(|| (self.reveal.clone(), 0.35 + 0.65 * ease_out_cubic(progress)))
            .and_then(|(range, opacity)| range.map(|range| (range, opacity)))
    }
    pub fn caret(&mut self, target: Point<Pixels>, now: Instant) -> Point<Pixels> {
        let Some((from, to, at)) = self.caret else {
            self.caret = Some((target, target, now));
            return target;
        };
        let current = from + (to - from) * ease_out_cubic(progress(at, now));
        if target != to {
            // Snap on line wraps, scrolling and large layout changes.
            let animate = self.enabled
                && self.edited.is_some_and(|at| progress(at, now) < 1.)
                && current.y == target.y
                && (target.x - current.x).abs() < px(160.);
            self.caret = Some((if animate { current } else { target }, target, now));
            if !animate {
                return target;
            }
        }
        let (from, to, at) = self.caret.unwrap();
        from + (to - from) * ease_out_cubic(progress(at, now))
    }
}
fn progress(at: Instant, now: Instant) -> f32 {
    (now.saturating_duration_since(at).as_secs_f32() / Motion::Control.span().as_secs_f32())
        .clamp(0., 1.)
}

/// Keep shaping and hit-testing positions final; animate only the new glyphs' ink.
pub(super) fn reveal_runs(runs: Vec<TextRun>, reveal: Option<(Range<usize>, f32)>) -> Vec<TextRun> {
    let Some((range, opacity)) = reveal else {
        return runs;
    };
    let mut result = Vec::new();
    let mut offset = 0;
    for run in runs {
        let end = offset + run.len;
        let start = range.start.max(offset).min(end);
        let stop = range.end.max(start).min(end);
        if offset < start {
            result.push(TextRun {
                len: start - offset,
                ..run.clone()
            });
        }
        if start < stop {
            result.push(TextRun {
                len: stop - start,
                color: run.color.opacity(opacity),
                ..run.clone()
            });
        }
        if stop < end {
            result.push(TextRun {
                len: end - stop,
                ..run
            });
        }
        offset = end;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;
    use std::time::Duration;
    #[test]
    fn new_glyphs_appear_without_delaying_content_and_finish_on_time() {
        let now = Instant::now();
        let mut typing = Typing {
            enabled: true,
            ..Default::default()
        };
        typing.edit(2..6, now);
        assert_eq!(typing.reveal(now), Some((2..6, 0.35)));
        assert!(typing.reveal(now + Duration::from_millis(55)).unwrap().1 > 0.8);
        assert!(typing.reveal(now + Duration::from_millis(120)).is_none());
        typing.reset();
        assert!(!typing.running(now));
    }
    #[test]
    fn reveal_preserves_run_lengths_and_existing_styles() {
        let run = TextRun {
            len: 8,
            font: gpui::Font::default(),
            color: gpui::hsla(0.5, 0.6, 0.7, 1.),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Byte ranges can include an entire multibyte character without changing layout.
        let runs = reveal_runs(vec![run.clone()], Some((2..6, 0.5)));
        assert_eq!(
            runs.iter().map(|run| run.len).collect::<Vec<_>>(),
            vec![2, 4, 2]
        );
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), run.len);
        assert_eq!(runs[0].color, run.color);
        assert_eq!(runs[1].color.a, 0.5);
        assert_eq!(runs[2].font, run.font);
        assert_eq!(reveal_runs(vec![run], None).len(), 1);
    }

    #[test]
    fn caret_continues_from_its_drawn_position_during_fast_typing_and_snaps_on_wraps() {
        let now = Instant::now();
        let mut typing = Typing {
            enabled: true,
            ..Default::default()
        };
        typing.caret(point(px(0.), px(0.)), now);
        typing.edit(0..1, now);
        assert_eq!(typing.caret(point(px(10.), px(0.)), now).x, px(0.));
        let halfway = typing.caret(point(px(10.), px(0.)), now + Duration::from_millis(55));
        assert!(halfway.x > px(5.) && halfway.x < px(10.));
        typing.edit(1..2, now + Duration::from_millis(55));
        assert_eq!(
            typing.caret(point(px(20.), px(0.)), now + Duration::from_millis(55)),
            halfway
        );
        assert_eq!(
            typing.caret(point(px(0.), px(20.)), now + Duration::from_millis(60)),
            point(px(0.), px(20.))
        );
    }
}
