//! Positions retarget from the displayed value. Role changes instead keep
//! their original timestamps throughout the finite averaging window.
use std::{collections::VecDeque, time::Duration};

const ROLE_DURATION: Duration = Duration::from_millis(150);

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnRole {
    Active,
    Ancestor,
    Absent,
}

#[derive(Default, Debug, PartialEq)]
pub struct RoleWeights {
    pub active: f32,
    pub ancestor: f32,
    pub absent: f32,
}

pub struct RoleHistory(VecDeque<(f64, ColumnRole)>);

impl RoleHistory {
    pub fn stable(role: ColumnRole) -> Self {
        Self(VecDeque::from([(f64::NEG_INFINITY, role)]))
    }

    pub fn current(&self) -> ColumnRole {
        self.0.back().unwrap().1
    }

    pub fn set(&mut self, role: ColumnRole, now: f64) {
        if role == self.current() {
            return;
        }
        // Multiple changes at one timestamp leave only the final role.
        if self.0.back().unwrap().0 == now {
            self.0.pop_back();
        }
        if role != self.current() {
            self.0.push_back((now, role));
        }
    }

    pub fn advance(&mut self, now: f64) {
        while self
            .0
            .get(1)
            .is_some_and(|(start, _)| now >= start + ROLE_DURATION.as_secs_f64())
        {
            self.0.pop_front();
        }
    }

    pub fn active(&self) -> bool {
        self.0.len() > 1
    }

    // Each role owns the interval until the next change, clipped to the
    // preceding 150 ms. The oldest retained role covers the rest.
    pub fn weights(&self, now: f64) -> RoleWeights {
        let (mut active, mut ancestor, mut absent) = (0.0, 0.0, 0.0);
        let mut end = 1.0;
        for (i, &(start, role)) in self.0.iter().enumerate().rev() {
            let begin = if i == 0 {
                0.0
            } else {
                (1.0 - (now - start) / ROLE_DURATION.as_secs_f64()).clamp(0.0, 1.0)
            };
            let weight = end - begin;
            match role {
                ColumnRole::Active => active += weight,
                ColumnRole::Ancestor => ancestor += weight,
                ColumnRole::Absent => absent += weight,
            }
            end = begin;
        }
        RoleWeights {
            active: active as f32,
            ancestor: ancestor as f32,
            absent: absent as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ColumnRole::*, *};

    #[test]
    fn overlapping_changes_preserve_both_full_ramps() {
        let mut h = RoleHistory::stable(Active);
        h.set(Ancestor, 0.0);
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
                h.set(Active, t);
            }
            h.advance(t);
            assert_eq!(
                h.weights(t),
                RoleWeights {
                    active: a,
                    ancestor: 1.0 - a,
                    absent: 0.0
                }
            );
        }
        assert!(!h.active());
    }

    #[test]
    fn visibility_and_role_intervals_sum_to_one() {
        for (from, to) in [
            (Active, Ancestor),
            (Ancestor, Active),
            (Active, Absent),
            (Absent, Active),
        ] {
            let mut h = RoleHistory::stable(from);
            h.set(to, 1.0);
            h.set(to, 1.04);
            let w = h.weights(1.075);
            assert_eq!(w.active, 0.5);
            assert_eq!(w.active + w.ancestor + w.absent, 1.0);
            h.advance(1.15);
            assert!(!h.active());
            assert_eq!(h.weights(1.15), RoleHistory::stable(to).weights(1.15));
        }
        let mut h = RoleHistory::stable(Absent);
        h.set(Active, 0.0);
        h.set(Ancestor, 0.09);
        h.set(Absent, 0.12);
        for now in [0.131, 0.136, 0.142] {
            let w = h.weights(now);
            assert_eq!((w.active, w.ancestor, w.absent), (0.6, 0.2, 0.2));
        }
        h.set(Active, 0.15);
        h.set(Absent, 0.15);
        h.advance(0.27);
        assert!(!h.active());
        assert_eq!(h.weights(0.27).absent, 1.0);
    }
}
