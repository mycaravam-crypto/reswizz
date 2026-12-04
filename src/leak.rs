//! Pure, platform-independent sustained private-memory growth analysis.
//! A candidate is evidence of growth, not proof of an allocation leak.

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub seconds: f64,
    pub private_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Evidence {
    pub minutes: f64,
    pub growth_mib: f64,
    pub slope_mib_per_min: f64,
    pub r_squared: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Assessment {
    InsufficientData,
    NoSustainedGrowth(Evidence),
    SuspectedLeak(Evidence),
}

/// Analyze a contiguous observation window of at least five minutes.
/// Missing samples must not be replaced with zero; gaps over 15 seconds
/// invalidate the window. Thresholds are provisional pending calibration.
pub fn assess(samples: &[Sample]) -> Assessment {
    let Some((first, last)) = samples.first().zip(samples.last()) else {
        return Assessment::InsufficientData;
    };
    let span = last.seconds - first.seconds;
    if samples.len() < 3
        || !span.is_finite()
        || span < 300.0
        || samples.windows(2).any(|w| {
            let dt = w[1].seconds - w[0].seconds;
            !dt.is_finite() || dt <= 0.0 || dt > 15.0
        })
    {
        return Assessment::InsufficientData;
    }

    let point = |s: &Sample| {
        (
            (s.seconds - first.seconds) / 60.0,
            (s.private_bytes as f64 - first.private_bytes as f64) / MIB,
        )
    };
    let n = samples.len() as f64;
    let (sum_x, sum_y) = samples
        .iter()
        .map(point)
        .fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
    let (mx, my) = (sum_x / n, sum_y / n);
    let (xx, yy, xy) = samples.iter().map(point).fold(
        (0.0, 0.0, 0.0),
        |(xx, yy, xy), (x, y)| {
            let (dx, dy) = (x - mx, y - my);
            (xx + dx * dx, yy + dy * dy, xy + dx * dy)
        },
    );
    let slope = xy / xx;
    let r_squared = if yy > 0.0 {
        (xy * xy / (xx * yy)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let evidence = Evidence {
        minutes: span / 60.0,
        growth_mib: point(last).1,
        slope_mib_per_min: slope,
        r_squared,
    };

    // Require continued growth in the final third, not just an early burst.
    let tail_start = last.seconds - span / 3.0;
    let tail = samples
        .iter()
        .find(|s| s.seconds >= tail_start)
        .unwrap_or(last);
    let tail_minutes = (last.seconds - tail.seconds) / 60.0;
    let tail_growth = point(last).1 - point(tail).1;
    if slope >= 0.5
        && evidence.growth_mib >= 0.5 * evidence.minutes
        && r_squared >= 0.8
        && tail_minutes > 0.0
        && tail_growth >= 0.25 * tail_minutes
    {
        Assessment::SuspectedLeak(evidence)
    } else {
        Assessment::NoSustainedGrowth(evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(f: impl Fn(u64) -> u64) -> Vec<Sample> {
        (0..=60)
            .map(|i| Sample {
                seconds: i as f64 * 5.0,
                private_bytes: 100 * 1024 * 1024 + f(i),
            })
            .collect()
    }

    #[test]
    fn sustained_growth_is_suspected() {
        let samples = series(|i| i * 128 * 1024);
        let Assessment::SuspectedLeak(e) = assess(&samples) else {
            panic!("expected sustained growth");
        };
        assert!((e.slope_mib_per_min - 1.5).abs() < 1e-9);
    }

    #[test]
    fn stable_burst_and_cycles_are_not_suspected() {
        for samples in [
            series(|_| 0),
            series(|i| i.min(20) * 1024 * 1024),
            series(|i| (i % 10) * 1024 * 1024),
        ] {
            assert!(matches!(
                assess(&samples),
                Assessment::NoSustainedGrowth(_)
            ));
        }
    }

    #[test]
    fn incomplete_or_invalid_history_is_insufficient() {
        let mut samples = series(|i| i * 128 * 1024);
        assert_eq!(assess(&samples[..10]), Assessment::InsufficientData);
        samples.drain(10..14);
        assert_eq!(assess(&samples), Assessment::InsufficientData);
        samples[1].seconds = f64::NAN;
        assert_eq!(assess(&samples), Assessment::InsufficientData);
    }

    #[test]
    fn irregular_sampling_uses_elapsed_time() {
        let samples: Vec<_> = (0..=60)
            .map(|i| {
                let seconds = i * 5 + i % 2;
                Sample {
                    seconds: seconds as f64,
                    private_bytes: seconds * 32 * 1024,
                }
            })
            .collect();
        let Assessment::SuspectedLeak(e) = assess(&samples) else {
            panic!("expected sustained growth");
        };
        assert!((e.slope_mib_per_min - 1.875).abs() < 1e-9);
    }
}
