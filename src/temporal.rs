//! Positions retarget from the displayed value. Traversal changes instead keep
//! their original timestamps throughout the finite averaging window.
use std::{collections::VecDeque, time::Duration};

const TRAVERSAL_DURATION: Duration = Duration::from_millis(150);

pub struct AnimatedPosition {
    from: f32,
    pub target: f32,
    started: f64,
    duration: Duration,
}

impl AnimatedPosition {
    pub fn new(value: f32, duration: Duration) -> Self {
        Self {
            from: value,
            target: value,
            started: 0.0,
            duration,
        }
    }

    pub fn active(&self, now: f64) -> bool {
        self.from != self.target && now < self.started + self.duration.as_secs_f64()
    }

    pub fn at(&self, now: f64) -> f32 {
        if !self.active(now) {
            return self.target;
        }
        let t = ((now - self.started) / self.duration.as_secs_f64()).clamp(0.0, 1.0) as f32;
        self.from + (self.target - self.from) * (1.0 - (1.0 - t).powi(3))
    }

    pub fn retarget(&mut self, target: f32, now: f64) {
        if target != self.target {
            self.from = self.at(now);
            self.target = target;
            self.started = now;
        }
    }
}

/// Piecewise-constant navigation states. Only structural changes call push.
/// The oldest retained state covers the window back to its left edge.
pub struct Traversals<T>(VecDeque<(f64, T)>);

impl<T: PartialEq> Traversals<T> {
    pub fn new() -> Self {
        Self(VecDeque::new())
    }

    pub fn current(&self) -> Option<&T> {
        self.0.back().map(|(_, state)| state)
    }
    pub fn current_mut(&mut self) -> Option<&mut T> {
        self.0.back_mut().map(|(_, state)| state)
    }

    pub fn push(&mut self, state: T, now: f64) {
        if self.0.back().is_some_and(|(start, _)| *start == now) {
            self.0.pop_back();
        }
        if self.current() != Some(&state) {
            let start = if self.0.is_empty() {
                f64::NEG_INFINITY
            } else {
                now
            };
            self.0.push_back((start, state));
        }
    }

    pub fn advance(&mut self, now: f64) -> bool {
        let before = self.0.len();
        while self
            .0
            .get(1)
            .is_some_and(|(start, _)| now >= start + TRAVERSAL_DURATION.as_secs_f64())
        {
            self.0.pop_front();
        }
        before != self.0.len()
    }

    pub fn active(&self) -> bool {
        self.0.len() > 1
    }

    pub fn states(&self) -> impl Iterator<Item = &T> {
        self.0.iter().map(|(_, s)| s)
    }

    pub fn weighted(&self, now: f64) -> Vec<(&T, f64)> {
        let mut result: Vec<(&T, f64)> = vec![];
        let mut end = 1.0;
        for (i, (start, state)) in self.0.iter().enumerate().rev() {
            let begin = if i == 0 {
                0.0
            } else {
                (1.0 - (now - start) / TRAVERSAL_DURATION.as_secs_f64()).clamp(0.0, 1.0)
            };
            let weight = end - begin;
            end = begin;
            if weight == 0.0 {
                continue;
            }
            // A -> B -> A can render A once without changing either interval.
            if let Some((_, w)) = result.iter_mut().find(|(s, _)| *s == state) {
                *w += weight;
            } else {
                result.push((state, weight));
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversal_preserves_both_complete_intervals() {
        let mut h = Traversals::new();
        h.push('A', -1.0);
        h.push('B', 0.0);
        for (ms, a) in [
            (0.0, 1.0),
            (37.5, 0.75),
            (75.0, 0.5),
            (112.5, 0.5),
            (150.0, 0.5),
            (187.5, 0.75),
            (225.0, 1.0),
        ] {
            let t = ms / 1000.0;
            if ms == 75.0 {
                h.push('A', t);
            }
            h.advance(t);
            let weights = h.weighted(t);
            let weight = |name| {
                weights
                    .iter()
                    .find(|(s, _)| **s == name)
                    .map_or(0.0, |(_, w)| *w)
            };
            assert!((weight('A') - a).abs() < 1e-12);
            assert!((weight('B') - (1.0 - a)).abs() < 1e-12);
        }
        assert!(!h.active());
        assert_eq!(h.states().count(), 1);
    }

    #[test]
    fn simultaneous_and_uneven_changes_partition_the_window() {
        let mut h = Traversals::new();
        h.push(0, 0.0);
        assert_eq!(h.weighted(0.0), [(&0, 1.0)]);
        h.push(1, 1.0);
        h.push(2, 1.0);
        h.push(2, 1.03);
        assert_eq!(h.states().copied().collect::<Vec<_>>(), [0, 2]);
        assert!((h.weighted(1.03)[0].1 - 0.2).abs() < 1e-12);
        h.push(3, 1.04);
        h.push(4, 1.065);
        for t in [1.081, 1.127, 1.15, 1.196, 1.217] {
            h.advance(t);
            let weights = h.weighted(t);
            assert!(weights.iter().all(|(_, w)| *w > 0.0));
            assert!((weights.iter().map(|(_, w)| w).sum::<f64>() - 1.0).abs() < 1e-12);
        }
        assert_eq!(h.weighted(1.217), [(&4, 1.0)]);
    }
}
