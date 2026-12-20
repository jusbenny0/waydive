//! Closed-loop pointer positioning on top of relative moves.
//!
//! Absolute uinput moves land hundreds of pixels off on Plasma because of
//! libinput acceleration. Instead: move relatively, read the real position
//! back from the compositor, correct, and adapt the gain to the observed
//! acceleration. Same algorithm as `Pointer.move` in `src/waydive/input.py`
//! (measured there: ±1 px in 3–4 steps, 70–100 ms).

/// What the loop needs from the platform. Implemented over uinput + KWin on
/// Linux, and by a simulated screen in tests.
pub trait PointerIo {
    fn position(&mut self) -> Result<(i64, i64), String>;
    fn move_relative(&mut self, dx: i64, dy: i64) -> Result<(), String>;
    /// Give the compositor time to apply a move (no-op in tests).
    fn settle(&mut self) {}
}

pub struct LoopConfig {
    pub max_iter: u32,
    pub tolerance: i64,
    /// Initial guess for acceleration on large moves.
    pub initial_gain: f64,
}

impl Default for LoopConfig {
    fn default() -> Self {
        Self { max_iter: 15, tolerance: 1, initial_gain: 2.0 }
    }
}

pub const INTERFERENCE: &str = "the pointer was moved by someone else";

/// Move the pointer to (tx, ty) in global logical coordinates.
/// Returns the final position, or an error if it did not converge or the
/// user moved the mouse meanwhile (seen live on 20. 12. 2026: a click then
/// lands somewhere else, e.g. in the panel). Callers must not click on error.
pub fn move_to(io: &mut impl PointerIo, tx: i64, ty: i64, cfg: &LoopConfig) -> Result<(i64, i64), String> {
    let mut gain = cfg.initial_gain;
    let (mut x, mut y) = io.position()?;
    let mut stalled = 0;
    for _ in 0..cfg.max_iter {
        let (dx, dy) = (tx - x, ty - y);
        if dx.abs() <= cfg.tolerance && dy.abs() <= cfg.tolerance {
            // Re-read once: a hand on the mouse shows up as drift after arrival.
            io.settle();
            let (fx, fy) = io.position()?;
            if (fx - x).abs() > cfg.tolerance + 1 || (fy - y).abs() > cfg.tolerance + 1 {
                return Err(format!("{INTERFERENCE}: it drifted from ({x},{y}) to ({fx},{fy}) after arriving; not clicking"));
            }
            return Ok((fx, fy));
        }
        let mut cx = (dx as f64 / gain).round() as i64;
        let mut cy = (dy as f64 / gain).round() as i64;
        if cx == 0 && dx != 0 {
            cx = dx.signum();
        }
        if cy == 0 && dy != 0 {
            cy = dy.signum();
        }
        io.move_relative(cx, cy)?;
        io.settle();
        let (nx, ny) = io.position()?;
        let commanded = cx.abs() + cy.abs();
        let actual = (nx - x).abs() + (ny - y).abs();
        // Acceleration scales a move but never reverses it or multiplies it
        // beyond the gain clamp: anything else is another input device.
        let along = cx * (nx - x) + cy * (ny - y);
        if commanded > 3 && (along < 0 || actual > 4 * commanded + 8) {
            return Err(format!("{INTERFERENCE}: moved ({},{}) for a command of ({cx},{cy}); not clicking", nx - x, ny - y));
        }
        if commanded > 3 && actual > 0 {
            gain = (actual as f64 / commanded as f64).clamp(0.5, 4.0);
        }
        // Pinned at a screen edge (target off screen): give up early.
        stalled = if (nx, ny) == (x, y) { stalled + 1 } else { 0 };
        (x, y) = (nx, ny);
        if stalled >= 2 {
            break;
        }
    }
    Err(format!("pointer did not reach ({tx},{ty}); stuck at ({x},{y})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulates libinput acceleration: moves > 10 units are amplified 2x.
    struct FakeScreen {
        x: i64,
        y: i64,
        moves: u32,
    }

    impl PointerIo for FakeScreen {
        fn position(&mut self) -> Result<(i64, i64), String> {
            Ok((self.x, self.y))
        }
        fn move_relative(&mut self, dx: i64, dy: i64) -> Result<(), String> {
            let k = if dx.abs().max(dy.abs()) > 10 { 2.0 } else { 1.0 };
            self.x += (dx as f64 * k).round() as i64;
            self.y += (dy as f64 * k).round() as i64;
            self.moves += 1;
            Ok(())
        }
    }

    #[test]
    fn closed_loop_converges() {
        let mut s = FakeScreen { x: 100, y: 100, moves: 0 };
        for (tx, ty) in [(1500, 900), (3000, 200), (5, 5), (1702, 503)] {
            let (x, y) = move_to(&mut s, tx, ty, &LoopConfig::default()).unwrap();
            assert!((x - tx).abs() <= 1 && (y - ty).abs() <= 1);
        }
        assert!(s.moves < 40, "too many steps: {}", s.moves);
    }

    #[test]
    fn stuck_pointer_reports_error() {
        struct Stuck;
        impl PointerIo for Stuck {
            fn position(&mut self) -> Result<(i64, i64), String> {
                Ok((0, 0))
            }
            fn move_relative(&mut self, _: i64, _: i64) -> Result<(), String> {
                Ok(())
            }
        }
        struct Count(u32);
        impl PointerIo for Count {
            fn position(&mut self) -> Result<(i64, i64), String> {
                Ok((0, 0))
            }
            fn move_relative(&mut self, _: i64, _: i64) -> Result<(), String> {
                self.0 += 1;
                Ok(())
            }
        }
        assert!(move_to(&mut Stuck, 50, 50, &LoopConfig::default()).is_err());
        let mut c = Count(0);
        assert!(move_to(&mut c, 50, 50, &LoopConfig::default()).is_err());
        assert_eq!(c.0, 2, "gives up after two moves without progress");
    }

    /// A fake screen plus a hand on the mouse that adds its own motion.
    struct Hand {
        s: FakeScreen,
        push: Vec<(i64, i64)>,
        reads: u32,
        push_on_read: u32,
    }
    impl PointerIo for Hand {
        fn position(&mut self) -> Result<(i64, i64), String> {
            self.reads += 1;
            if self.reads >= self.push_on_read {
                if let Some((dx, dy)) = self.push.pop() {
                    self.s.x += dx;
                    self.s.y += dy;
                }
            }
            self.s.position()
        }
        fn move_relative(&mut self, dx: i64, dy: i64) -> Result<(), String> {
            self.s.move_relative(dx, dy)
        }
    }

    #[test]
    fn user_moving_the_mouse_is_detected() {
        // pulled the other way during the first big move
        let mut h = Hand { s: FakeScreen { x: 100, y: 100, moves: 0 }, push: vec![(-2000, -1000)], reads: 0, push_on_read: 2 };
        let e = move_to(&mut h, 1500, 900, &LoopConfig::default()).unwrap_err();
        assert!(e.starts_with(INTERFERENCE), "{e}");
        // nudged after arriving: the final re-read catches it
        let mut h = Hand { s: FakeScreen { x: 1500, y: 900, moves: 0 }, push: vec![(30, 0)], reads: 0, push_on_read: 2 };
        let e = move_to(&mut h, 1500, 900, &LoopConfig::default()).unwrap_err();
        assert!(e.contains("drifted"), "{e}");
        // a steady hand: no false alarm
        let mut h = Hand { s: FakeScreen { x: 10, y: 10, moves: 0 }, push: vec![], reads: 0, push_on_read: 0 };
        assert!(move_to(&mut h, 2000, 1200, &LoopConfig::default()).is_ok());
    }
}
