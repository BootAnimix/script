//! Pixel operations that run while an archive is built. Source files are only read.

use crate::error::CoreError;
use crate::frames::FrameFormat;
use crate::manifest::{ResizeMode, TransformSettings};
use crate::model::{RgbColor, TrimRect};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, Rgba, RgbaImage};

/// The encoder default of 75 visibly smears logos and text.
const JPEG_QUALITY: u8 = 95;

/// Everything about a part that influences how its frames are transformed.
pub(crate) struct FrameContext<'a> {
    pub transforms: &'a TransformSettings,
    /// Background Android clears the screen with behind this part.
    pub background: RgbColor,
    /// Animation size declared by the source project, before any resize.
    pub canvas: (u32, u32),
}

pub(crate) struct ProcessedFrame {
    pub bytes: Vec<u8>,
    pub trim: Option<TrimRect>,
    pub format: FrameFormat,
}

/// Apply the requested transforms to one frame.
///
/// Frames that need no pixel change are passed through byte for byte, which
/// also guarantees that JPEG sources never lose quality by accident.
pub(crate) fn process_frame(
    src: Vec<u8>,
    declared_format: FrameFormat,
    trim: Option<TrimRect>,
    ctx: &FrameContext,
) -> Result<ProcessedFrame, CoreError> {
    let transforms = ctx.transforms;
    // Trust the content over the extension: mislabelled exports are common.
    let src_format = match image::guess_format(&src) {
        Ok(image::ImageFormat::Png) => FrameFormat::Png,
        Ok(image::ImageFormat::Jpeg) => FrameFormat::Jpeg,
        _ => declared_format,
    };
    let format = transforms.convert_format.unwrap_or(src_format);
    let changes_geometry = transforms.resize.is_some() || transforms.generate_trim_txt;
    let changes_color = transforms.flatten_alpha_to.is_some() || format != src_format;

    if !changes_geometry && !changes_color {
        let bytes = if transforms.lossless_optimize_png && src_format == FrameFormat::Png {
            optimize_png(&src)?.unwrap_or(src)
        } else {
            src
        };
        return Ok(ProcessedFrame {
            bytes,
            trim,
            format,
        });
    }

    let mut pixels = decode(&src)?.to_rgba8();
    let mut trim = trim;
    if changes_geometry && trim.is_some() {
        // The frame is only a cut-out; put it back where the device draws it
        // before measuring or scaling anything.
        pixels = place_on_canvas(&pixels, trim.take(), ctx.canvas);
    }
    if let Some((w, h, mode)) = transforms.resize {
        let fill = transforms.flatten_alpha_to.unwrap_or(ctx.background);
        pixels = resize_frame(&pixels, w, h, mode, fill);
    } else if transforms.generate_trim_txt && pixels.dimensions() != ctx.canvas {
        // Trim rectangles are in animation coordinates.
        pixels = place_on_canvas(&pixels, None, ctx.canvas);
    }
    if let Some(color) = transforms.flatten_alpha_to {
        flatten_alpha(&mut pixels, color);
    } else if format == FrameFormat::Jpeg {
        // JPEG has no alpha; bake in what would have shown through.
        flatten_alpha(&mut pixels, ctx.background);
    }
    if transforms.generate_trim_txt {
        let (cropped, rect) = compute_trimmed_subimage(&pixels, ctx.background);
        pixels = cropped;
        trim = Some(rect);
    }

    let bytes = match format {
        FrameFormat::Png => encode_png(&pixels, transforms.lossless_optimize_png)?,
        FrameFormat::Jpeg => encode_jpeg(pixels)?,
    };
    Ok(ProcessedFrame {
        bytes,
        trim,
        format,
    })
}

pub(crate) fn decode(bytes: &[u8]) -> Result<DynamicImage, CoreError> {
    image::load_from_memory(bytes)
        .map_err(|e| CoreError::Pipeline(format!("image decode error: {e}")))
}

/// Draw a frame onto a transparent full-size canvas exactly as Android does:
/// trimmed frames at their rectangle, untrimmed frames stretched to fill.
pub(crate) fn place_on_canvas(
    frame: &RgbaImage,
    trim: Option<TrimRect>,
    (width, height): (u32, u32),
) -> RgbaImage {
    let rect = trim.unwrap_or(TrimRect {
        width,
        height,
        x: 0,
        y: 0,
    });
    let scaled;
    let content = if frame.dimensions() == (rect.width, rect.height) {
        frame
    } else {
        scaled = resize_premultiplied(frame, rect.width, rect.height);
        &scaled
    };
    if (rect.x, rect.y) == (0, 0) && content.dimensions() == (width, height) {
        return content.clone();
    }
    let mut canvas = RgbaImage::new(width, height);
    image::imageops::replace(&mut canvas, content, rect.x as i64, rect.y as i64);
    canvas
}

/// Fast, good-enough downscale for on-screen previews.
pub fn scale_to(src: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if src.dimensions() == (width, height) {
        return src.clone();
    }
    image::imageops::thumbnail(src, width.max(1), height.max(1))
}

/// Resize without dragging the colour of invisible pixels into visible edges.
fn resize_premultiplied(src: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if src.pixels().all(|p| p[3] == 255) {
        return image::imageops::resize(src, width, height, FilterType::Lanczos3);
    }
    let mut work = src.clone();
    for p in work.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
    let mut out = image::imageops::resize(&work, width, height, FilterType::Lanczos3);
    for p in out.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = (p[c] as u32 * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    out
}

pub(crate) fn resize_frame(
    src: &RgbaImage,
    target_w: u32,
    target_h: u32,
    mode: ResizeMode,
    fill: RgbColor,
) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if (sw, sh) == (target_w, target_h) {
        return src.clone();
    }
    let scale_w = target_w as f64 / sw as f64;
    let scale_h = target_h as f64 / sh as f64;
    let scaled_to = |scale: f64| {
        (
            ((sw as f64 * scale).round() as u32).max(1),
            ((sh as f64 * scale).round() as u32).max(1),
        )
    };
    match mode {
        ResizeMode::Stretch => resize_premultiplied(src, target_w, target_h),
        ResizeMode::Contain => {
            let (nw, nh) = scaled_to(scale_w.min(scale_h));
            let (nw, nh) = (nw.min(target_w), nh.min(target_h));
            let scaled = resize_premultiplied(src, nw, nh);
            let mut canvas =
                RgbaImage::from_pixel(target_w, target_h, Rgba([fill.r, fill.g, fill.b, 255]));
            image::imageops::overlay(
                &mut canvas,
                &scaled,
                ((target_w - nw) / 2) as i64,
                ((target_h - nh) / 2) as i64,
            );
            canvas
        }
        ResizeMode::Crop => {
            let (nw, nh) = scaled_to(scale_w.max(scale_h));
            let (nw, nh) = (nw.max(target_w), nh.max(target_h));
            let scaled = resize_premultiplied(src, nw, nh);
            image::imageops::crop_imm(
                &scaled,
                (nw - target_w) / 2,
                (nh - target_h) / 2,
                target_w,
                target_h,
            )
            .to_image()
        }
    }
}

pub(crate) fn flatten_alpha(img: &mut RgbaImage, bg: RgbColor) {
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        let blend = |fg: u8, bg: u8| ((fg as u32 * a + bg as u32 * (255 - a) + 127) / 255) as u8;
        *p = Rgba([blend(p[0], bg.r), blend(p[1], bg.g), blend(p[2], bg.b), 255]);
    }
}

/// Compute the bounding box of everything that differs from `bg`, as used by
/// AOSP `trim.txt` (`WxH+X+Y`). An empty frame keeps a single background pixel.
pub fn compute_trimmed_subimage(img: &RgbaImage, bg: RgbColor) -> (RgbaImage, TrimRect) {
    let (w, h) = img.dimensions();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] != 0 && (p[0], p[1], p[2]) != (bg.r, bg.g, bg.b) {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    let rect = if min_x > max_x {
        TrimRect {
            width: 1,
            height: 1,
            x: 0,
            y: 0,
        }
    } else {
        TrimRect {
            width: max_x - min_x + 1,
            height: max_y - min_y + 1,
            x: min_x,
            y: min_y,
        }
    };
    let cropped =
        image::imageops::crop_imm(img, rect.x, rect.y, rect.width, rect.height).to_image();
    (cropped, rect)
}

/// Encode as RGB when fully opaque, RGBA otherwise.
pub(crate) fn encode_png(pixels: &RgbaImage, best: bool) -> Result<Vec<u8>, CoreError> {
    let image = DynamicImage::ImageRgba8(pixels.clone());
    let image = if pixels.pixels().all(|p| p[3] == 255) {
        DynamicImage::ImageRgb8(image.to_rgb8())
    } else {
        image
    };
    let compression = if best {
        CompressionType::Best
    } else {
        CompressionType::Default
    };
    encode_png_as(&image, compression, PngFilterType::Adaptive)
}

fn encode_png_as(
    image: &DynamicImage,
    compression: CompressionType,
    filter: PngFilterType,
) -> Result<Vec<u8>, CoreError> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, compression, filter)
        .write_image(
            image.as_bytes(),
            image.width(),
            image.height(),
            image.color().into(),
        )
        .map_err(|e| CoreError::Pipeline(format!("png encode error: {e}")))?;
    Ok(out)
}

fn encode_jpeg(pixels: RgbaImage) -> Result<Vec<u8>, CoreError> {
    let rgb = DynamicImage::ImageRgba8(pixels).to_rgb8();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| CoreError::Pipeline(format!("jpeg encode error: {e}")))?;
    Ok(out)
}

/// Recompress a PNG without changing a single decoded pixel.
///
/// Returns `None` when the original is already the best choice: it is smaller,
/// has more than 8 bits per channel, or carries an ICC profile that re-encoding
/// would drop.
fn optimize_png(src: &[u8]) -> Result<Option<Vec<u8>>, CoreError> {
    let has_icc_profile = src
        .iter()
        .take(4096)
        .collect::<Vec<_>>()
        .windows(4)
        .any(|w| w.iter().copied().eq(b"iCCP"));
    let image = decode(src)?;
    if has_icc_profile || image.color().bytes_per_pixel() / image.color().channel_count() > 1 {
        return Ok(None);
    }
    let image = match &image {
        DynamicImage::ImageRgba8(rgba) if rgba.pixels().all(|p| p[3] == 255) => {
            DynamicImage::ImageRgb8(image.to_rgb8())
        }
        _ => image,
    };

    let mut best: Option<Vec<u8>> = None;
    for filter in [PngFilterType::Adaptive, PngFilterType::NoFilter] {
        let candidate = encode_png_as(&image, CompressionType::Best, filter)?;
        if candidate.len() < best.as_ref().map_or(src.len(), Vec::len) {
            best = Some(candidate);
        }
    }
    if let Some(bytes) = &best {
        if decode(bytes)?.to_rgba8() != image.to_rgba8() {
            return Err(CoreError::Pipeline(
                "lossless PNG verification failed: decoded pixels differ".to_string(),
            ));
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validator::encode_solid_png;

    const BLACK: RgbColor = RgbColor::new(0, 0, 0);

    fn run(
        src: Vec<u8>,
        format: FrameFormat,
        trim: Option<TrimRect>,
        canvas: (u32, u32),
        transforms: &TransformSettings,
    ) -> ProcessedFrame {
        process_frame(
            src,
            format,
            trim,
            &FrameContext {
                transforms,
                background: BLACK,
                canvas,
            },
        )
        .unwrap()
    }

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        encode_jpeg(RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x * 7) as u8, (y * 5) as u8, 90, 255])
        }))
        .unwrap()
    }

    #[test]
    fn png_optimization_never_touches_jpeg_frames() {
        let src = jpeg(32, 32);
        let transforms = TransformSettings {
            lossless_optimize_png: true,
            ..Default::default()
        };
        let out = run(src.clone(), FrameFormat::Jpeg, None, (32, 32), &transforms);
        assert_eq!(out.bytes, src);
    }

    #[test]
    fn png_optimization_never_grows_and_keeps_16_bit_sources() {
        let transforms = TransformSettings {
            lossless_optimize_png: true,
            ..Default::default()
        };
        // Already optimal: a second pass must not inflate it.
        let solid = encode_solid_png(64, 64, [9, 8, 7, 255]).unwrap();
        let once = run(solid.clone(), FrameFormat::Png, None, (64, 64), &transforms).bytes;
        assert!(once.len() <= solid.len());
        let twice = run(once.clone(), FrameFormat::Png, None, (64, 64), &transforms).bytes;
        assert!(twice.len() <= once.len());

        let deep = DynamicImage::ImageRgb16(image::ImageBuffer::from_fn(8, 8, |x, _| {
            image::Rgb([x as u16 * 257 + 3, 5, 9])
        }));
        let mut bytes = std::io::Cursor::new(Vec::new());
        deep.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let bytes = bytes.into_inner();
        let out = run(bytes.clone(), FrameFormat::Png, None, (8, 8), &transforms);
        assert_eq!(out.bytes, bytes);
    }

    #[test]
    fn resizing_a_trimmed_frame_keeps_its_position() {
        // A 4x4 white square at (8,8) on a 16x16 canvas, scaled 2x.
        let src = encode_solid_png(4, 4, [255, 255, 255, 255]).unwrap();
        let trim = TrimRect {
            width: 4,
            height: 4,
            x: 8,
            y: 8,
        };
        let transforms = TransformSettings {
            resize: Some((32, 32, ResizeMode::Stretch)),
            ..Default::default()
        };
        let out = run(src, FrameFormat::Png, Some(trim), (16, 16), &transforms);
        assert_eq!(out.trim, None);
        let img = decode(&out.bytes).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (32, 32));
        assert!(img.get_pixel(20, 20)[3] > 200);
        assert_eq!(img.get_pixel(4, 4)[3], 0);
    }

    #[test]
    fn regenerating_trim_uses_canvas_coordinates() {
        let src = encode_solid_png(4, 4, [255, 0, 0, 255]).unwrap();
        let trim = TrimRect {
            width: 4,
            height: 4,
            x: 10,
            y: 2,
        };
        let transforms = TransformSettings {
            generate_trim_txt: true,
            ..Default::default()
        };
        let out = run(src, FrameFormat::Png, Some(trim), (16, 16), &transforms);
        assert_eq!(out.trim, Some(trim));
    }

    #[test]
    fn jpeg_conversion_shows_the_background_through_transparency() {
        let src = encode_solid_png(8, 8, [255, 255, 255, 0]).unwrap();
        let transforms = TransformSettings {
            convert_format: Some(FrameFormat::Jpeg),
            ..Default::default()
        };
        let out = run(src, FrameFormat::Png, None, (8, 8), &transforms);
        assert_eq!(out.format, FrameFormat::Jpeg);
        let px = *decode(&out.bytes).unwrap().to_rgb8().get_pixel(4, 4);
        assert!(px.0.iter().all(|c| *c < 8), "{px:?}");
    }

    #[test]
    fn contain_and_crop_hit_the_exact_target_size() {
        let src = RgbaImage::from_pixel(7, 13, Rgba([200, 10, 10, 255]));
        for mode in [ResizeMode::Contain, ResizeMode::Crop, ResizeMode::Stretch] {
            for target in [(1, 1), (5, 50), (50, 5), (33, 33)] {
                let out = resize_frame(&src, target.0, target.1, mode, BLACK);
                assert_eq!(out.dimensions(), target, "{mode:?}");
            }
        }
    }
}
