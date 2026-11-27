//! Argon2id settings and calibration (spec Security: "at least 64 MiB of memory and 3 passes,
//! tuned on first run to take about 1 second on that PC").

use std::time::{Duration, Instant};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::Zeroizing;

use crate::error::VaultError;
use crate::key::{KEY_LEN, SecretKey};

/// Argon2id cost settings, stored in the vault header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub memory_kib: u32,
    /// Number of passes.
    pub iterations: u32,
    /// Lanes.
    pub parallelism: u32,
}

/// Largest memory setting accepted from a file header (1 GiB), so a crafted header cannot
/// make the app allocate without limit. Calibration stays well below (512 MiB).
pub(crate) const MAX_OPEN_MEMORY_KIB: u32 = 1024 * 1024;
/// Largest number of passes accepted from a file header (calibration stays at 16 or less).
pub(crate) const MAX_OPEN_ITERATIONS: u32 = 32;
/// Largest number of lanes accepted from a file header.
pub(crate) const MAX_OPEN_PARALLELISM: u32 = 16;

/// Calibration never picks more memory than this (512 MiB, decision 036), so a vault made
/// on a big PC still opens on a small laptop; beyond it, calibration raises passes.
const CALIBRATE_MAX_MEMORY_KIB: u32 = 512 * 1024;
/// Calibration never picks more passes than this.
const CALIBRATE_MAX_ITERATIONS: u32 = 16;
/// Calibration aims below this, so an unlock stays under the spec's 2 s.
const CALIBRATE_MAX_TARGET: Duration = Duration::from_millis(1600);
/// Refinement rounds per phase (each runs one trial derivation).
const CALIBRATE_ROUNDS: usize = 5;

/// True when weak settings may be used for new vaults (tests and `test-support` only).
pub(crate) const WEAK_ALLOWED: bool = cfg!(any(test, feature = "test-support"));

impl KdfParams {
    /// The floor from the spec: 64 MiB and 3 passes. `UnlockedVault::create` and
    /// `change_password` refuse anything weaker (except with the `test-support` feature).
    pub const MINIMUM: KdfParams = KdfParams {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    };

    /// Tunes the settings on this PC so one derivation takes about `target` (the app passes
    /// 1 s) and never more than 2 s, never below [`Self::MINIMUM`].
    ///
    /// *Slow:* runs trial derivations for a few seconds. Background thread only.
    pub fn calibrate(target: Duration) -> KdfParams {
        calibrate_with(target, |params| {
            let salt = [0x5a; crate::format::SALT_LEN];
            let start = Instant::now();
            // A failed trial (out of memory) counts as far too slow, so it is never chosen.
            match derive_key(params, b"calibration password", &salt) {
                Ok(_) => start.elapsed(),
                Err(_) => Duration::MAX,
            }
        })
    }

    /// Tiny settings so tests run fast. Never use these for a real vault.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insecure_for_tests() -> KdfParams {
        KdfParams {
            memory_kib: 64,
            iterations: 1,
            parallelism: 1,
        }
    }

    /// True if these settings are at least as strong as [`Self::MINIMUM`].
    pub fn meets_minimum(&self) -> bool {
        self.memory_kib >= Self::MINIMUM.memory_kib
            && self.iterations >= Self::MINIMUM.iterations
            && self.parallelism >= Self::MINIMUM.parallelism
    }

    /// The settings as Argon2 parameters, if Argon2 accepts them and they are within the
    /// caps for opening a file.
    pub(crate) fn to_argon2(self) -> Result<Params, VaultError> {
        if self.memory_kib > MAX_OPEN_MEMORY_KIB
            || self.iterations > MAX_OPEN_ITERATIONS
            || self.parallelism > MAX_OPEN_PARALLELISM
        {
            return Err(VaultError::BadKdfParams);
        }
        Params::new(
            self.memory_kib,
            self.iterations,
            self.parallelism,
            Some(KEY_LEN),
        )
        .map_err(|_| VaultError::BadKdfParams)
    }
}

/// Checks settings for a new vault or a new password: valid, within the caps, and (unless
/// `weak_allowed`) at least [`KdfParams::MINIMUM`].
pub(crate) fn check_new_params(params: KdfParams, weak_allowed: bool) -> Result<(), VaultError> {
    params.to_argon2()?;
    if !weak_allowed && !params.meets_minimum() {
        return Err(VaultError::BadKdfParams);
    }
    Ok(())
}

/// Argon2id (version 0x13) of `secret` with `salt`, written straight into key memory.
/// The working memory is wiped before it is freed. *Slow.*
pub(crate) fn derive_key(
    params: KdfParams,
    secret: &[u8],
    salt: &[u8],
) -> Result<SecretKey, VaultError> {
    let argon_params = params.to_argon2()?;
    let blocks = argon_params.block_count();
    let mut memory: Zeroizing<Vec<Block>> = Zeroizing::new(Vec::new());
    memory
        .try_reserve_exact(blocks)
        .map_err(|_| VaultError::Crypto)?;
    memory.resize(blocks, Block::new());
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
    let mut key = SecretKey::zeroed();
    argon
        .hash_password_into_with_memory(secret, salt, key.as_mut_bytes(), memory.as_mut_slice())
        .map_err(|_| VaultError::Crypto)?;
    Ok(key)
}

/// The calibration search, with the timing function passed in so it can be tested.
///
/// Phase 1 raises memory (proportionally to the measured time) up to 512 MiB; phase 2 raises
/// passes if memory is maxed out and the target is still not reached. A trial is kept only
/// if it took at most 15 % more than the target (and the target is capped at 1.6 s).
fn calibrate_with(target: Duration, mut measure: impl FnMut(KdfParams) -> Duration) -> KdfParams {
    let target = target.min(CALIBRATE_MAX_TARGET).as_secs_f64();
    let close_enough = target * 0.85;
    let upper = target * 1.15;

    let mut best = KdfParams::MINIMUM;
    let mut best_time = measure(best).as_secs_f64();

    // Phase 1: memory, in whole MiB.
    let mut probe = best.memory_kib;
    let mut probe_time = best_time;
    for _ in 0..CALIBRATE_ROUNDS {
        if best_time >= close_enough || probe_time <= 0.0 {
            break;
        }
        let scaled = f64::from(probe) * target / probe_time;
        let next = round_mib(scaled).clamp(KdfParams::MINIMUM.memory_kib, CALIBRATE_MAX_MEMORY_KIB);
        if next == probe {
            break;
        }
        let candidate = KdfParams {
            memory_kib: next,
            ..best
        };
        let time = measure(candidate).as_secs_f64();
        probe = next;
        probe_time = time;
        if time <= upper && next > best.memory_kib {
            best = candidate;
            best_time = time;
        }
    }

    // Phase 2: passes, only once memory is at the calibration cap.
    if best.memory_kib == CALIBRATE_MAX_MEMORY_KIB {
        let mut probe = best.iterations;
        let mut probe_time = best_time;
        for _ in 0..CALIBRATE_ROUNDS {
            if best_time >= close_enough || probe_time <= 0.0 {
                break;
            }
            let scaled = (f64::from(probe) * target / probe_time).floor();
            let next = (scaled.min(f64::from(CALIBRATE_MAX_ITERATIONS)) as u32)
                .max(KdfParams::MINIMUM.iterations);
            if next == probe {
                break;
            }
            let candidate = KdfParams {
                iterations: next,
                ..best
            };
            let time = measure(candidate).as_secs_f64();
            probe = next;
            probe_time = time;
            if time <= upper && next > best.iterations {
                best = candidate;
                best_time = time;
            }
        }
    }
    best
}

/// KiB rounded down to whole MiB, saturating at `u32::MAX`.
fn round_mib(kib: f64) -> u32 {
    let mib = (kib / 1024.0).floor();
    if mib >= f64::from(u32::MAX / 1024) {
        u32::MAX / 1024 * 1024
    } else {
        mib.max(0.0) as u32 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake PC where time grows linearly with memory × passes.
    fn linear(ns_per_kib_pass: f64) -> impl FnMut(KdfParams) -> Duration {
        move |p| {
            Duration::from_secs_f64(
                f64::from(p.memory_kib) * f64::from(p.iterations) * ns_per_kib_pass * 1e-9,
            )
        }
    }

    fn time_of(p: KdfParams, ns: f64) -> f64 {
        f64::from(p.memory_kib) * f64::from(p.iterations) * ns * 1e-9
    }

    #[test]
    fn minimum_matches_spec() {
        assert_eq!(KdfParams::MINIMUM.memory_kib, 65_536);
        assert_eq!(KdfParams::MINIMUM.iterations, 3);
        assert_eq!(KdfParams::MINIMUM.parallelism, 1);
        assert!(KdfParams::MINIMUM.meets_minimum());
        assert!(!KdfParams::insecure_for_tests().meets_minimum());
    }

    #[test]
    fn weak_not_allowed() {
        let weak = KdfParams::insecure_for_tests();
        assert!(matches!(
            check_new_params(weak, false),
            Err(VaultError::BadKdfParams)
        ));
        for weaker in [
            KdfParams {
                memory_kib: 64 * 1024 - 1024,
                ..KdfParams::MINIMUM
            },
            KdfParams {
                iterations: 2,
                ..KdfParams::MINIMUM
            },
        ] {
            assert!(check_new_params(weaker, false).is_err(), "{weaker:?}");
        }
        assert!(check_new_params(KdfParams::MINIMUM, false).is_ok());
        assert!(check_new_params(weak, true).is_ok());
        // Absurd settings are refused even when weak ones are allowed.
        let absurd = KdfParams {
            memory_kib: u32::MAX,
            ..KdfParams::MINIMUM
        };
        assert!(check_new_params(absurd, true).is_err());
    }

    #[test]
    fn cap_values() {
        assert_eq!(MAX_OPEN_MEMORY_KIB, 1024 * 1024, "1 GiB");
        assert_eq!(MAX_OPEN_ITERATIONS, 32);
        assert_eq!(MAX_OPEN_PARALLELISM, 16);
        assert_eq!(CALIBRATE_MAX_MEMORY_KIB, 512 * 1024);
        assert_eq!(CALIBRATE_MAX_ITERATIONS, 16);
    }

    #[test]
    fn open_caps() {
        let ok = KdfParams {
            memory_kib: MAX_OPEN_MEMORY_KIB,
            iterations: MAX_OPEN_ITERATIONS,
            parallelism: MAX_OPEN_PARALLELISM,
        };
        assert!(ok.to_argon2().is_ok());
        for bad in [
            KdfParams {
                memory_kib: MAX_OPEN_MEMORY_KIB + 1,
                ..ok
            },
            KdfParams {
                iterations: MAX_OPEN_ITERATIONS + 1,
                ..ok
            },
            KdfParams {
                parallelism: MAX_OPEN_PARALLELISM + 1,
                ..ok
            },
            KdfParams {
                iterations: 0,
                ..ok
            },
            KdfParams {
                parallelism: 0,
                ..ok
            },
            KdfParams {
                memory_kib: 7,
                iterations: 1,
                parallelism: 1,
            },
        ] {
            assert!(
                matches!(bad.to_argon2(), Err(VaultError::BadKdfParams)),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn derive_is_deterministic_and_salted() {
        let p = KdfParams::insecure_for_tests();
        let salt_a = [1u8; 32];
        let salt_b = [2u8; 32];
        let a1 = derive_key(p, b"password", &salt_a).expect("derive");
        let a2 = derive_key(p, b"password", &salt_a).expect("derive");
        let b = derive_key(p, b"password", &salt_b).expect("derive");
        let c = derive_key(p, b"passwore", &salt_a).expect("derive");
        assert_eq!(a1.as_bytes(), a2.as_bytes());
        assert_ne!(a1.as_bytes(), b.as_bytes());
        assert_ne!(a1.as_bytes(), c.as_bytes());
    }

    #[test]
    fn derive_matches_argon2_reference() {
        // Same inputs through the crate's own allocating API must give the same output.
        let p = KdfParams {
            memory_kib: 256,
            iterations: 2,
            parallelism: 2,
        };
        let salt = [9u8; 32];
        let ours = derive_key(p, b"pw", &salt).expect("derive");
        let mut theirs = [0u8; 32];
        Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            p.to_argon2().expect("params"),
        )
        .hash_password_into(b"pw", &salt, &mut theirs)
        .expect("hash");
        assert_eq!(ours.as_bytes(), &theirs);
    }

    #[test]
    fn calibrate_fast_pc_raises_memory_first() {
        // Minimum takes 0.2 s: memory should grow to about 5× (320 MiB, under the cap).
        let ns = 0.2 / (65_536.0 * 3.0) * 1e9;
        let p = calibrate_with(Duration::from_secs(1), linear(ns));
        assert_eq!(p.iterations, 3);
        assert!(p.memory_kib > KdfParams::MINIMUM.memory_kib);
        let t = time_of(p, ns);
        assert!((0.85..=1.15).contains(&t), "{t} s for {p:?}");
    }

    #[test]
    fn calibrate_very_fast_pc_raises_passes_after_memory() {
        // Minimum takes 5 ms: 512 MiB is not enough, so passes go up too.
        let ns = 0.005 / (65_536.0 * 3.0) * 1e9;
        let p = calibrate_with(Duration::from_secs(1), linear(ns));
        assert_eq!(p.memory_kib, CALIBRATE_MAX_MEMORY_KIB);
        assert!(p.iterations > 3);
        let t = time_of(p, ns);
        assert!(t <= 1.15, "{t} s for {p:?}");
    }

    #[test]
    fn calibrate_slow_pc_stays_at_minimum() {
        let ns = 3.0 / (65_536.0 * 3.0) * 1e9;
        let p = calibrate_with(Duration::from_secs(1), linear(ns));
        assert_eq!(p, KdfParams::MINIMUM);
    }

    #[test]
    fn calibrate_caps_target_below_two_seconds() {
        let ns = 0.1 / (65_536.0 * 3.0) * 1e9;
        let p = calibrate_with(Duration::from_secs(10), linear(ns));
        assert!(time_of(p, ns) < 2.0);
    }

    #[test]
    fn calibrate_never_picks_a_failed_trial() {
        let p = calibrate_with(Duration::from_secs(1), |p| {
            if p == KdfParams::MINIMUM {
                Duration::from_millis(100)
            } else {
                Duration::MAX
            }
        });
        assert_eq!(p, KdfParams::MINIMUM);
    }

    /// Real timing on this machine. Run with
    /// `cargo test --release -p shellf-vault -- --ignored calibration_timing --nocapture`.
    #[test]
    #[ignore = "slow: real Argon2id timing"]
    fn calibration_timing() {
        let start = Instant::now();
        let p = KdfParams::calibrate(Duration::from_secs(1));
        let calibrate_time = start.elapsed();
        let start = Instant::now();
        derive_key(p, b"password", &[0u8; 32]).expect("derive");
        let derive_time = start.elapsed();
        println!("calibrated {p:?} in {calibrate_time:?}; one derivation took {derive_time:?}");
        assert!(p.meets_minimum());
        assert!(derive_time < Duration::from_secs(2));
    }
}
