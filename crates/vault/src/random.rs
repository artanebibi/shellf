//! OS randomness (`getrandom`, which uses `ProcessPrng` on Windows). No user-space RNG.

use crate::error::VaultError;

/// Fills `dest` with random bytes from the operating system.
pub(crate) fn fill(dest: &mut [u8]) -> Result<(), VaultError> {
    getrandom::fill(dest).map_err(|_| VaultError::Crypto)
}

/// A random array, for salts and nonces.
pub(crate) fn array<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut out = [0u8; N];
    fill(&mut out)?;
    Ok(out)
}

/// A uniformly random number in `0..bound` (rejection sampling, so no modulo bias).
///
/// Panics if the OS random source fails, which on supported Windows versions does not
/// happen (`ProcessPrng` is documented never to fail). Also panics on `bound == 0`.
pub(crate) fn below(bound: u32) -> u32 {
    assert!(bound > 0, "empty range");
    // The largest multiple of `bound` that fits in 2^32; draws at or above it are rejected.
    let zone = u64::from(u32::MAX) + 1 - ((u64::from(u32::MAX) + 1) % u64::from(bound));
    loop {
        let draw = getrandom::u32().expect("the system random number generator failed");
        if u64::from(draw) < zone {
            return draw % bound;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_stays_in_range() {
        for bound in [1, 2, 3, 12, 7776, u32::MAX] {
            for _ in 0..200 {
                assert!(below(bound) < bound);
            }
        }
    }

    #[test]
    fn below_is_roughly_uniform() {
        const DRAWS: usize = 120_000;
        let mut counts = [0usize; 12];
        for _ in 0..DRAWS {
            counts[below(12) as usize] += 1;
        }
        let expected = DRAWS / 12;
        for (value, &count) in counts.iter().enumerate() {
            // 5 % tolerance is far outside normal variation (about 1 % here).
            assert!(
                count.abs_diff(expected) < expected / 20,
                "value {value} drawn {count} times, expected about {expected}"
            );
        }
    }

    #[test]
    fn arrays_differ() {
        let a: [u8; 32] = array().expect("random");
        let b: [u8; 32] = array().expect("random");
        assert_ne!(a, b);
    }
}
