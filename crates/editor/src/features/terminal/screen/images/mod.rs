//! The images that the kitty graphics protocol and Sixel show in a terminal.
//!
//! A placement is pinned to its top left cell, so the image scrolls, reflows and leaves the scrollback with the text.
//! The image stops showing once that cell is erased.
//!
//! The screen keeps at most a limit of bytes of pixels, and drops the oldest image to make room, preferring one that
//! no placement shows.
//!
//! A PNG, and a Sixel image that gives its size, is decoded off the frame. Its size is read at once, so the cursor moves
//! past the image before its pixels arrive.

mod kitty;
pub(crate) mod marks;
mod sixel;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read as _;

use base64::Engine as _;

use super::grid::{Anchor, Grid, Point};
use kitty::Keys;
pub(crate) use marks::PLACEHOLDER;
pub(crate) use sixel::Pixels;

/// The most runs of placeholder cells that a screen keeps, dropping the oldest first.
const RUNS: usize = 8192;

/// The fewest placements at which the screen forgets those whose cells are gone.
const PRUNE: usize = 64;

/// The most columns or rows of cells that a placement takes.
const MOST_CELLS: u32 = 4096;

/// The size of a cell in pixels where the screen does not know it yet.
const CELL: (u32, u32) = (8, 16);

/// The decoded pixels of one image.
pub(crate) struct Picture {
    /// Tells the picture apart from every other picture of the screen, so that its texture can be kept.
    pub(crate) key: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The pixels as rows of RGBA.
    ///
    /// The rows are empty until the pixels are decoded.
    pub(crate) rgba: Vec<u8>,
    /// The bytes that the pixels take.
    ///
    /// The count reserves room for pixels that are decoded off the frame.
    bytes: usize,
    number: u32,
}

impl Picture {
    fn decoded(&self) -> bool {
        !self.rgba.is_empty()
    }
}

/// The data of an image that is decoded off the frame.
pub(crate) enum Encoded {
    Png(Vec<u8>),
    /// The string of a Sixel image after the `P`.
    Sixel(Vec<u8>),
}

impl Encoded {
    /// Decodes the pixels.
    ///
    /// It is none where the pixels would take more than `limit` bytes.
    pub(crate) fn decode(self, limit: usize) -> Option<Pixels> {
        match self {
            Encoded::Png(data) => png(data, limit).ok(),
            Encoded::Sixel(string) => sixel::decode(&string, limit),
        }
    }
}

/// The pixels that a command sent.
enum Received {
    Pixels(Pixels),
    Encoded { width: u32, height: u32, encoded: Encoded },
}

/// The size that an image takes in its placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    /// The image shows at its own size in pixels.
    Pixels,
    /// The image fits in this many columns and rows at the largest scale that keeps its shape.
    Cells(f32, f32),
}

struct Placement {
    image: u32,
    id: u32,
    /// The top left cell, or none for a virtual placement that only gives the size of Unicode placeholders.
    top: Option<Anchor>,
    /// The columns and rows that the placement covers.
    cells: (u32, u32),
    /// The part of the image that shows, as its left, top, width and height in pixels.
    source: [u32; 4],
    offset: (u32, u32),
    fit: Fit,
    z: i32,
    /// Whether the image is the content of its cells.
    in_cells: bool,
}

/// A placement as it shows now.
pub(crate) struct Placed<'a> {
    pub(crate) picture: &'a Picture,
    pub(crate) top: Point,
    /// The columns and rows that the placement covers.
    pub(crate) cells: (u32, u32),
    pub(crate) source: [u32; 4],
    pub(crate) offset: (u32, u32),
    pub(crate) fit: Fit,
    pub(crate) z: i32,
    /// Whether the image is the content of its cells.
    ///
    /// Each cell shows its part of the image only while its character is [`PLACEHOLDER`].
    pub(crate) in_cells: bool,
}

/// A cell of a Unicode placeholder as it shows now.
pub(crate) struct Tile<'a> {
    pub(crate) picture: &'a Picture,
    pub(crate) point: Point,
    /// The cell's row and column within the placement.
    pub(crate) at: (u32, u32),
    /// The columns and rows of the virtual placement.
    pub(crate) cells: (u32, u32),
    pub(crate) source: [u32; 4],
}

/// The data of a chunked transmission so far.
struct Loading {
    keys: Keys,
    data: Vec<u8>,
}

/// A placeholder cell that may still take its marks.
struct Pending {
    anchor: Anchor,
    /// The cell by column and row of the screen.
    at: (usize, usize),
    marks: [Option<u32>; 3],
    count: usize,
}

/// The marks of the first cell of a run of placeholder cells.
struct Run {
    anchor: Anchor,
    marks: [Option<u32>; 3],
}

/// The last placeholder cell.
///
/// The next cell takes the values of this cell where the cell has no run.
struct Last {
    at: (usize, usize),
    values: (u32, u32, u32),
}

/// The points of the anchors of placements and runs.
///
/// The points stay right until the grid or the images change.
#[derive(Default)]
struct Located {
    stamp: Option<(u64, u64)>,
    /// The top left cell of each placement, in the order of the placements.
    tops: Vec<Option<Point>>,
    runs: HashMap<Point, [Option<u32>; 3]>,
}

pub(crate) struct Images {
    pictures: BTreeMap<u32, Picture>,
    placements: Vec<Placement>,
    runs: VecDeque<Run>,
    loading: Option<Loading>,
    pending: Option<Pending>,
    last: Option<Last>,
    /// The bytes of the pixels of every picture.
    bytes: usize,
    /// The images that wait to be decoded off the frame.
    undecoded: Vec<(u64, Encoded)>,
    limit: usize,
    next_id: u32,
    next_key: u64,
    /// Counts the changes to the placements and the runs.
    version: u64,
    /// The count of placements at which the screen next forgets those whose cells are gone.
    prune_at: usize,
    /// Resolving an anchor reads every line of the scrollback, so each frame reuses these points until a change.
    located: RefCell<Located>,
}

impl Images {
    pub(crate) fn new(limit: usize) -> Images {
        Images {
            pictures: BTreeMap::new(),
            placements: Vec::new(),
            runs: VecDeque::new(),
            loading: None,
            pending: None,
            last: None,
            bytes: 0,
            undecoded: Vec::new(),
            limit,
            next_id: 1 << 31,
            next_key: 0,
            version: 0,
            prune_at: PRUNE,
            located: RefCell::new(Located::default()),
        }
    }

    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// Forgets every image.
    pub(crate) fn clear(&mut self) {
        *self = Images::new(self.limit);
    }

    pub(crate) fn picture(&self, key: u64) -> Option<&Picture> {
        self.pictures.values().find(|picture| picture.key == key)
    }

    /// Takes the images to decode off the frame.
    pub(crate) fn take_undecoded(&mut self) -> Vec<(u64, Encoded)> {
        std::mem::take(&mut self.undecoded)
    }

    /// Fills the picture of `key` with the pixels decoded off the frame.
    ///
    /// The picture is forgotten where its pixels did not decode.
    pub(crate) fn deliver(&mut self, key: u64, pixels: Option<Pixels>) {
        let Some((&id, picture)) = self.pictures.iter_mut().find(|(_, picture)| picture.key == key)
        else {
            return;
        };
        let Some(pixels) = pixels else {
            self.remove(id);
            return;
        };
        self.bytes = self.bytes - picture.bytes + pixels.rgba.len();
        picture.bytes = pixels.rgba.len();
        (picture.width, picture.height, picture.rgba) = (pixels.width, pixels.height, pixels.rgba);
        self.version += 1;
    }

    /// Carries out a command of the kitty graphics protocol, and gives the reply to the app.
    pub(crate) fn graphics(
        &mut self,
        grid: &mut Grid,
        cell: (u16, u16),
        string: &[u8],
    ) -> Option<String> {
        let (control, payload) = match string.iter().position(|&byte| byte == b';') {
            Some(at) => (&string[..at], &string[at + 1..]),
            None => (string, &[][..]),
        };
        self.version += 1;
        let keys = match Keys::parse(control) {
            Ok(keys) => keys,
            Err(why) => {
                // The id is read alone, so that the error reaches the app that asked.
                let id = (String::from_utf8_lossy(control).split(','))
                    .find_map(|pair| pair.strip_prefix("i=")?.parse().ok())
                    .unwrap_or(0);
                let keys = Keys { id, ..Keys::default() };
                return reply(&keys, id, Err(format!("EINVAL:{why}")));
            }
        };
        let data = match decode(payload) {
            Ok(data) => data,
            Err(why) => return reply(&keys, keys.id, Err(why)),
        };
        // A command other than the next chunk ends a chunked transmission without its image.
        if let Some(mut loading) = self.loading.take()
            && keys.continues()
        {
            loading.data.extend(data);
            if keys.more {
                return self.load(loading);
            }
            if keys.pairs.iter().any(|(key, _)| *key == b'q') {
                loading.keys.quiet = keys.quiet;
            }
            return self.transmit(grid, cell, loading.keys, loading.data);
        }
        if keys.id != 0 && keys.number != 0 {
            return reply(&keys, keys.id, Err("EINVAL:both i and I are given".into()));
        }
        match keys.action {
            b'q' => self.query(&keys, data),
            b't' | b'T' if keys.more => self.load(Loading { keys, data }),
            b't' | b'T' => self.transmit(grid, cell, keys, data),
            b'p' => {
                let id = self.find(&keys);
                let placed = id.ok_or_else(|| "ENOENT:no such image".to_string());
                let placed = placed.and_then(|id| self.place(grid, cell, &keys, id).map(|()| id));
                reply(&keys, placed.as_ref().map_or(keys.id, |&id| id), placed.map(|_| ()))
            }
            b'd' => {
                self.delete(grid, &keys);
                None
            }
            _ => reply(&keys, keys.id, Err("EINVAL:the action is not supported".into())),
        }
    }

    /// Decodes a Sixel image and shows it at the cursor.
    ///
    /// The image fills its cells with [`PLACEHOLDER`], so that anything written over a cell erases that part of the
    /// image. The cursor ends on the line under the image, at the column where the image starts.
    pub(crate) fn sixel(&mut self, grid: &mut Grid, cell: (u16, u16), string: &[u8]) {
        self.version += 1;
        // An image that gives its size waits to be decoded, and any other is decoded now to learn its size.
        let received = match sixel::size(string) {
            Some((width, height)) => {
                let encoded = Encoded::Sixel(string.to_vec());
                Received::Encoded { width, height, encoded }
            }
            None => match sixel::decode(string, self.limit) {
                Some(pixels) => Received::Pixels(pixels),
                None => return,
            },
        };
        let id = self.fresh_id();
        let Ok((width, height)) = self.store(id, 0, received) else { return };
        let cell = cell_size(cell);
        let cells = (width.div_ceil(cell.0), height.div_ceil(cell.1));
        self.interrupt();
        grid.flush();
        let (col, _) = grid.cursor_at();
        let top = grid.anchor_at_col(col);
        let filled = cells.0.min(grid.size().0.saturating_sub(col) as u32);
        for row in 0..cells.1 {
            if row > 0 {
                grid.linefeed();
            }
            grid.goto_col(col);
            (0..filled).for_each(|_| grid.print(PLACEHOLDER));
            grid.flush();
        }
        grid.linefeed();
        grid.goto_col(col);
        self.prune(grid);
        self.placements.push(Placement {
            image: id,
            id: 0,
            top: Some(top),
            cells,
            source: [0, 0, width, height],
            offset: (0, 0),
            fit: Fit::Pixels,
            z: 0,
            in_cells: true,
        });
    }

    /// Lists the placements that show, lowest first.
    pub(crate) fn placed(&self, grid: &Grid) -> Vec<Placed<'_>> {
        let located = self.locate(grid);
        let mut placed: Vec<(u32, Placed)> = (self.placements.iter().zip(&located.tops))
            .filter_map(|(placement, &top)| {
                let picture = self.pictures.get(&placement.image).filter(|p| p.decoded())?;
                let placed = Placed {
                    picture,
                    top: top?,
                    cells: placement.cells,
                    source: placement.source,
                    offset: placement.offset,
                    fit: placement.fit,
                    z: placement.z,
                    in_cells: placement.in_cells,
                };
                Some((placement.image, placed))
            })
            .collect();
        placed.sort_by_key(|(image, placed)| (placed.z, *image));
        placed.into_iter().map(|(_, placed)| placed).collect()
    }

    /// Lists the cells of Unicode placeholders on the lines from `from` to `to` whose images the screen has.
    pub(crate) fn tiles(&self, grid: &Grid, from: usize, to: usize) -> Vec<Tile<'_>> {
        let cells = grid.placeholders(from, to);
        if cells.is_empty() {
            return Vec::new();
        }
        let located = self.locate(grid);
        let marked = &located.runs;
        let mut tiles = Vec::new();
        let mut left: Option<(Point, u32, (u32, u32, u32))> = None;
        for (point, color) in cells {
            let marks = marked.get(&point).copied().unwrap_or([None; 3]);
            let left_values = left
                .filter(|(at, was, _)| {
                    at.line == point.line && at.col + 1 == point.col && *was == color
                })
                .map(|(_, _, values)| values);
            let values = resolve(marks, left_values);
            left = Some((point, color, values));
            let id = (values.2 << 24) | color;
            let Some(picture) = self.pictures.get(&id).filter(|p| p.decoded()) else { continue };
            let placement = self.placements.iter().find(|p| p.image == id && p.top.is_none());
            let Some(placement) = placement else { continue };
            tiles.push(Tile {
                picture,
                point,
                at: (values.0, values.1),
                cells: placement.cells,
                source: placement.source,
            });
        }
        tiles
    }

    /// Whether `c` is a mark of the placeholder cell just printed.
    ///
    /// The cell keeps the mark.
    pub(crate) fn mark(&mut self, c: char) -> bool {
        let Some(pending) = self.pending.as_mut().filter(|pending| pending.count < 3) else {
            return false;
        };
        let Some(number) = marks::number(c) else { return false };
        pending.marks[pending.count] = Some(u32::from(number));
        pending.count += 1;
        true
    }

    /// Starts a placeholder cell at the cursor.
    ///
    /// The call comes before the grid prints the cell.
    pub(crate) fn placeholder(&mut self, grid: &mut Grid) {
        self.settle();
        let anchor = grid.anchor_at_cursor();
        let at = grid.cursor_at();
        self.pending = Some(Pending { anchor, at, marks: [None; 3], count: 0 });
    }

    /// Ends a run of placeholder cells.
    ///
    /// Anything but a placeholder or a mark ends the run.
    pub(crate) fn interrupt(&mut self) {
        if self.pending.is_none() && self.last.is_none() {
            return;
        }
        self.settle();
        self.last = None;
    }

    /// Keeps the marks of the pending placeholder cell where the cell to its left does not give the same values.
    fn settle(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let left_values = (self.last.as_ref())
            .filter(|last| last.at.1 == pending.at.1 && last.at.0 + 1 == pending.at.0)
            .map(|last| last.values);
        let values = resolve(pending.marks, left_values);
        let inherited = left_values.map(|(row, col, high)| (row, col + 1, high));
        if pending.count > 0 && inherited != Some(values) {
            self.version += 1;
            if self.runs.len() == RUNS {
                self.runs.pop_front();
            }
            self.runs.push_back(Run { anchor: pending.anchor, marks: pending.marks });
        }
        self.last = Some(Last { at: pending.at, values });
    }

    fn load(&mut self, loading: Loading) -> Option<String> {
        if loading.data.len() > self.limit {
            return reply(
                &loading.keys,
                loading.keys.id,
                Err("EFBIG:the image is too large".into()),
            );
        }
        self.loading = Some(loading);
        None
    }

    fn query(&mut self, keys: &Keys, data: Vec<u8>) -> Option<String> {
        if let Some(found) = keys.supported() {
            let fields: Vec<String> =
                std::iter::once(format!("i={}", keys.id)).chain(found).collect();
            return (keys.quiet == 0).then(|| format!("\x1b_G{};OK\x1b\\", fields.join(",")));
        }
        if keys.feature.is_some() {
            return reply(keys, keys.id, Ok(()));
        }
        let received = received(keys, data, self.limit);
        reply(keys, keys.id, received.map(|_| ()))
    }

    fn transmit(
        &mut self,
        grid: &mut Grid,
        cell: (u16, u16),
        keys: Keys,
        data: Vec<u8>,
    ) -> Option<String> {
        let received = match received(&keys, data, self.limit) {
            Ok(received) => received,
            Err(why) => return reply(&keys, keys.id, Err(why)),
        };
        let id = if keys.id != 0 { keys.id } else { self.fresh_id() };
        if let Err(why) = self.store(id, keys.number, received) {
            return reply(&keys, keys.id, Err(why));
        }
        let placed = match keys.action {
            b'T' => self.place(grid, cell, &keys, id),
            _ => Ok(()),
        };
        let reply_id = if keys.number != 0 { id } else { keys.id };
        reply(&keys, reply_id, placed)
    }

    /// Finds the image that `keys` names by id or by number.
    fn find(&self, keys: &Keys) -> Option<u32> {
        if keys.number != 0 {
            let numbered =
                self.pictures.iter().filter(|(_, picture)| picture.number == keys.number);
            return numbered.max_by_key(|(_, picture)| picture.key).map(|(&id, _)| id);
        }
        self.pictures.contains_key(&keys.id).then_some(keys.id)
    }

    fn fresh_id(&mut self) -> u32 {
        while self.pictures.contains_key(&self.next_id) || self.next_id == 0 {
            self.next_id = self.next_id.wrapping_add(1);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    /// Keeps the image `id` in place of any image that had the id, and gives its width and height.
    ///
    /// An image still encoded waits to be decoded, and its size is kept for its pixels.
    fn store(&mut self, id: u32, number: u32, received: Received) -> Result<(u32, u32), String> {
        let (width, height, rgba, encoded) = match received {
            Received::Pixels(pixels) => (pixels.width, pixels.height, pixels.rgba, None),
            Received::Encoded { width, height, encoded } => {
                (width, height, Vec::new(), Some(encoded))
            }
        };
        let size = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if size > self.limit {
            return Err("EFBIG:the image is too large".into());
        }
        self.remove(id);
        self.shed((self.bytes + size).saturating_sub(self.limit));
        self.next_key += 1;
        if let Some(encoded) = encoded {
            self.undecoded.push((self.next_key, encoded));
        }
        let picture = Picture { key: self.next_key, width, height, rgba, bytes: size, number };
        self.bytes += size;
        self.pictures.insert(id, picture);
        Ok((width, height))
    }

    /// Resolves the anchors of the placements and the runs, or reuses the points of the last call.
    fn locate(&self, grid: &Grid) -> std::cell::Ref<'_, Located> {
        let stamp = Some((grid.changes(), self.version));
        if self.located.borrow().stamp != stamp {
            let tops = (self.placements.iter())
                .map(|placement| grid.resolve(placement.top.as_ref()?))
                .collect();
            let runs = (self.runs.iter())
                .filter_map(|run| Some((grid.resolve(&run.anchor)?, run.marks)))
                .collect();
            *self.located.borrow_mut() = Located { stamp, tops, runs };
        }
        self.located.borrow()
    }

    /// Forgets the placements whose cells are erased or gone from the scrollback.
    ///
    /// Each anchor costs a read of the scrollback, so a prune waits until the count of placements doubles. The cost of
    /// a placement then stays constant.
    fn prune(&mut self, grid: &Grid) {
        if self.placements.len() < self.prune_at {
            return;
        }
        (self.placements)
            .retain(|placement| placement.top.as_ref().is_none_or(|top| grid.alive(top)));
        self.prune_at = (self.placements.len() * 2).max(PRUNE);
    }

    /// Counts the bytes of the pixels of every picture.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets the oldest pictures until `bytes` are freed, taking those without a placement first.
    ///
    /// Returns the bytes that it freed.
    pub(crate) fn shed(&mut self, bytes: usize) -> usize {
        let before = self.bytes;
        while before - self.bytes < bytes {
            let placed_ids: std::collections::HashSet<u32> =
                self.placements.iter().map(|placement| placement.image).collect();
            let oldest = |unshown: bool| {
                (self.pictures.iter())
                    .filter(|(id, _)| !unshown || !placed_ids.contains(id))
                    .min_by_key(|(_, picture)| picture.key)
                    .map(|(&id, _)| id)
            };
            let Some(victim) = oldest(true).or_else(|| oldest(false)) else { break };
            self.remove(victim);
            self.version += 1;
        }
        before - self.bytes
    }

    /// Forgets the image `id` and its placements.
    fn remove(&mut self, id: u32) {
        if let Some(picture) = self.pictures.remove(&id) {
            self.bytes -= picture.bytes;
            self.undecoded.retain(|(key, _)| *key != picture.key);
        }
        self.placements.retain(|placement| placement.image != id);
    }

    /// Shows the image `id` at the cursor as `keys` asks.
    fn place(
        &mut self,
        grid: &mut Grid,
        cell: (u16, u16),
        keys: &Keys,
        id: u32,
    ) -> Result<(), String> {
        if keys.relative {
            return Err("EINVAL:relative placements are not supported".into());
        }
        let picture = self.pictures.get(&id).ok_or("ENOENT:no such image")?;
        let (x, y) = (keys.x.min(picture.width), keys.y.min(picture.height));
        let w = if keys.w == 0 { picture.width - x } else { keys.w.min(picture.width - x) };
        let h = if keys.h == 0 { picture.height - y } else { keys.h.min(picture.height - y) };
        if w == 0 || h == 0 {
            return Err("EINVAL:the part of the image to show is empty".into());
        }
        let cell = cell_size(cell);
        let (fit, cells) = match (keys.cols, keys.rows) {
            (0, 0) => {
                let cells = (
                    keys.offset.0.saturating_add(w).div_ceil(cell.0),
                    keys.offset.1.saturating_add(h).div_ceil(cell.1),
                );
                (Fit::Pixels, cells)
            }
            (cols, 0) => {
                let rows = cols as f32 * cell.0 as f32 * h as f32 / w as f32 / cell.1 as f32;
                (Fit::Cells(cols as f32, rows), (cols, (rows.ceil() as u32).max(1)))
            }
            (0, rows) => {
                let cols = rows as f32 * cell.1 as f32 * w as f32 / h as f32 / cell.0 as f32;
                (Fit::Cells(cols, rows as f32), ((cols.ceil() as u32).max(1), rows))
            }
            (cols, rows) => (Fit::Cells(cols as f32, rows as f32), (cols, rows)),
        };
        let cells = (cells.0.min(MOST_CELLS), cells.1.min(MOST_CELLS));
        let top = (!keys.virtual_).then(|| {
            grid.flush();
            let (col, _) = grid.cursor_at();
            let (screen_cols, _) = grid.size();
            let col = col.min(screen_cols.saturating_sub(1));
            let top = grid.anchor_at_col(col);
            if !keys.still {
                for _ in 1..cells.1 {
                    grid.linefeed();
                }
                grid.goto_col(col + cells.0 as usize);
            }
            top
        });
        if keys.placement != 0 {
            self.placements.retain(|p| !(p.image == id && p.id == keys.placement));
        }
        self.prune(grid);
        self.placements.push(Placement {
            image: id,
            id: keys.placement,
            top,
            cells,
            source: [x, y, w, h],
            offset: (keys.offset.0.min(cell.0 - 1), keys.offset.1.min(cell.1 - 1)),
            fit,
            z: keys.z,
            in_cells: false,
        });
        Ok(())
    }

    /// Deletes the placements that `keys` picks, and with an uppercase letter the images that no placement shows then.
    fn delete(&mut self, grid: &Grid, keys: &Keys) {
        self.loading = None;
        let free = keys.delete.is_ascii_uppercase();
        let history = grid.history();
        let (_, screen_rows) = grid.size();
        let (cursor_col, cursor_row) = grid.cursor_at();
        // The lines and the columns that each placement covers.
        let spans: Vec<Option<(std::ops::Range<usize>, std::ops::Range<usize>)>> =
            (self.placements.iter())
                .map(|placement| {
                    let top = grid.resolve(placement.top.as_ref()?)?;
                    let (cols, rows) = (placement.cells.0 as usize, placement.cells.1 as usize);
                    Some((top.line..top.line + rows, top.col..top.col + cols))
                })
                .collect();
        let covers = |span: &Option<(std::ops::Range<usize>, std::ops::Range<usize>)>,
                      col: usize,
                      row: usize| {
            span.as_ref().is_some_and(|(lines, cols)| {
                lines.contains(&(history + row)) && cols.contains(&col)
            })
        };
        let screen = history..history + screen_rows;
        let (x, y) = ((keys.x as usize).saturating_sub(1), (keys.y as usize).saturating_sub(1));
        let newest = (keys.delete.eq_ignore_ascii_case(&b'n')).then(|| self.find(keys)).flatten();
        let doomed = |placement: &Placement, span: &Option<_>| -> bool {
            let real = placement.top.is_some();
            let placed = keys.placement == 0 || placement.id == keys.placement;
            match keys.delete.to_ascii_lowercase() {
                b'a' => span.as_ref().is_some_and(|(lines, _): &(std::ops::Range<usize>, _)| {
                    lines.start < screen.end && screen.start < lines.end
                }),
                b'i' => placement.image == keys.id && placed,
                b'n' => Some(placement.image) == newest && placed,
                b'c' => covers(span, cursor_col, cursor_row),
                b'p' => covers(span, x, y),
                b'q' => covers(span, x, y) && placement.z == keys.z,
                b'x' => (0..screen_rows).any(|row| covers(span, x, row)),
                b'y' => span.as_ref().is_some_and(|(lines, _)| lines.contains(&(history + y))),
                b'z' => real && placement.z == keys.z,
                b'r' => (keys.x..=keys.y).contains(&placement.image),
                _ => false,
            }
        };
        let mut touched = Vec::new();
        let mut spans = spans.iter();
        self.placements.retain(|placement| {
            let gone = doomed(placement, spans.next().unwrap_or(&None));
            if gone {
                touched.push(placement.image);
            }
            !gone
        });
        if !free {
            return;
        }
        match keys.delete {
            b'I' if keys.placement == 0 => touched.push(keys.id),
            b'N' if keys.placement == 0 => touched.extend(newest),
            b'R' => {
                touched.extend(self.pictures.range(keys.x..=keys.y.max(keys.x)).map(|(&id, _)| id))
            }
            _ => {}
        }
        for id in touched {
            if !self.placements.iter().any(|placement| placement.image == id) {
                self.remove(id);
            }
        }
    }
}

/// Resolves the row, the column and the high byte of a placeholder cell from its marks and the cell to its left.
///
/// A value that the marks leave out comes from the cell to the left, as kitty's rules say, or else is 0.
fn resolve(marks: [Option<u32>; 3], left: Option<(u32, u32, u32)>) -> (u32, u32, u32) {
    match (marks, left) {
        ([None, ..], Some((row, col, high))) => (row, col + 1, high),
        ([None, ..], None) => (0, 0, 0),
        ([Some(row), None, _], Some((left_row, col, high))) if left_row == row => {
            (row, col + 1, high)
        }
        ([Some(row), None, _], _) => (row, 0, 0),
        ([Some(row), Some(col), None], Some((left_row, left_col, high)))
            if left_row == row && left_col + 1 == col =>
        {
            (row, col, high)
        }
        ([Some(row), Some(col), high], _) => (row, col, high.unwrap_or(0)),
    }
}

/// Reads the size of a cell in pixels.
///
/// A stand-in takes the place of a size that the screen does not know yet.
fn cell_size(cell: (u16, u16)) -> (u32, u32) {
    match cell {
        (0, _) | (_, 0) => CELL,
        (w, h) => (u32::from(w), u32::from(h)),
    }
}

/// Decodes the base64 of a payload. The padding may be left out.
fn decode(payload: &[u8]) -> Result<Vec<u8>, String> {
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    engine.decode(payload).map_err(|_| "EINVAL:the payload is not base64".to_string())
}

/// Reads the pixels that a transmission sent.
///
/// A PNG gives only its size here, and is decoded off the frame.
fn received(keys: &Keys, data: Vec<u8>, limit: usize) -> Result<Received, String> {
    if keys.medium != b'd' {
        return Err("EINVAL:only data in the command is supported".into());
    }
    let data = if keys.zlib {
        let mut out = Vec::new();
        let reader = flate2::read::ZlibDecoder::new(&data[..]);
        let read = reader.take(limit as u64 + 1).read_to_end(&mut out);
        read.map_err(|_| "EINVAL:the data is not zlib".to_string())?;
        if out.len() > limit {
            return Err("EFBIG:the image is too large".into());
        }
        out
    } else {
        data
    };
    match keys.format {
        24 | 32 => {
            let channels = if keys.format == 24 { 3 } else { 4 };
            let (width, height) = (keys.width, keys.height);
            if width == 0 || height == 0 {
                return Err("EINVAL:the width and height are needed".into());
            }
            let pixels = (width as usize)
                .checked_mul(height as usize)
                .ok_or("EFBIG:the image is too large")?;
            if pixels.saturating_mul(4) > limit {
                return Err("EFBIG:the image is too large".into());
            }
            if data.len() < pixels * channels {
                return Err("ENODATA:the data is shorter than the width and height".into());
            }
            let rgba = match channels {
                4 => data[..pixels * 4].to_vec(),
                _ => (data[..pixels * 3].as_chunks::<3>().0.iter())
                    .flat_map(|&[r, g, b]| [r, g, b, 255])
                    .collect(),
            };
            Ok(Received::Pixels(Pixels { width, height, rgba }))
        }
        100 => {
            let reader = image::ImageReader::with_format(
                std::io::Cursor::new(&data),
                image::ImageFormat::Png,
            );
            let (width, height) =
                reader.into_dimensions().map_err(|_| "EINVAL:the data is not a PNG".to_string())?;
            if (width as usize).saturating_mul(height as usize).saturating_mul(4) > limit {
                return Err("EFBIG:the image is too large".into());
            }
            Ok(Received::Encoded { width, height, encoded: Encoded::Png(data) })
        }
        _ => Err("EINVAL:the format is not supported".into()),
    }
}

/// Decodes a PNG.
///
/// It is an error where the pixels would take more than `limit` bytes.
fn png(data: Vec<u8>, limit: usize) -> Result<Pixels, String> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit as u64);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| "EINVAL:the data is not a PNG".to_string())?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(Pixels { width, height, rgba: rgba.into_raw() })
}

/// Writes the reply to a command about the image `id`.
///
/// It is none where `q` drops the reply or where the command does not give an id or a number.
fn reply(keys: &Keys, id: u32, result: Result<(), String>) -> Option<String> {
    let quiet = match &result {
        Ok(()) => keys.quiet >= 1,
        Err(_) => keys.quiet >= 2,
    };
    if quiet || (id == 0 && keys.number == 0) {
        return None;
    }
    let mut fields = vec![format!("i={id}")];
    if keys.number != 0 {
        fields.push(format!("I={}", keys.number));
    }
    if keys.placement != 0 {
        fields.push(format!("p={}", keys.placement));
    }
    let message = result.err().unwrap_or_else(|| "OK".into());
    Some(format!("\x1b_G{};{message}\x1b\\", fields.join(",")))
}

#[cfg(test)]
mod tests;
