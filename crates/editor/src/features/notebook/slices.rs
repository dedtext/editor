//! The statistics of the slices of an array along its first axis, for the codemap of the array's table.

use serde_json::Value;
use ui::button::TallyKind;
use ui::table::{Band, BandCard, CellAt, Sample, grouped};

/// The median distances from the median past which a slice's least or greatest value is an outlier.
const FAR: f64 = 12.0;

/// The fewest bands among which one can be an outlier.
const FEWEST: usize = 8;

/// The statistic that the codemap colors each slice by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Statistic {
    #[default]
    Mean,
    Min,
    Max,
    Std,
}

impl Statistic {
    const ALL: [Statistic; 4] = [Statistic::Mean, Statistic::Min, Statistic::Max, Statistic::Std];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Statistic::Mean => "Mean",
            Statistic::Min => "Min",
            Statistic::Max => "Max",
            Statistic::Std => "Std",
        }
    }

    pub(crate) fn next(self) -> Statistic {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }

    fn of(self, numbers: &Numbers) -> f64 {
        match self {
            Statistic::Mean => numbers.mean,
            Statistic::Min => numbers.min,
            Statistic::Max => numbers.max,
            Statistic::Std => numbers.std,
        }
    }
}

/// The statistics of the finite values of a band.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Numbers {
    min: f64,
    mean: f64,
    max: f64,
    std: f64,
}

/// A slice, or as many in a row as [`Part::each`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Measured {
    /// None where the band has no finite value.
    numbers: Option<Numbers>,
    nans: usize,
    infinities: usize,
    /// The first NaN or infinity.
    hole: Option<CellAt>,
    low: CellAt,
    high: CellAt,
}

/// The kernel's reply to a request for the bands from one on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    bands: Vec<Measured>,
    /// The slices in each band.
    each: usize,
    /// The kernel read one in so many places of the second axis.
    step: usize,
    shape: Vec<usize>,
}

impl Part {
    pub(super) fn read(found: &Value) -> Option<Part> {
        let count = |value: &Value| value.as_u64().map(|n| n as usize);
        let cell = |value: &Value| Some((count(&value[0])?, count(&value[1])?));
        let band = |found: &Value| {
            let numbers: Vec<f64> =
                found["numbers"].as_array()?.iter().filter_map(Value::as_f64).collect();
            let numbers = match numbers[..] {
                [min, mean, max, std] => Some(Numbers { min, mean, max, std }),
                _ => None,
            };
            Some(Measured {
                numbers,
                nans: count(&found["nans"])?,
                infinities: count(&found["infinities"])?,
                hole: cell(&found["hole"]),
                low: cell(&found["low"])?,
                high: cell(&found["high"])?,
            })
        };
        Some(Part {
            bands: found["bands"].as_array()?.iter().map(band).collect::<Option<_>>()?,
            each: count(&found["each"]).filter(|&n| n > 0)?,
            step: count(&found["step"]).filter(|&n| n > 0)?,
            shape: found["shape"].as_array()?.iter().map(count).collect::<Option<_>>()?,
        })
    }

    /// Whether it has every band of the array.
    fn whole(&self) -> bool {
        self.bands.len() * self.each >= self.shape[0]
    }
}

/// A slice worth a look.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mark {
    band: usize,
    pub(crate) kind: TallyKind,
    /// The cell that it is marked for.
    pub(crate) at: CellAt,
    words: String,
}

/// The slices of an array in the shape that a codemap draws.
#[derive(Debug, Default)]
pub(crate) struct Slices {
    /// The bands read since the array last changed.
    reading: Option<Part>,
    whole: Option<Part>,
    pub(crate) statistic: Statistic,
    pub(crate) bands: Vec<Band>,
    /// The marks in the order of their cells.
    pub(crate) marks: Vec<Mark>,
}

impl Slices {
    /// Adds `part`, and returns the band to request next.
    ///
    /// The bands of an array that changed stay in sight until every new one is read.
    pub(crate) fn add(&mut self, part: Part) -> Option<usize> {
        let part = match self.reading.take() {
            Some(mut reading) if reading.shape == part.shape && !part.bands.is_empty() => {
                reading.bands.extend(part.bands);
                reading
            }
            // An array of another shape is read again from its start.
            Some(_) => return Some(0),
            None => part,
        };
        if part.whole() {
            self.marks = marks(&part);
            self.whole = Some(part);
            self.shade();
            return None;
        }
        let next = part.bands.len();
        self.reading = Some(part);
        Some(next)
    }

    /// Forgets the bands read so far of an array that changed.
    pub(crate) fn restart(&mut self) {
        self.reading = None;
    }

    /// Drops every band of a value that is no longer such an array.
    pub(crate) fn clear(&mut self) {
        *self = Slices { statistic: self.statistic, ..Slices::default() };
    }

    pub(crate) fn cycle(&mut self) {
        self.statistic = self.statistic.next();
        self.shade();
    }

    /// Shades each band by how far its statistic lies from the median.
    ///
    /// The farthest twentieth of the bands take the whole shade, so that one outlier does not dull the others.
    fn shade(&mut self) {
        let Some(part) = &self.whole else { return };
        let value = |band: &Measured| band.numbers.map(|numbers| self.statistic.of(&numbers));
        let middle = quantile(part.bands.iter().filter_map(value), 0.5);
        let range = quantile(part.bands.iter().filter_map(value).map(|n| (n - middle).abs()), 0.95);
        let rows = part.shape[1..part.shape.len() - 1].iter().product::<usize>() * part.each;
        self.bands = (part.bands.iter().enumerate())
            .map(|(b, band)| {
                let shade =
                    value(band).filter(|_| range > 0.0).map_or(0.0, |n| (n - middle) / range);
                let mark = self.marks.iter().find(|mark| mark.band == b).map(|mark| mark.kind);
                Band { row: b * rows, shade: shade.clamp(-1.0, 1.0) as f32, mark }
            })
            .collect();
    }

    /// Finds the band that has `row`.
    pub(crate) fn band_at(&self, row: usize) -> Option<usize> {
        self.bands.partition_point(|band| band.row <= row).checked_sub(1)
    }

    /// Writes the expression that gives the slices of `band` of the array `name`, such as `Zc[130]`.
    pub(crate) fn expression(&self, name: &str, band: usize) -> String {
        let Some(part) = &self.whole else { return name.to_string() };
        let first = band * part.each;
        match part.each {
            1 => format!("{name}[{first}]"),
            each => format!("{name}[{first}:{}]", (first + each).min(part.shape[0])),
        }
    }

    pub(crate) fn card(&self, name: &str, band: usize) -> Option<BandCard> {
        let part = self.whole.as_ref()?;
        let measured = part.bands.get(band)?;
        let shape: Vec<String> = part.shape[1..].iter().map(|&n| grouped(n)).collect();
        let sampled = match part.step {
            1 => String::new(),
            step => format!(", 1 in {} rows read", grouped(step)),
        };
        let cells = match measured.numbers {
            Some(Numbers { min, mean, max, std }) => [min, mean, max, std].map(brief).to_vec(),
            None => vec!["nan".to_string(); 4],
        };
        let mark = self.marks.iter().find(|mark| mark.band == band);
        Some(BandCard {
            finding: mark.map(|mark| (mark.kind, mark.words.clone())),
            head: self.expression(name, band),
            note: format!("{}{sampled}", shape.join(" × ")),
            sample: Sample {
                columns: ["min", "mean", "max", "std"].map(String::from).to_vec(),
                rows: vec![(String::new(), cells)],
                total: 1,
                constants: crate::filetype::Kind::Python.constants(),
                ..Sample::default()
            },
        })
    }

    /// Describes `mark` for a list of the marks of the array `name`.
    pub(crate) fn describe(&self, name: &str, mark: &Mark) -> String {
        format!("`{}` {}", self.expression(name, mark.band), mark.words)
    }

    /// Steps from `cell` to the next mark, or back to the last one unless `forward`.
    ///
    /// A step past the last mark wraps to the first.
    pub(crate) fn step(&self, cell: CellAt, forward: bool) -> Option<CellAt> {
        let mut cells = self.marks.iter().map(|mark| mark.at);
        match forward {
            true => cells.find(|&at| at > cell).or(self.marks.first().map(|mark| mark.at)),
            false => cells.rfind(|&at| at < cell).or(self.marks.last().map(|mark| mark.at)),
        }
    }
}

/// Marks the bands that have a NaN, an infinity or an outlier.
///
/// A band with both has one mark, for the NaN or infinity.
fn marks(part: &Part) -> Vec<Mark> {
    let numbers =
        |of: fn(&Numbers) -> f64| part.bands.iter().filter_map(move |b| b.numbers.as_ref().map(of));
    let limits = |of: fn(&Numbers) -> f64| {
        let middle = quantile(numbers(of), 0.5);
        let spread = quantile(numbers(of).map(|n| (n - middle).abs()), 0.5);
        (middle - FAR * spread, middle + FAR * spread, spread > 0.0)
    };
    let (lows, highs) = (limits(|n| n.min), limits(|n| n.max));
    let comparable = part.bands.len() >= FEWEST;
    let mark = |(band, measured): (usize, &Measured)| {
        if let Some(at) = measured.hole {
            let counts = [(measured.nans, "NaN"), (measured.infinities, "infinite")];
            let words = counts.into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| {
                let values = if n == 1 { "value" } else { "values" };
                format!("{} {what} {values}", grouped(n))
            });
            let words = words.collect::<Vec<_>>().join(", ");
            return Some(Mark { band, kind: TallyKind::NonFinite, at, words });
        }
        let Numbers { min, max, .. } = measured.numbers.filter(|_| comparable)?;
        let (at, words) = match () {
            () if highs.2 && max > highs.1 => {
                (measured.high, format!("Max {} is far above the other slices", brief(max)))
            }
            () if lows.2 && min < lows.0 => {
                (measured.low, format!("Min {} is far below the other slices", brief(min)))
            }
            () => return None,
        };
        Some(Mark { band, kind: TallyKind::Outliers, at, words })
    };
    part.bands.iter().enumerate().filter_map(mark).collect()
}

/// Sorts `values` and picks the one that `share` of them lie below.
///
/// The quantile of no values is 0.
fn quantile(values: impl Iterator<Item = f64>, share: f64) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let at = (values.len().saturating_sub(1) as f64 * share).round() as usize;
    values.get(at).copied().unwrap_or(0.0)
}

/// Writes `n` to a few digits, such as `18.42` or `1.250e-9`.
fn brief(n: f64) -> String {
    match n.abs() {
        0.0 => "0".to_string(),
        size if !(1e-3..1e7).contains(&size) => format!("{n:.3e}"),
        _ => format!("{:.4}", n).trim_end_matches('0').trim_end_matches('.').to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes `count` slices of 10 rows and 2 columns without an outlier.
    fn part(count: usize) -> Part {
        let band = |b: usize| Measured {
            numbers: Some(Numbers {
                min: -1.0 - (b % 5) as f64 / 10.0,
                mean: b as f64,
                max: 1.0 + (b % 7) as f64 / 10.0,
                std: 1.0,
            }),
            nans: 0,
            infinities: 0,
            hole: None,
            low: (b * 10 + 1, 0),
            high: (b * 10 + 2, 1),
        };
        Part { bands: (0..count).map(band).collect(), each: 1, step: 1, shape: vec![count, 10, 2] }
    }

    fn slices(part: Part) -> Slices {
        let mut slices = Slices::default();
        assert_eq!(slices.add(part), None);
        slices
    }

    #[test]
    fn a_slice_with_a_nan_or_an_outlier_is_marked_at_its_cell() {
        let mut part = part(20);
        (part.bands[4].nans, part.bands[4].infinities) = (3, 1);
        part.bands[4].hole = Some((45, 1));
        part.bands[9].numbers.as_mut().unwrap().max = 80.0;
        let slices = slices(part);
        let marks: Vec<_> = slices.marks.iter().map(|m| (m.band, m.kind, m.at)).collect();
        assert_eq!(marks, [(4, TallyKind::NonFinite, (45, 1)), (9, TallyKind::Outliers, (92, 1))]);
        assert_eq!(slices.step((0, 0), true), Some((45, 1)));
        assert_eq!(slices.step((45, 1), true), Some((92, 1)));
        assert_eq!(slices.step((92, 1), true), Some((45, 1)), "the last wraps to the first");
        assert_eq!(slices.step((45, 1), false), Some((92, 1)));
        let card = slices.card("Zc", 4).unwrap();
        assert_eq!((card.head.as_str(), card.note.as_str()), ("Zc[4]", "10 × 2"));
        assert_eq!(
            card.finding,
            Some((TallyKind::NonFinite, "3 NaN values, 1 infinite value".to_string()))
        );
    }

    #[test]
    fn slices_that_are_alike_or_few_have_no_outliers() {
        assert_eq!(slices(part(20)).marks, []);
        let mut few = part(FEWEST - 1);
        few.bands[2].numbers.as_mut().unwrap().max = 80.0;
        assert_eq!(slices(few).marks, []);
    }

    #[test]
    fn a_band_is_shaded_by_how_far_it_lies_from_the_median() {
        let mut slices = slices(part(21));
        assert_eq!((slices.bands[0].shade, slices.bands[10].shade), (-1.0, 0.0));
        assert_eq!((slices.bands[20].shade, slices.bands[20].row), (1.0, 200));
        assert_eq!((slices.band_at(199), slices.band_at(200)), (Some(19), Some(20)));
        [(); 3].iter().for_each(|()| slices.cycle());
        assert_eq!(slices.statistic, Statistic::Std);
        assert!(slices.bands.iter().all(|band| band.shade == 0.0));
    }

    #[test]
    fn an_array_that_changed_keeps_its_bands_until_the_new_ones_are_read() {
        let mut slices = slices(part(20));
        slices.restart();
        let mut half = part(20);
        half.bands.truncate(12);
        assert_eq!((slices.add(half), slices.bands.len()), (Some(12), 20));
        assert_eq!(slices.add(part(30)), Some(0), "another shape starts again");
    }

    #[test]
    fn a_number_is_written_briefly() {
        let written = [0.0, 18.42, -0.00501, 2.0, 1.25e-9].map(brief);
        assert_eq!(written, ["0", "18.42", "-0.005", "2", "1.250e-9"]);
    }
}
