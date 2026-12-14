use std::sync::Mutex;

const ALLPASS_DELAYS: [usize; 3] = [89, 197, 331];
const ALLPASS_GAIN: f32 = 0.5;
const ALLPASS_BUF: usize = 331;
const LOW_CUT: f32 = 0.9615;
const LOW_CUT_STAGES: usize = 2;
const FADE_STEP: f32 = 1.0 / 2400.0;
const SILENCE: f32 = 1e-8;
const NATURAL_STEREO_RATIO: f32 = 0.01;
const SLOTS: usize = 4;

pub const MAX_AMOUNT: f32 = 0.8;

#[derive(Clone, Copy)]
struct Slot<T> {
    owner: usize,
    last_used: u64,
    state: T,
}

struct Slots<T> {
    fresh: T,
    items: [Slot<T>; SLOTS],
}

impl<T: Copy> Slots<T> {
    const fn new(fresh: T) -> Self {
        Self {
            fresh,
            items: [Slot { owner: 0, last_used: 0, state: fresh }; SLOTS],
        }
    }

    fn get(&mut self, owner: usize, tick: u64, create: bool) -> Option<&mut T> {
        let idx = match self.items.iter().position(|s| s.owner == owner) {
            Some(i) => i,
            None if !create => return None,
            None => {
                let i = (0..SLOTS).min_by_key(|&i| self.items[i].last_used).unwrap_or(0);
                self.items[i] = Slot { owner, last_used: 0, state: self.fresh };
                i
            }
        };
        self.items[idx].last_used = tick;
        Some(&mut self.items[idx].state)
    }
}

#[derive(Clone, Copy)]
struct Widener {
    amount: f32,
    natural_stereo: bool,
    low_cut: [(f32, f32); LOW_CUT_STAGES],
    lines: [[f32; ALLPASS_BUF]; ALLPASS_DELAYS.len()],
    pos: [usize; ALLPASS_DELAYS.len()],
}

impl Widener {
    const NEW: Self = Self {
        amount: 0.0,
        natural_stereo: false,
        low_cut: [(0.0, 0.0); LOW_CUT_STAGES],
        lines: [[0.0; ALLPASS_BUF]; ALLPASS_DELAYS.len()],
        pos: [0; ALLPASS_DELAYS.len()],
    };

    fn side(&mut self, mid: f32) -> f32 {
        let mut x = mid;
        for (last_in, last_out) in &mut self.low_cut {
            let y = LOW_CUT * (*last_out + x - *last_in);
            (*last_in, *last_out) = (x, y);
            x = y;
        }
        for (i, delay) in ALLPASS_DELAYS.into_iter().enumerate() {
            let slot = &mut self.lines[i][self.pos[i]];
            let delayed = *slot;
            let fed = x + ALLPASS_GAIN * delayed;
            *slot = fed;
            x = delayed - ALLPASS_GAIN * fed;
            self.pos[i] = (self.pos[i] + 1) % delay;
        }
        x
    }

    fn process(&mut self, buf: &mut [f32], target: f32) -> bool {
        if target <= 0.0 && self.amount <= 0.0 {
            return false;
        }
        let (mut mid_energy, mut side_energy) = (0.0f32, 0.0f32);
        for p in buf.chunks_exact(2) {
            let (m, s) = ((p[0] + p[1]) * 0.5, (p[0] - p[1]) * 0.5);
            mid_energy += m * m;
            side_energy += s * s;
        }
        let frames = (buf.len() / 2).max(1) as f32;
        if (mid_energy + side_energy) / frames > SILENCE {
            self.natural_stereo = side_energy > mid_energy * NATURAL_STEREO_RATIO;
        }
        let target = if self.natural_stereo { 0.0 } else { target.clamp(0.0, MAX_AMOUNT) };
        for p in buf.chunks_exact_mut(2) {
            self.amount += (target - self.amount).clamp(-FADE_STEP, FADE_STEP);
            let side = self.side((p[0] + p[1]) * 0.5) * self.amount;
            p[0] += side;
            p[1] -= side;
        }
        true
    }
}

static WIDENERS: Mutex<Slots<Widener>> = Mutex::new(Slots::new(Widener::NEW));

pub fn widen(owner: usize, tick: u64, buf: &mut [f32], target: f32) -> bool {
    let mut slots = WIDENERS.lock().unwrap_or_else(|e| e.into_inner());
    slots
        .get(owner, tick, target > 0.0)
        .is_some_and(|w| w.process(buf, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(frames: usize) -> Vec<f32> {
        let mut seed = 1u32;
        (0..frames)
            .flat_map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 16) as f32 / 65536.0 - 0.5;
                let v = (i as f32 * 0.0262).sin() * 0.2 + noise * 0.1;
                [v, v]
            })
            .collect()
    }

    fn tone(step: f32, frames: usize) -> Vec<f32> {
        (0..frames).flat_map(|i| [(i as f32 * step).sin() * 0.3; 2]).collect()
    }

    fn widened(w: &mut Widener, src: &[f32], target: f32) -> Vec<f32> {
        let mut out = src.to_vec();
        for b in out.chunks_mut(1920) {
            w.process(b, target);
        }
        out
    }

    fn level_db(v: &[f32], side: usize) -> f32 {
        let late = &v[v.len() / 2..];
        let sum: f32 = late.chunks_exact(2).map(|p| p[side] * p[side]).sum();
        10.0 * (sum / (late.len() / 2) as f32 + 1e-12).log10()
    }

    #[test]
    fn mono_voice_becomes_stereo_and_sums_back_to_mono() {
        let src = voice(48_000);
        let out = widened(&mut Widener::NEW, &src, MAX_AMOUNT);
        let mut diff = 0.0f32;
        for (s, o) in src.chunks_exact(2).zip(out.chunks_exact(2)) {
            assert!(((o[0] + o[1]) * 0.5 - s[0]).abs() < 1e-5);
            diff = diff.max((o[0] - o[1]).abs());
        }
        assert!(diff > 0.05);
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    }

    #[test]
    fn both_sides_keep_the_same_loudness() {
        let out = widened(&mut Widener::NEW, &voice(96_000), 0.4);
        let db = level_db(&out, 0) - level_db(&out, 1);
        assert!(db.abs() < 1.5, "{db}");
    }

    #[test]
    fn real_stereo_is_left_alone() {
        let mut src = voice(48_000);
        for p in src.chunks_exact_mut(2) {
            p[1] *= 0.5;
        }
        assert_eq!(widened(&mut Widener::NEW, &src, MAX_AMOUNT), src);
    }

    #[test]
    fn switching_fades_without_a_click() {
        let mut w = Widener::NEW;
        let src = tone(core::f32::consts::TAU / 128.0, 48_000);
        let mut out = widened(&mut w, &src, MAX_AMOUNT);
        let jump = |v: &[f32]| {
            v.chunks_exact(2)
                .zip(v.chunks_exact(2).skip(1))
                .map(|(a, b)| (a[0] - b[0]).abs())
                .fold(0.0f32, f32::max)
        };
        let steady = jump(&src).max(jump(&out[48_000..]));
        let off = widened(&mut w, &src, 0.0);
        assert!(jump(&off[2..]) <= steady * 1.1 && jump(&out) <= steady * 1.1);
        assert_eq!(w.amount, 0.0);
        assert!(!w.process(&mut out[..1920], 0.0));
    }

    #[test]
    fn each_encoder_keeps_its_own_state() {
        let src = voice(960);
        let (mut a, mut b) = (src.clone(), src.clone());
        assert!(!widen(9001, 1, &mut a, 0.0));
        assert!(widen(9001, 2, &mut a, 0.4));
        assert!(widen(9002, 3, &mut b, 0.4));
        assert_eq!(a, b);
    }
}
