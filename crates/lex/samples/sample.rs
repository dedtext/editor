//! A small inventory of shelves and parcels.
//!
//! The records are lines such as `parcel 12 weight=3.5kg tags=fragile,blue`.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Display, Write as _};
use std::ops::Range;

/* A block comment, with /* one nested inside it */ that still
   continues until the outer close. */

pub const MAX_SHELVES: usize = 1_024;
pub const DEFAULT_WEIGHT: f64 = 0.25;
const MASK: u32 = 0xFF_00_FF_00;
const FLAGS: u8 = 0b1010_0101;
const MODE: u16 = 0o755;
const EPSILON: f32 = 1.5e-6f32;
const LIMIT: i64 = -9_223_372;
static GREETING: &str = "inventory ready";

const HELP: &str = r#"usage: shelf [options] <file>
  --report   print a "summary" of every shelf
  --strict   reject unknown tags
"#;

const BANNER: &str = "a string that runs \
    over two lines with an \"escaped\" quote";

const TEMPLATE: &str = r##"
<shelf id="{id}">
  "# is not the end here
</shelf>
"##;

/// An error from reading a record.
#[derive(Debug, Clone, PartialEq)]
pub enum ParseError {
    /// The line is empty or only blank.
    Empty,
    /// A field has no `=` between its key and value.
    Field { line: usize, column: usize },
    /// A number could not be read.
    Number(String),
    Unknown(char),
}

impl Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => write!(f, "empty line"),
            ParseError::Field { line, column } => write!(f, "{line}:{column}: missing '='"),
            ParseError::Number(text) => write!(f, "not a number: {text:?}"),
            ParseError::Unknown(c) => write!(f, "unknown char {c:?}"),
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParcelId(pub u32);

#[derive(Debug, Clone, Default)]
pub struct Parcel {
    pub id: ParcelId,
    pub weight: f64,
    pub tags: Vec<String>,
    pub fragile: bool,
}

impl Default for ParcelId {
    fn default() -> Self {
        Self(0)
    }
}

/// A shelf of parcels in the order that they arrived.
pub struct Shelf<'a> {
    name: &'a str,
    capacity: f64,
    parcels: Vec<Parcel>,
}

pub trait Weighed {
    fn weight(&self) -> f64;

    fn heavier_than(&self, other: &dyn Weighed) -> bool {
        self.weight() > other.weight() + f64::EPSILON
    }
}

impl Weighed for Parcel {
    fn weight(&self) -> f64 {
        self.weight
    }
}

impl<'a> Weighed for Shelf<'a> {
    fn weight(&self) -> f64 {
        self.parcels.iter().map(Weighed::weight).sum()
    }
}

impl<'a> Shelf<'a> {
    pub fn new(name: &'a str, capacity: f64) -> Self {
        Shelf { name, capacity, parcels: Vec::with_capacity(16) }
    }

    /// Puts a parcel on the shelf, and gives the parcel back where the shelf has no room.
    pub fn put(&mut self, parcel: Parcel) -> Result<(), Parcel> {
        if self.weight() + parcel.weight > self.capacity {
            return Err(parcel);
        }
        self.parcels.push(parcel);
        Ok(())
    }

    pub fn take(&mut self, id: ParcelId) -> Option<Parcel> {
        let at = self.parcels.iter().position(|p| p.id == id)?;
        Some(self.parcels.remove(at))
    }

    pub fn fragile(&self) -> impl Iterator<Item = &Parcel> + '_ {
        self.parcels.iter().filter(|p| p.fragile || p.tags.iter().any(|t| t == "fragile"))
    }

    pub fn window(&self, range: Range<usize>) -> &[Parcel] {
        let end = range.end.min(self.parcels.len());
        &self.parcels[range.start.min(end)..end]
    }
}

pub mod parse {
    use super::{Parcel, ParcelId, ParseError};

    /// Reads a number with an optional unit, so `3.5kg` and `250g` are both kilograms.
    pub fn weight(text: &str) -> Result<f64, ParseError> {
        let (digits, scale) = match text.strip_suffix("kg") {
            Some(digits) => (digits, 1.0),
            None => match text.strip_suffix('g') {
                Some(digits) => (digits, 1e-3),
                None => (text, 1.),
            },
        };
        digits.parse::<f64>().map(|n| n * scale).map_err(|_| ParseError::Number(text.to_owned()))
    }

    pub fn parcel(line: &str, row: usize) -> Result<Parcel, ParseError> {
        let mut words = line.split_whitespace();
        if words.next() != Some("parcel") {
            return Err(ParseError::Empty);
        }
        let id = words.next().ok_or(ParseError::Empty)?;
        let id = id.parse::<u32>().map_err(|_| ParseError::Number(id.into()))?;
        let mut parcel = Parcel { id: ParcelId(id), ..Parcel::default() };
        for (column, word) in words.enumerate() {
            let Some((key, value)) = word.split_once('=') else {
                return Err(ParseError::Field { line: row, column });
            };
            match key {
                "weight" => parcel.weight = weight(value)?,
                "tags" => parcel.tags = value.split(',').map(str::to_string).collect(),
                "fragile" => parcel.fragile = value == "true",
                _ => {}
            }
        }
        Ok(parcel)
    }

    pub fn escape(c: char) -> &'static str {
        match c {
            '\n' => "\\n",
            '\t' => "\\t",
            '\'' => "\\'",
            '"' => "\\\"",
            '\\' => "\\\\",
            '\0' => "\\0",
            '\u{1F4E6}' => "parcel",
            _ => "",
        }
    }

    pub fn is_separator(b: u8) -> bool {
        matches!(b, b',' | b';' | b'\t' | b' ')
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_weight_in_grams_is_read_as_kilograms() {
            assert_eq!(weight("250g"), Ok(0.25));
            assert_eq!(weight("3.5kg"), Ok(3.5));
            assert!(weight("heavy").is_err());
        }

        #[test]
        fn a_record_reads_its_fields() {
            let parcel = parcel("parcel 12 weight=2kg tags=red,blue", 1).unwrap();
            assert_eq!(parcel.id.0, 12);
            assert_eq!(parcel.tags, ["red", "blue"]);
        }
    }
}

/// Totals the weight on every shelf by its first tag.
pub fn by_tag<'s, I>(shelves: I) -> BTreeMap<String, f64>
where
    I: IntoIterator<Item = &'s Shelf<'s>>,
{
    let mut totals = BTreeMap::new();
    for shelf in shelves {
        for parcel in &shelf.parcels {
            let tag = parcel.tags.first().cloned().unwrap_or_else(|| String::from("untagged"));
            *totals.entry(tag).or_insert(0.0) += parcel.weight;
        }
    }
    totals
}

pub fn report(shelves: &[Shelf<'_>]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{:<12} {:>8} {:>6}", "shelf", "weight", "count");
    'shelves: for shelf in shelves {
        if shelf.parcels.is_empty() {
            continue 'shelves;
        }
        let load = shelf.weight() / shelf.capacity * 100.0;
        let _ = writeln!(out, "{:<12} {:>8.2} {:>6} ({load:.0}%)", shelf.name, shelf.weight(), shelf.parcels.len());
    }
    out
}

/// A counter keyed by any hashable value, counting with saturation.
#[derive(Debug, Default)]
pub struct Counter<K: std::hash::Hash + Eq> {
    counts: HashMap<K, u64>,
}

impl<K: std::hash::Hash + Eq + Clone> Counter<K> {
    pub fn add(&mut self, key: &K) -> u64 {
        let count = self.counts.entry(key.clone()).or_default();
        *count = count.saturating_add(1);
        *count
    }

    pub fn top(&self) -> Option<(&K, u64)> {
        self.counts.iter().map(|(k, v)| (k, *v)).max_by_key(|&(_, v)| v)
    }
}

macro_rules! shelf {
    ($name:expr, $capacity:expr $(, $parcel:expr)* $(,)?) => {{
        let mut shelf = Shelf::new($name, $capacity);
        $( let _ = shelf.put($parcel); )*
        shelf
    }};
}

async fn restock(shelf: &mut Shelf<'_>, incoming: Vec<Parcel>) -> usize {
    let mut placed = 0usize;
    for parcel in incoming {
        if shelf.put(parcel).is_ok() {
            placed += 1;
        }
    }
    placed
}

unsafe fn raw_weight(ptr: *const f64) -> f64 {
    // The caller promises that `ptr` points to a live, aligned weight.
    unsafe { *ptr }
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut sum: u32 = 0x811C_9DC5;
    for &b in bytes {
        sum ^= u32::from(b);
        sum = sum.wrapping_mul(16_777_619);
    }
    sum >> 4 & MASK
}

fn main() {
    let names = ["north", "south", "east"];
    let mut shelves: Vec<Shelf<'_>> = names.iter().map(|n| Shelf::new(n, 40.0)).collect();
    let records = b"parcel 1 weight=2kg\nparcel 2 weight=750g tags=fragile";
    let text = String::from_utf8_lossy(records);
    for (row, line) in text.lines().enumerate() {
        match parse::parcel(line, row + 1) {
            Ok(parcel) => {
                let at = parcel.id.0 as usize % shelves.len();
                if let Err(back) = shelves[at].put(parcel) {
                    eprintln!("no room for {:?}", back.id);
                }
            }
            Err(error) => eprintln!("line {}: {error}", row + 1),
        }
    }
    let small = shelf!("spare", 5.0, Parcel { id: ParcelId(99), weight: 1.25, ..Default::default() });
    let mut counter = Counter::default();
    for c in "a parcel, a shelf".chars().filter(|c| c.is_alphabetic()) {
        counter.add(&c);
    }
    let first = 1..3;
    let span = &shelves[0].window(0..=1usize.min(2) as usize + 0);
    let pair = (1.5, 'x');
    let tuple_field = pair.0 + 0.5;
    let label = c"label";
    let bytes = br"raw \bytes";
    let r#type = "a raw identifier";
    debug_assert!(MAX_SHELVES != 0, "{}", GREETING);
    println!("{}", report(&shelves));
    println!("{:?} {:?} {first:?} {} {tuple_field} {label:?} {bytes:?} {}", by_tag(&shelves), counter.top(), span.len(), r#type);
    println!("{} {} {}", small.weight(), HELP.len() + TEMPLATE.len() + BANNER.len(), checksum(b"\x00\x7f\xff"));
}
