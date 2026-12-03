//! Randomized probes and small-sample comparisons. Only aggregate evidence leaves this module.
use serde::Serialize;
use ts_rs::TS;

const MIN_SAMPLES: usize = 8;
const PERMUTATIONS: usize = 511;
const DIMENSIONS: usize = 32;
const ALPHA: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BaselineConclusion {
    DivergenceDetected,
    NoSignificantDivergence,
    InsufficientEvidence,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BaselineStatistics {
    pub conclusion: BaselineConclusion,
    pub alpha: f64,
    pub samples_per_group: u16,
    pub baseline_closed_samples: usize,
    pub candidate_closed_samples: usize,
    pub baseline_correct: usize,
    pub candidate_correct: usize,
    pub baseline_open_samples: usize,
    pub candidate_open_samples: usize,
    pub proportions_p: Option<f64>,
    pub mmd: Option<f64>,
    pub mmd_p: Option<f64>,
    pub permutations: usize,
}

pub(super) struct ProbeRng(u64);

impl ProbeRng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut state = self.0;
        state = (state ^ (state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        state = (state ^ (state >> 27)).wrapping_mul(0x94d049bb133111eb);
        state ^ (state >> 31)
    }

    pub(super) fn marker(&mut self) -> String {
        format!("VX-{:016X}", self.next())
    }
}

type Feature = [f64; DIMENSIONS];

pub(super) fn feature(text: &str) -> Feature {
    let mut out = [0.; DIMENSIONS];
    let symbols: Vec<_> = text
        .chars()
        .take(4096)
        .map(|ch| ch.to_ascii_lowercase() as u32)
        .collect();
    let mut total = 0.;
    for pair in symbols.windows(2) {
        let bucket = (pair[0].wrapping_mul(16_777_619) ^ pair[1]) as usize % DIMENSIONS;
        out[bucket] += 1.;
        total += 1.;
    }
    if total > 0. {
        out.iter_mut().for_each(|part| *part /= total);
    }
    out
}

fn choose(n: usize, k: usize) -> f64 {
    (0..k).fold(1., |value, i| value * (n - i) as f64 / (i + 1) as f64)
}

/// One-sided exact two-proportion comparison, conditioned on pooled correct answers.
fn proportions(candidate: &[bool], baseline: &[bool]) -> f64 {
    let n = candidate.len();
    let m = baseline.len();
    let observed = candidate.iter().filter(|&&item| item).count();
    let successes = observed + baseline.iter().filter(|&&item| item).count();
    let denominator = choose(n + m, successes);
    (successes.saturating_sub(m)..=observed)
        .map(|x| choose(n, x) * choose(m, successes - x) / denominator)
        .sum::<f64>()
        .min(1.)
}

fn kernel(a: &Feature, b: &Feature) -> f64 {
    let distance: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    (-2. * distance).exp()
}

fn kernel_stat(matrix: &[Vec<f64>], groups: &[usize], split: usize) -> f64 {
    let (left, right) = groups.split_at(split);
    let mean = |a: &[usize], b: &[usize]| {
        a.iter()
            .flat_map(|&i| b.iter().map(move |&j| matrix[i][j]))
            .sum::<f64>()
            / (a.len() * b.len()) as f64
    };
    (mean(left, left) + mean(right, right) - 2. * mean(left, right)).max(0.)
}

fn open_comparison(candidate: &[Feature], baseline: &[Feature], rng: &mut ProbeRng) -> (f64, f64) {
    let all: Vec<_> = candidate.iter().chain(baseline).collect();
    let matrix: Vec<Vec<_>> = all
        .iter()
        .map(|a| all.iter().map(|b| kernel(a, b)).collect())
        .collect();
    let mut groups: Vec<_> = (0..all.len()).collect();
    let observed = kernel_stat(&matrix, &groups, candidate.len());
    let mut rank = 1;
    for _ in 0..PERMUTATIONS {
        for index in (1..groups.len()).rev() {
            let other = (rng.next() % (index as u64 + 1)) as usize;
            groups.swap(index, other);
        }
        if kernel_stat(&matrix, &groups, candidate.len()) >= observed - 1e-12 {
            rank += 1;
        }
    }
    (observed, rank as f64 / (PERMUTATIONS + 1) as f64)
}

pub(super) fn compare(
    samples_per_group: u16,
    candidate: &[bool],
    baseline: &[bool],
    candidate_open: &[Feature],
    baseline_open: &[Feature],
    rng: &mut ProbeRng,
) -> BaselineStatistics {
    let proportions_p = (candidate.len() >= MIN_SAMPLES && baseline.len() >= MIN_SAMPLES)
        .then(|| proportions(candidate, baseline));
    let open = (candidate_open.len() >= MIN_SAMPLES && baseline_open.len() >= MIN_SAMPLES)
        .then(|| open_comparison(candidate_open, baseline_open, rng));
    let [mmd, mmd_p] = open
        .map(|(stat, p)| [Some(stat), Some(p)])
        .unwrap_or([None, None]);
    // Two planned tests, Bonferroni correction even if one battery lacks observations.
    let detected = [proportions_p, mmd_p]
        .into_iter()
        .flatten()
        .any(|p| p <= ALPHA / 2.);
    let conclusion = if detected {
        BaselineConclusion::DivergenceDetected
    } else if proportions_p.is_some() && mmd_p.is_some() {
        BaselineConclusion::NoSignificantDivergence
    } else {
        BaselineConclusion::InsufficientEvidence
    };
    BaselineStatistics {
        conclusion,
        alpha: ALPHA,
        samples_per_group,
        baseline_closed_samples: baseline.len(),
        candidate_closed_samples: candidate.len(),
        baseline_correct: baseline.iter().filter(|&&pass| pass).count(),
        candidate_correct: candidate.iter().filter(|&&pass| pass).count(),
        baseline_open_samples: baseline_open.len(),
        candidate_open_samples: candidate_open.len(),
        proportions_p,
        mmd,
        mmd_p,
        permutations: if open.is_some() { PERMUTATIONS } else { 0 },
    }
}
