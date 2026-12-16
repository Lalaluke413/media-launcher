//! Finite uniform shutter. Each sample owns the interval up to the next
//! timestamp. The first sample extends backwards through the whole window.
use std::{collections::VecDeque, sync::Arc, time::Duration};

const BLEND_DURATION: Duration = Duration::from_millis(150);

pub struct TemporalBlend<T>(VecDeque<(f64, Arc<T>)>);

impl<T: PartialEq> TemporalBlend<T> {
    pub fn stable(value: T) -> Self {
        Self(VecDeque::from([(f64::NEG_INFINITY, Arc::new(value))]))
    }

    pub fn push(&mut self, now: f64, value: T) {
        if *self.0.back().unwrap().1 == value {
            return;
        }
        // A superseded sample with zero duration has no contribution.
        if self.0.back().unwrap().0 == now {
            self.0.pop_back();
            if *self.0.back().unwrap().1 == value {
                return;
            }
        }
        let sample = self
            .0
            .iter()
            .find(|(_, v)| **v == value)
            .map_or_else(|| Arc::new(value), |(_, v)| v.clone());
        self.0.push_back((now, sample));
    }

    pub fn advance(&mut self, now: f64) {
        while self
            .0
            .get(1)
            .is_some_and(|(start, _)| now >= start + BLEND_DURATION.as_secs_f64())
        {
            self.0.pop_front();
        }
    }

    pub fn active(&self) -> bool {
        self.0.len() > 1
    }

    pub fn current(&self) -> &Arc<T> {
        &self.0.back().unwrap().1
    }

    pub fn weights(&self, now: f64) -> impl Iterator<Item = (&Arc<T>, f32)> {
        let mut end = 1.0;
        self.0
            .iter()
            .enumerate()
            .rev()
            .map(move |(i, (start, sample))| {
                let begin = if i == 0 {
                    0.0
                } else {
                    (1.0 - (now - start) / BLEND_DURATION.as_secs_f64()).clamp(0.0, 1.0)
                };
                let weight = end - begin;
                end = begin;
                (sample, weight as f32)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pixel(history: &mut TemporalBlend<[f32; 4]>, now: f64) -> [f32; 4] {
        history.advance(now);
        let mut result = [0.0; 4];
        let mut sum = 0.0;
        for (value, weight) in history.weights(now) {
            for i in 0..4 {
                result[i] += value[i] * weight;
            }
            sum += weight;
        }
        assert!((sum - 1.0).abs() < 1e-6);
        result
    }
    #[test]
    fn white_black_white_preserves_both_full_ramps() {
        let mut h = TemporalBlend::stable([1.0; 4]);
        h.push(0.0, [0.0, 0.0, 0.0, 1.0]);
        for (ms, expected) in [
            (0.0, 1.0),
            (37.5, 0.75),
            (75.0, 0.5),
            (112.5, 0.5),
            (150.0, 0.5),
            (187.5, 0.75),
            (225.0, 1.0),
        ] {
            if ms == 75.0 {
                h.push(0.075, [1.0; 4]);
            }
            assert_eq!(
                pixel(&mut h, ms / 1000.0),
                [expected, expected, expected, 1.0]
            );
        }
        assert!(!h.active());
    }
    #[test]
    fn same_timestamp_and_uneven_intervals_preserve_premultiplication() {
        let mut h = TemporalBlend::stable([0.0; 4]);
        h.push(0.0, [1.0; 4]);
        h.push(0.0, [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(pixel(&mut h, 0.075), [0.25, 0.0, 0.0, 0.25]);
        h.push(0.09, [0.0, 1.0, 0.0, 1.0]);
        h.push(0.12, [0.0; 4]);
        h.push(0.13, [0.0; 4]);
        for t in [0.131, 0.136, 0.142] {
            let [r, g, b, a] = pixel(&mut h, t);
            assert!((r - 0.3).abs() < 1e-6 && (g - 0.2).abs() < 1e-6);
            assert_eq!((b, a), (0.0, 0.5));
        }
        assert_eq!(pixel(&mut h, 0.27), [0.0; 4]);
        assert!(!h.active());
    }
}
