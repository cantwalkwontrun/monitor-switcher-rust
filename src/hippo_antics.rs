//! Purely visual, visible-idle-time behaviour; never interacts with the PC.
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Antic {
    Jump,
    Graze,
    Yawn,
    Bump,
    Smoke,
    Inject,
    Drugged,
    Fire,
    SmokeFire,
    Poop,
}

impl Antic {
    pub fn duration(self) -> f32 {
        match self {
            Self::Jump => 0.9,
            Self::Graze | Self::Fire => 4.0,
            Self::Yawn => 2.8,
            Self::Bump => 1.0,
            Self::Smoke => 6.0,
            Self::Inject => 3.6,
            Self::Drugged => 5.0,
            Self::SmokeFire => 3.5,
            Self::Poop => 1.8,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Playing {
    pub kind: Antic,
    pub elapsed: f32,
}

impl Playing {
    pub fn progress(self) -> f32 {
        (self.elapsed / self.kind.duration()).clamp(0.0, 1.0)
    }
}

pub struct Antics {
    rng: u64,
    until_next: f32,
    pub playing: Option<Playing>,
}

impl Default for Antics {
    fn default() -> Self {
        // Non-cryptographic animation variety only; never stored or transmitted.
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |time| time.as_nanos() as u64);
        Self {
            rng: seed | 1,
            until_next: 8.0,
            playing: None,
        }
    }
}

impl Antics {
    fn next(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn choose(roll: u32) -> Option<Antic> {
        // One decision per 7–16 visible idle seconds, not per frame.
        // Smoking and the cartoon injection each get 2,200 of 10,000 rolls.
        match roll % 10_000 {
            0..2425 => Some(Antic::Jump),
            2425..4850 => Some(Antic::Graze),
            4850..5400 => Some(Antic::Yawn),
            5400..5450 => None,
            5450..7650 => Some(Antic::Smoke),
            7650..7750 => Some(Antic::Fire),
            7750..7800 => Some(Antic::Poop),
            _ => Some(Antic::Inject),
        }
    }

    fn continuation(kind: Antic, roll: u64) -> Option<Antic> {
        match kind {
            Antic::Inject => Some(Antic::Drugged),
            Antic::Smoke if roll.is_multiple_of(100) => Some(Antic::SmokeFire),
            _ => None,
        }
    }

    pub fn moving(&self) -> bool {
        self.playing.is_none_or(|active| {
            matches!(active.kind, Antic::Jump | Antic::Fire | Antic::SmokeFire)
        })
    }

    pub fn cancel(&mut self) {
        self.playing = None;
        self.until_next = self.until_next.max(3.0);
    }

    pub fn advance(&mut self, elapsed: f32, idle: bool, hit_edge: bool) {
        if !idle {
            self.cancel();
            return;
        }
        let elapsed = elapsed.clamp(0.0, 0.2);
        if let Some(mut active) = self.playing {
            active.elapsed += elapsed;
            if active.elapsed < active.kind.duration() {
                self.playing = Some(active);
            } else {
                self.playing = Self::continuation(active.kind, self.next())
                    .map(|kind| Playing { kind, elapsed: 0.0 });
                self.until_next = 7.0 + (self.next() % 9000) as f32 / 1000.0;
            }
            return;
        }
        if hit_edge && self.next().is_multiple_of(3) {
            self.playing = Some(Playing {
                kind: Antic::Bump,
                elapsed: 0.0,
            });
            return;
        }
        self.until_next -= elapsed;
        if self.until_next <= 0.0 {
            self.playing = Self::choose((self.next() % 10_000) as u32)
                .map(|kind| Playing { kind, elapsed: 0.0 });
            self.until_next = 7.0 + (self.next() % 9000) as f32 / 1000.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_antics_are_always_available_with_the_requested_relative_rarity() {
        let count = |kind| {
            (0..10_000)
                .filter(|roll| Antics::choose(*roll) == Some(kind))
                .count()
        };
        assert_eq!(count(Antic::Jump), 2425);
        assert_eq!(count(Antic::Graze), 2425);
        assert_eq!(count(Antic::Yawn), 550);
        assert_eq!(count(Antic::Smoke), 2200);
        assert_eq!(count(Antic::Fire), 100);
        assert_eq!(count(Antic::Poop), 50);
        assert_eq!(count(Antic::Inject), 2200);
        assert_eq!(
            (0..100)
                .filter(|roll| Antics::continuation(Antic::Smoke, *roll) == Some(Antic::SmokeFire))
                .count(),
            1
        );
        assert_eq!(Antics::continuation(Antic::Smoke, 99), None);
        assert_eq!(
            Antics::continuation(Antic::Inject, 99),
            Some(Antic::Drugged)
        );
    }

    #[test]
    fn every_antic_runs_while_idle_and_yields_to_app_actions() {
        for kind in [
            Antic::Jump,
            Antic::Graze,
            Antic::Yawn,
            Antic::Bump,
            Antic::Smoke,
            Antic::Inject,
            Antic::Drugged,
            Antic::Fire,
            Antic::SmokeFire,
            Antic::Poop,
        ] {
            let mut antics = Antics {
                rng: 1,
                until_next: 1.0,
                playing: Some(Playing { kind, elapsed: 0.5 }),
            };
            antics.advance(0.1, true, false);
            assert_eq!(antics.playing.unwrap().kind, kind);
            antics.advance(0.1, false, false);
            assert!(antics.playing.is_none());
        }
    }

    #[test]
    fn drug_sequence_and_smoke_fire_finish_without_looping_or_replaying_hidden_time() {
        let mut antics = Antics {
            rng: 1,
            until_next: 8.0,
            playing: Some(Playing {
                kind: Antic::Inject,
                elapsed: Antic::Inject.duration() - 0.01,
            }),
        };
        antics.advance(0.1, true, false);
        assert_eq!(antics.playing.unwrap().kind, Antic::Drugged);
        for _ in 0..60 {
            antics.advance(0.1, true, false);
        }
        assert!(antics.playing.is_none());
        antics.playing = Some(Playing {
            kind: Antic::SmokeFire,
            elapsed: 3.49,
        });
        antics.advance(0.1, true, false);
        assert!(antics.playing.is_none());
        antics.advance(3600.0, true, false);
        assert!(antics.playing.is_none());
        assert!(antics.until_next >= 6.8);
    }

    #[test]
    fn wall_bumps_are_optional_and_the_clock_is_seeded_per_instance() {
        let mut bumps = 0;
        for seed in 1..100 {
            let mut antics = Antics {
                rng: seed,
                until_next: 8.0,
                playing: None,
            };
            antics.advance(0.1, true, true);
            if antics
                .playing
                .is_some_and(|active| active.kind == Antic::Bump)
            {
                bumps += 1;
            }
        }
        assert!(bumps > 10 && bumps < 80);
        assert!(Antics::default().rng != 0);
    }
}
