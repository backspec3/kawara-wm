use crate::{Clip, Point, PROJECT_COUNT};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(150);
const FRAME_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

impl Direction {
    pub fn shortest(from: usize, to: usize) -> Self {
        let forward = (to + PROJECT_COUNT - from) % PROJECT_COUNT;
        if forward <= PROJECT_COUNT / 2 {
            Self::Forward
        } else {
            Self::Backward
        }
    }

    fn sign(self) -> f64 {
        match self {
            Self::Forward => 1.0,
            Self::Backward => -1.0,
        }
    }
}

pub fn step_project(current: usize, steps: i32) -> usize {
    (current + steps.rem_euclid(PROJECT_COUNT as i32) as usize) % PROJECT_COUNT
}

pub struct Transition {
    from: usize,
    to: usize,
    start: Instant,
    direction: Direction,
}

pub struct Frame {
    pub from: usize,
    pub front: usize,
    direction: f64,
    progress: f64,
}

impl Transition {
    pub fn new(from: usize, to: usize, start: Instant, direction: Direction) -> Self {
        Self {
            from,
            to,
            start,
            direction,
        }
    }

    pub fn frame(&self, now: Instant) -> Option<Frame> {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= DURATION {
            return None;
        }
        let progress = elapsed.as_secs_f64() / DURATION.as_secs_f64();
        Some(Frame {
            from: self.from,
            front: if progress < 0.5 { self.from } else { self.to },
            direction: self.direction.sign(),
            progress: progress * progress * (3.0 - 2.0 * progress),
        })
    }

    pub fn next_frame(&self, now: Instant) -> Instant {
        (now + FRAME_INTERVAL).min(self.start + DURATION)
    }
}

impl Frame {
    pub fn offset(&self, project: usize, (width, height): Point) -> Point {
        let (amount, direction) = if project == self.from {
            (self.progress, -self.direction)
        } else {
            (1.0 - self.progress, self.direction)
        };
        (
            (f64::from(32.min(width / 8)) * amount * direction).round() as i32,
            (f64::from(14.min(height / 8)) * amount).round() as i32,
        )
    }
}

// Clip relative to the shifted window origin so it cannot spill onto another output.
pub fn clip((x, y): Point, (width, height): Point, (w, h): Point) -> Option<Clip> {
    let left = x.saturating_neg().max(0);
    let top = y.saturating_neg().max(0);
    let right = width.saturating_sub(x);
    let bottom = height.saturating_sub(y);
    let right = if w > 0 { right.min(w) } else { right };
    let bottom = if h > 0 { bottom.min(h) } else { bottom };
    (right > left && bottom > top).then(|| (left, top, right - left, bottom - top))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_trade_layers_and_move_in_opposite_directions() {
        let start = Instant::now();
        let transition = Transition::new(0, 1, start, Direction::Forward);
        let size = (1280, 720);
        let first = transition.frame(start).unwrap();
        assert_eq!(first.front, 0);
        assert_eq!(first.offset(0, size), (0, 0));
        assert_eq!(first.offset(1, size), (32, 14));

        let middle = transition.frame(start + Duration::from_millis(75)).unwrap();
        assert_eq!(middle.front, 1);
        assert_eq!(middle.offset(0, size), (-16, 7));
        assert_eq!(middle.offset(1, size), (16, 7));
        assert!(transition.frame(start + DURATION).is_none());
        assert_eq!(
            Transition::new(1, 0, start, Direction::Backward)
                .frame(start)
                .unwrap()
                .offset(0, size),
            (-32, 14)
        );
    }

    #[test]
    fn project_steps_and_direct_animation_directions_wrap() {
        assert_eq!(step_project(8, 1), 0);
        assert_eq!(step_project(0, -1), 8);
        assert_eq!(step_project(8, 3), 2);
        assert_eq!(Direction::shortest(8, 0), Direction::Forward);
        assert_eq!(Direction::shortest(0, 8), Direction::Backward);
        assert_eq!(Direction::shortest(1, 7), Direction::Backward);
    }

    #[test]
    fn clips_a_shifted_window_to_its_output() {
        assert_eq!(
            clip((-12, 56), (200, 100), (150, 50)),
            Some((12, 0, 138, 44))
        );
        assert_eq!(clip((80, 65), (200, 100), (0, 0)), Some((0, 0, 120, 35)));
        assert_eq!(clip((210, 56), (200, 100), (150, 50)), None);
    }
}
