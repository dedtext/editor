//! A HEIC photo decoded by the system's ImageIO, and turned by ImageIO through its orientation.

use std::ffi::c_void;
use std::ptr::NonNull;

use egui::ColorImage;
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFMutableData, CFMutableDictionary, CFNumber, CFRetained,
    CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_image_io::{
    CGImageDestination, CGImageSource, kCGImageDestinationLossyCompressionQuality,
    kCGImageDestinationOrientation, kCGImagePropertyOrientation,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

/// Decodes the primary image of the HEIC `bytes`.
///
/// The image is scaled down to `max_side` pixels on its longer side. The upright size in pixels before that scaling
/// comes back with the image.
pub(crate) fn decode(bytes: &[u8], max_side: usize) -> Result<(ColorImage, [usize; 2]), String> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: No options are given, so none can be of the wrong type.
    let source =
        unsafe { CGImageSource::with_data(&data, None) }.ok_or("ImageIO cannot read it")?;
    // SAFETY: The source is valid, and the image that it creates is decoded only when drawn.
    let index = unsafe { source.primary_image_index() };
    let stored = unsafe { source.image_at_index(index, None) }.ok_or("ImageIO cannot read it")?;
    let stored = [CGImage::width(Some(&stored)), CGImage::height(Some(&stored))];
    let longest = stored[0].max(stored[1]);
    if longest == 0 {
        return Err("it has no pixels".into());
    }
    // ImageIO turns and scales the photo in its decoder.
    let yes: &CFType = CFBoolean::new(true).as_ref();
    let max_pixel_size =
        CFNumber::new_isize(isize::try_from(longest.min(max_side)).unwrap_or(isize::MAX));
    // SAFETY: These keys are constants that the framework defines.
    let keys: [&CFString; 3] = unsafe {
        [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ]
    };
    let options =
        CFDictionary::<CFString, CFType>::from_slices(&keys, &[yes, yes, &max_pixel_size]);
    // SAFETY: Each option has the type that ImageIO documents for its key.
    let upright = unsafe { source.thumbnail_at_index(index, Some(options.as_ref())) }
        .ok_or("ImageIO cannot decode it")?;
    let size = [CGImage::width(Some(&upright)), CGImage::height(Some(&upright))];
    // A turn of a quarter swaps the sides of the stored image, which the upright one shows by its shape.
    let turned = (size[0] > size[1]) != (stored[0] > stored[1]) && size[0] != size[1];
    let full = if turned { [stored[1], stored[0]] } else { stored };
    Ok((pixels(&upright, size)?, full))
}

/// Draws the pixels of `image`.
pub(crate) fn pixels(image: &CGImage, size: [usize; 2]) -> Result<ColorImage, String> {
    let [width, height] = size;
    let mut rgba = vec![0u8; width * height * 4];
    // SAFETY: The name is a constant that the framework defines.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives the context, which is dropped below.
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            width * 4,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or("the system cannot make a bitmap for it")?;
    let whole = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    CGContext::draw_image(Some(&context), whole, Some(image));
    drop(context);
    Ok(ColorImage::from_rgba_premultiplied([width, height], &rgba))
}

/// The photo `bytes` oriented by `orientation` too.
pub(crate) fn oriented(bytes: &[u8], orientation: ui::Orientation) -> Result<Vec<u8>, String> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: No options are given, so none can be of the wrong type.
    let source =
        unsafe { CGImageSource::with_data(&data, None) }.ok_or("ImageIO cannot read it")?;
    // SAFETY: The source is valid.
    let kind = unsafe { source.r#type() }.ok_or("ImageIO cannot tell its format")?;
    let index = unsafe { source.primary_image_index() };
    let properties = unsafe { source.properties_at_index(index, None) };
    let stored = properties.and_then(|properties| {
        // SAFETY: The keys of an image's properties are strings.
        let properties =
            unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(properties) };
        // SAFETY: The key is a constant that the framework defines.
        let value = properties.get(unsafe { kCGImagePropertyOrientation })?;
        value.downcast::<CFNumber>().ok()?.as_i64()
    });
    let stored = u8::try_from(stored.unwrap_or(1)).unwrap_or(1);
    let turned = CFNumber::new_i32(i32::from(super::oriented(stored, orientation)));
    let turned: &CFType = turned.as_ref();
    let options = CFDictionary::<CFString, CFType>::from_slices(
        // SAFETY: The key is a constant that the framework defines.
        &[unsafe { kCGImageDestinationOrientation }],
        &[turned],
    );
    let written = CFMutableData::new(None, 0).ok_or("the system cannot hold the photo")?;
    // SAFETY: No options are given, so none can be of the wrong type.
    let destination = unsafe { CGImageDestination::with_data(&written, &kind, 1, None) }
        .ok_or("ImageIO cannot write its format")?;
    let mut error = std::ptr::null_mut();
    // SAFETY: The orientation has the type that ImageIO documents for its key, and `error` is set only on a failure.
    let copied =
        unsafe { destination.copy_image_source(&source, Some(options.as_ref()), &mut error) };
    if let Some(error) = NonNull::new(error) {
        // SAFETY: ImageIO hands over an error that the caller releases.
        drop(unsafe { CFRetained::from_raw(error) });
    }
    if !copied {
        return Err("ImageIO cannot change its orientation".into());
    }
    Ok(written.to_vec())
}

/// The quality from 0 to 1 that a photo is encoded again at.
const QUALITY: f64 = 0.9;

/// Encodes the upright `image` in the format and with the properties of the photo `bytes`.
///
/// The photo is encoded again, which loses a little of its detail. Its orientation is set upright.
pub(crate) fn encoded(bytes: &[u8], image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: No options are given, so none can be of the wrong type.
    let source =
        unsafe { CGImageSource::with_data(&data, None) }.ok_or("ImageIO cannot read it")?;
    // SAFETY: The source is valid.
    let kind = unsafe { source.r#type() }.ok_or("ImageIO cannot tell its format")?;
    let index = unsafe { source.primary_image_index() };
    let (width, height) = (image.width() as usize, image.height() as usize);
    // A bitmap context takes its colors premultiplied by their alpha.
    let mut rgba: Vec<u8> = (image.pixels())
        .flat_map(|p| {
            let [r, g, b, a] = p.0;
            let times = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            [times(r), times(g), times(b), a]
        })
        .collect();
    // SAFETY: The name is a constant that the framework defines.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives the context and the image made from it.
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            width * 4,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or("the system cannot make a bitmap for it")?;
    let pixels = CGBitmapContextCreateImage(Some(&context)).ok_or("the system cannot draw it")?;
    drop(context);
    // SAFETY: The source is valid, and its properties are a dictionary that is copied before it changes.
    let properties = unsafe {
        let stored = source.properties_at_index(index, None);
        CFMutableDictionary::new_copy(None, 0, stored.as_deref())
    }
    .ok_or("the system cannot copy its properties")?;
    // SAFETY: The keys of an image's properties are strings.
    let properties =
        unsafe { CFRetained::cast_unchecked::<CFMutableDictionary<CFString, CFType>>(properties) };
    let upright = CFNumber::new_i32(1);
    let quality = CFNumber::new_f64(QUALITY);
    // SAFETY: The keys are constants that the framework defines, and each value has the type that ImageIO documents.
    unsafe {
        properties.set(kCGImagePropertyOrientation, upright.as_ref());
        properties.set(kCGImageDestinationLossyCompressionQuality, quality.as_ref());
    }
    let written = CFMutableData::new(None, 0).ok_or("the system cannot hold the photo")?;
    // SAFETY: No options are given, so none can be of the wrong type.
    let destination = unsafe { CGImageDestination::with_data(&written, &kind, 1, None) }
        .ok_or("ImageIO cannot write its format")?;
    // SAFETY: The image and the properties are valid, and the destination takes one image.
    let properties: &CFDictionary<CFString, CFType> = properties.as_ref();
    let finished = unsafe {
        destination.add_image(&pixels, Some(properties.as_ref()));
        destination.finalize()
    };
    drop(rgba);
    match finished {
        true => Ok(written.to_vec()),
        false => Err("ImageIO cannot write the photo".into()),
    }
}
