//! The parts of images that a terminal's pane draws in its rows.

use std::collections::HashMap;

use egui::{Pos2, Rect, Ui, Vec2};

use super::fold::Layout;
use super::screen::{Fit, PLACEHOLDER, Picture, Screen};

/// The z-index below which an image draws under the colored grounds of cells.
const UNDER_GROUNDS: i32 = -1_073_741_824;

/// Lists the parts of images on the rows of `layout`, and keeps a texture for each picture.
///
/// The textures of pictures that the screen dropped are dropped too.
pub(super) fn pictures(
    ui: &Ui,
    textures: &mut HashMap<u64, egui::TextureHandle>,
    screen: &Screen,
    layout: &Layout,
) -> Vec<ui::terminal::Picture> {
    textures.retain(|&key, _| screen.keeps_picture(key));
    let cell = ui::terminal::cell(ui);
    let ppp = ui.pixels_per_point();
    let mut pictures = Vec::new();
    for placed in screen.placed() {
        let point = placed.top;
        let rows: Vec<(u32, usize)> = (0..placed.cells.1)
            .filter_map(|index| Some((index, layout.row_showing(point.line + index as usize)?)))
            .collect();
        // A picture gets a texture only once a row of its placement is drawn.
        if rows.is_empty() {
            continue;
        }
        let Some(texture) = texture(ui, textures, placed.picture) else { continue };
        let [_, _, w, h] = placed.source;
        let offset = Vec2::new(placed.offset.0 as f32, placed.offset.1 as f32) / ppp;
        let image = match placed.fit {
            Fit::Pixels => {
                Rect::from_min_size(offset.to_pos2(), Vec2::new(w as f32, h as f32) / ppp)
            }
            Fit::Cells(cols, rows) => {
                fit(offset.to_pos2(), Vec2::new(cols * cell.x, rows * cell.y), (w, h))
            }
        };
        let layer = match placed.z {
            z if z < UNDER_GROUNDS => ui::terminal::Layer::Grounds,
            z if z < 0 => ui::terminal::Layer::Text,
            _ => ui::terminal::Layer::Top,
        };
        let last = placed.cells.1.saturating_sub(1);
        for (index, row) in rows {
            // The first and the last row take what spills past them, since the image's height in rows was reckoned in
            // whole pixels of the cell.
            let top = if index == 0 { f32::NEG_INFINITY } else { index as f32 * cell.y };
            let bottom = if index >= last { f32::INFINITY } else { (index + 1) as f32 * cell.y };
            let line = point.line + index as usize;
            let spans = match placed.in_cells {
                true => filled(screen, line, point.col, placed.cells.0, cell.x),
                false => vec![f32::NEG_INFINITY..=f32::INFINITY],
            };
            let shift = Vec2::new(0.0, index as f32 * cell.y);
            for span in spans {
                let band = Rect::from_x_y_ranges(span, top..=bottom);
                if let Some(clipped) = clip(image, band, placed.source, placed.picture, shift) {
                    pictures.push(ui::terminal::Picture {
                        texture,
                        cell: (row, point.col),
                        layer,
                        ..clipped
                    });
                }
            }
        }
    }
    for tile in screen.tiles(layout.first(), layout.end()) {
        let Some(row) = layout.row_showing(tile.point.line) else { continue };
        let Some(texture) = texture(ui, textures, tile.picture) else { continue };
        let [_, _, w, h] = tile.source;
        let size = Vec2::new(tile.cells.0 as f32 * cell.x, tile.cells.1 as f32 * cell.y);
        let image = fit(Pos2::ZERO, size, (w, h));
        let corner = Vec2::new(tile.at.1 as f32 * cell.x, tile.at.0 as f32 * cell.y);
        let band = Rect::from_min_size(corner.to_pos2(), cell);
        if let Some(clipped) = clip(image, band, tile.source, tile.picture, corner) {
            let layer = ui::terminal::Layer::Text;
            pictures.push(ui::terminal::Picture {
                texture,
                cell: (row, tile.point.col),
                layer,
                ..clipped
            });
        }
    }
    pictures
}

/// Lists the spans of the `cols` cells from `col` on `line` whose character is still [`PLACEHOLDER`].
///
/// Each span is in points from `col`.
fn filled(
    screen: &Screen,
    line: usize,
    col: usize,
    cols: u32,
    width: f32,
) -> Vec<std::ops::RangeInclusive<f32>> {
    let rows = screen.rows(line, line + 1);
    let Some(row) = rows.first() else { return Vec::new() };
    let cells = row.cells.iter().skip(col).take(cols as usize);
    let mut spans: Vec<std::ops::RangeInclusive<f32>> = Vec::new();
    let mut start = None;
    for (at, cell) in cells.map(|cell| cell.ch == PLACEHOLDER).chain([false]).enumerate() {
        match (cell, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                spans.push(from as f32 * width..=at as f32 * width);
                start = None;
            }
            _ => {}
        }
    }
    spans
}

/// Centers an image of `size` pixels in `room` from `corner` at the largest scale that keeps its shape.
fn fit(corner: Pos2, room: Vec2, (w, h): (u32, u32)) -> Rect {
    let scale = (room.x / w as f32).min(room.y / h as f32);
    let size = Vec2::new(w as f32, h as f32) * scale;
    Rect::from_min_size(corner + (room - size) / 2.0, size)
}

/// Clips `image` to `band` and moves the result back by `shift`.
///
/// `source` is the part of `picture` that `image` shows, and the result shows the matching part of the texture.
fn clip(
    image: Rect,
    band: Rect,
    source: [u32; 4],
    picture: &Picture,
    shift: Vec2,
) -> Option<ui::terminal::Picture> {
    let visible = image.intersect(band);
    if !visible.is_positive() {
        return None;
    }
    let [x, y, w, h] = source.map(|n| n as f32);
    let (width, height) = (picture.width as f32, picture.height as f32);
    let along = |p: Pos2| {
        let fraction = (p - image.min) / image.size();
        Pos2::new((x + fraction.x * w) / width, (y + fraction.y * h) / height)
    };
    Some(ui::terminal::Picture {
        texture: egui::TextureId::default(),
        cell: (0, 0),
        rect: visible.translate(-shift),
        uv: Rect::from_min_max(along(visible.min), along(visible.max)),
        layer: ui::terminal::Layer::Top,
    })
}

/// Loads the texture of `picture` on first use.
///
/// A picture wider or taller than the largest texture is shrunk to fit.
fn texture(
    ui: &Ui,
    textures: &mut HashMap<u64, egui::TextureHandle>,
    picture: &Picture,
) -> Option<egui::TextureId> {
    if let Some(texture) = textures.get(&picture.key) {
        return Some(texture.id());
    }
    let largest = ui.ctx().input(|i| i.max_texture_side) as u32;
    let (width, height) = (picture.width, picture.height);
    let image = if width.max(height) > largest {
        let pixels = image::RgbaImage::from_raw(width, height, picture.rgba.clone())?;
        let scale = largest as f32 / width.max(height) as f32;
        let (w, h) =
            (((width as f32 * scale) as u32).max(1), ((height as f32 * scale) as u32).max(1));
        let small = image::imageops::thumbnail(&pixels, w, h);
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], small.as_raw())
    } else {
        egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &picture.rgba)
    };
    let name = format!("terminal-picture-{}", picture.key);
    let texture = ui.ctx().load_texture(name, image, egui::TextureOptions::LINEAR);
    let id = texture.id();
    textures.insert(picture.key, texture);
    Some(id)
}
