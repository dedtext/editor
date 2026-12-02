//! The images that a document shows.

mod cache;
mod image;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod trust;

pub(crate) use cache::{DocumentImages, Images, Key, Sources, local};
pub(crate) use image::{Image, ImageSelection, Marking, Marquee, Svg, ToSvg, inserted};
