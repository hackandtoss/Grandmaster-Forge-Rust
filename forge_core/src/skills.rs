//! A light, honest skill profile: one success rate per area the app can actually
//! measure, with a Bayesian credible range so a handful of attempts never looks
//! like a firm verdict.
//!
//! Each area is a count of successes out of trials (a right drill answer, a clean
//! puzzle solve, a game move that was not a mistake). The estimate is the posterior
//! of a Beta(1, 1) prior updated with those counts; the range is the central 80%
//! credible interval. Areas with fewer than [`MIN_TRIALS`] trials are shown as
//! "not enough evidence" rather than as a number.

/// Fewest trials before an estimate is shown.
pub const MIN_TRIALS: u32 = 20;

/// Probability mass inside the credible range.
pub const CREDIBLE_MASS: f64 = 0.8;

/// The raw evidence for one skill.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillEvidence {
    /// Short name, e.g. "Opening recall".
    pub name: String,
    /// What the number is based on, e.g. "right answers in repertoire drills".
    pub basis: String,
    pub successes: u32,
    pub trials: u32,
}

impl SkillEvidence {
    pub fn new(name: &str, basis: &str, successes: u32, trials: u32) -> Self {
        Self {
            name: name.to_string(),
            basis: basis.to_string(),
            successes: successes.min(trials),
            trials,
        }
    }
}

/// A skill estimate ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillEstimate {
    pub name: String,
    pub basis: String,
    pub trials: u32,
    /// Posterior mean success rate (0..1).
    pub mean: f64,
    /// Lower and upper ends of the 80% credible range (0..1).
    pub low: f64,
    pub high: f64,
    /// Whether there are at least [`MIN_TRIALS`] trials.
    pub enough: bool,
}

/// Beta(1, 1) posterior summary for each piece of evidence, in the given order.
pub fn estimate_skills(evidence: &[SkillEvidence]) -> Vec<SkillEstimate> {
    evidence.iter().map(estimate).collect()
}

/// Beta(1, 1) posterior summary for one piece of evidence.
pub fn estimate(e: &SkillEvidence) -> SkillEstimate {
    let a = f64::from(e.successes) + 1.0;
    let b = f64::from(e.trials - e.successes) + 1.0;
    let tail = (1.0 - CREDIBLE_MASS) / 2.0;
    SkillEstimate {
        name: e.name.clone(),
        basis: e.basis.clone(),
        trials: e.trials,
        mean: a / (a + b),
        low: beta_quantile(tail, a, b),
        high: beta_quantile(1.0 - tail, a, b),
        enough: e.trials >= MIN_TRIALS,
    }
}

/// ln Γ(x) for x > 0 (Lanczos approximation, |error| < 2e-10).
fn ln_gamma(x: f64) -> f64 {
    const G: [f64; 6] = [
        76.180_091_729_471_46,
        -86.505_320_329_416_77,
        24.014_098_240_830_91,
        -1.231_739_572_450_155,
        0.001_208_650_973_866_179,
        -0.000_005_395_239_384_953,
    ];
    let mut y = x;
    let tmp = x + 5.5;
    let tmp = tmp - (x + 0.5) * tmp.ln();
    let mut ser = 1.000_000_000_190_015;
    for g in G {
        y += 1.0;
        ser += g / y;
    }
    -tmp + (2.506_628_274_631_000_5 * ser / x).ln()
}

/// Continued fraction for the incomplete beta function (modified Lentz).
fn beta_cf(x: f64, a: f64, b: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..300 {
        let m = f64::from(m);
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-12 {
            break;
        }
    }
    h
}

/// Regularised incomplete beta I_x(a, b): the Beta(a, b) CDF at x.
pub fn beta_cdf(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let ln_front = ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln();
    let front = ln_front.exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_cf(x, a, b) / a
    } else {
        1.0 - front * beta_cf(1.0 - x, b, a) / b
    }
}

/// The p-quantile of Beta(a, b), by bisection on the CDF.
pub fn beta_quantile(p: f64, a: f64, b: f64) -> f64 {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..80 {
        let mid = (lo + hi) / 2.0;
        if beta_cdf(mid, a, b) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() < tol
    }

    #[test]
    fn uniform_prior_cdf_is_identity() {
        for x in [0.1, 0.25, 0.5, 0.9] {
            assert!(close(beta_cdf(x, 1.0, 1.0), x, 1e-9));
        }
    }

    #[test]
    fn known_beta_values() {
        // Beta(2, 2): CDF = 3x^2 - 2x^3.
        let x: f64 = 0.3;
        assert!(close(
            beta_cdf(x, 2.0, 2.0),
            3.0 * x * x - 2.0 * x.powi(3),
            1e-9
        ));
        // Median of a symmetric Beta is 0.5.
        assert!(close(beta_quantile(0.5, 7.0, 7.0), 0.5, 1e-9));
        // Beta(1, 3): CDF = 1 - (1 - x)^3, so the 0.875 quantile is 0.5.
        assert!(close(beta_quantile(0.875, 1.0, 3.0), 0.5, 1e-9));
    }

    #[test]
    fn estimate_shrinks_with_more_evidence() {
        let few = estimate(&SkillEvidence::new("Tactics", "clean solves", 3, 4));
        let many = estimate(&SkillEvidence::new("Tactics", "clean solves", 300, 400));
        assert!(!few.enough && many.enough);
        assert!(close(few.mean, 4.0 / 6.0, 1e-12));
        assert!(few.high - few.low > 3.0 * (many.high - many.low));
        assert!(many.low < 0.75 && 0.75 < many.high);
        assert!(few.low < few.mean && few.mean < few.high);
    }

    #[test]
    fn no_trials_is_the_prior() {
        let e = estimate(&SkillEvidence::new("Defence", "x", 0, 0));
        assert!(close(e.mean, 0.5, 1e-12));
        assert!(close(e.low, 0.1, 1e-6) && close(e.high, 0.9, 1e-6));
        assert!(!e.enough);
    }

    #[test]
    fn successes_never_exceed_trials() {
        let e = SkillEvidence::new("x", "y", 9, 5);
        assert_eq!(e.successes, 5);
        let s = estimate(&e);
        assert!(s.mean <= 1.0 && s.high <= 1.0);
    }
}
