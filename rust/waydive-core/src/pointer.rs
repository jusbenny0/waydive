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

/// Move the pointer to (tx, ty) in global logical coordinates.
/// Returns the final position, or an error if it did not converge.
pub fn move_to(io: &mut impl PointerIo, tx: i64, ty: i64, cfg: &LoopConfig) -> Result<(i64, i64), String> {
    let mut gain = cfg.initial_gain;
    let (mut x, mut y) = io.position()?;
    let mut stalled = 0;
    for _ in 0..cfg.max_iter {
        let (dx, dy) = (tx - x, ty - y);
        if dx.abs() <= cfg.tolerance && dy.abs() <= cfg.tolerance {
            return Ok((x, y));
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
}
