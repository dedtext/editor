//! Predicts the height of the tide at a station.

use std::f64::consts::TAU;

/// One of the waves that add up to the tide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    /// Meters above the mean sea level.
    pub height: f64,
    /// Hours from one crest to the next.
    pub period: f64,
}

impl Wave {
    const fn new(height: f64, period: f64) -> Self {
        Self { height, period }
    }

    /// Measures the wave at `hour`, in meters.
    fn at(&self, hour: f64) -> f64 {
        let turns = hour / self.period;
        self.height * (TAU * turns).cos()
    }
}

/// The pull of the moon.
pub const M2: Wave = Wave::new(2.05, 12.42);
/// The pull of the sun.
pub const S2: Wave = Wave::new(0.75, 12.0);

/// A harbor with a tide gauge.
pub struct Station {
    pub name: String,
    pub waves: Vec<Wave>,
}

impl Station {
    /// Sums the waves at `hour`, in meters.
    pub fn height(&self, hour: f64) -> f64 {
        self.waves.iter().map(|w| w.at(hour)).sum()
    }

    /// Finds the first high water after `hour`.
    pub fn next_high(&self, hour: f64) -> f64 {
        let mut at = hour + 0.1;
        while self.height(at) < self.height(at - 0.1)
            || self.height(at + 0.1) > self.height(at)
        {
            at += 0.1;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_water_follows_the_moon() {
        let brest = Station { name: "Brest".into(), waves: vec![M2] };
        assert!((brest.next_high(1.0) - 12.4).abs() < 0.2);
    }
}
