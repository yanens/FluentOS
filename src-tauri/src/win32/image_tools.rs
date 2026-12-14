//! Non-destructive image tools: convert (PNG / JPEG / WebP) and resize
//! (50 % / fit 1920×1080, Lanczos3, never upscales). Outputs are new siblings
//! with a `_1`, `_2` collision suffix; the source is never touched. Runs on the
//! blocking pool via `jobs::spawn`. WebP output is lossless (the `image`
//! crate's pure-Rust encoder).

use crate::win32::jobs::{unique_path, CancelState, Progress};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, RgbImage};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

const JPEG_QUALITY: u8 = 92;
const HD_W: u32 = 1920;
const HD_H: u32 = 1080;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutFormat {
    Png,
    Jpeg,
    Webp,
}

impl OutFormat {
    pub fn ext(self) -> &'static str {
        match self {
            OutFormat::Png => "png",
            OutFormat::Jpeg => "jpg",
            OutFormat::Webp => "webp",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            OutFormat::Png => "PNG",
            OutFormat::Jpeg => "JPEG",
            OutFormat::Webp => "WebP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeMode {
    Half,
    Hd1080,
}

impl ResizeMode {
    fn suffix(self) -> &'static str {
        match self {
            ResizeMode::Half => "50pct",
            ResizeMode::Hd1080 => "1080p",
        }
    }
}

/// Target size, or `None` when no change is needed (1080p never upscales). Pure.
pub fn target_size(w: u32, h: u32, mode: ResizeMode) -> Option<(u32, u32)> {
    match mode {
        ResizeMode::Half => (w > 1 || h > 1).then(|| ((w / 2).max(1), (h / 2).max(1))),
        ResizeMode::Hd1080 => {
            if w <= HD_W && h <= HD_H {
                return None;
            }
            let s = (HD_W as f64 / w as f64).min(HD_H as f64 / h as f64);
            Some((((w as f64 * s).round() as u32).clamp(1, HD_W), ((h as f64 * s).round() as u32).clamp(1, HD_H)))
        }
    }
}

/// RGBA → RGB composited over a white matte (JPEG has no alpha). Pure.
pub fn flatten_on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
    })
}

fn decode(path: &Path) -> Result<DynamicImage, String> {
    ImageReader::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| crate::tr!("无法读取图片 {}：{e}", "Could not read image {}: {e}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))
}

fn encode_into(img: &DynamicImage, ext: &str, w: &mut BufWriter<File>) -> Result<(), String> {
    let (wd, ht) = (img.width(), img.height());
    let err = |e: image::ImageError| e.to_string();
    match ext {
        "jpg" | "jpeg" => {
            let rgb = flatten_on_white(img);
            JpegEncoder::new_with_quality(&mut *w, JPEG_QUALITY).write_image(rgb.as_raw(), wd, ht, ExtendedColorType::Rgb8).map_err(err)
        }
        "webp" | "png" => {
            let (raw, color) = if img.color().has_alpha() { (img.to_rgba8().into_raw(), ExtendedColorType::Rgba8) } else { (img.to_rgb8().into_raw(), ExtendedColorType::Rgb8) };
            if ext == "webp" {
                WebPEncoder::new_lossless(&mut *w).write_image(&raw, wd, ht, color).map_err(err)
            } else {
                PngEncoder::new(&mut *w).write_image(&raw, wd, ht, color).map_err(err)
            }
        }
        "bmp" => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut *w, ImageFormat::Bmp).map_err(err),
        "gif" => DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut *w, ImageFormat::Gif).map_err(err),
        other => Err(crate::tr!("不支持保存为 .{other}", "Saving as .{other} is not supported")),
    }
}

/// Writes `img` to a brand-new `out` (never overwrites; partial file removed on failure).
fn save_new(img: &DynamicImage, ext: &str, out: &Path) -> Result<(), String> {
    let file = File::create_new(out).map_err(|e| crate::tr!("无法创建 {}：{e}", "Could not create {}: {e}", out.display()))?;
    let mut w = BufWriter::new(file);
    let r = encode_into(img, ext, &mut w).and_then(|_| w.flush().map_err(|e| e.to_string()));
    if r.is_err() {
        drop(w);
        let _ = fs::remove_file(out);
    }
    r
}

fn stem_and_dir(path: &Path) -> Result<(String, &Path), String> {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).ok_or_else(|| crate::tr!("图片路径无效", "Invalid image path"))?;
    Ok((stem, path.parent().ok_or_else(|| crate::tr!("图片没有所在文件夹", "The image has no parent folder"))?))
}

/// `photo.png` → new `photo.webp` (or `photo_1.webp`, …).
pub fn convert_image(path: &Path, fmt: OutFormat, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let (stem, dir) = stem_and_dir(path)?;
    progress(5);
    let img = decode(path)?;
    progress(50);
    let out = unique_path(dir, &stem, Some(fmt.ext()), |p| p.exists());
    // Cancelled while decoding: nothing has been written yet.
    cancel.check()?;
    save_new(&img, fmt.ext(), &out)?;
    tracing::info!("image convert: {} → {} ({}×{})", path.display(), out.display(), img.width(), img.height());
    Ok(out)
}

/// `photo.jpg` → new `photo_50pct.jpg` / `photo_1080p.jpg` (Lanczos3).
pub fn resize_image(path: &Path, mode: ResizeMode, progress: Progress, cancel: &CancelState) -> Result<PathBuf, String> {
    let (stem, dir) = stem_and_dir(path)?;
    let src_ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let ext = if matches!(src_ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif") { src_ext } else { "png".into() };
    progress(5);
    let img = decode(path)?;
    progress(35);
    let (w, h) = target_size(img.width(), img.height(), mode)
        .ok_or_else(|| crate::tr!("图片尺寸已小于 1080p，无需缩小（{}×{}）", "Already within 1080p — no need to shrink ({}×{})", img.width(), img.height()))?;
    let resized = img.resize_exact(w, h, FilterType::Lanczos3);
    progress(75);
    let out = unique_path(dir, &format!("{stem}_{}", mode.suffix()), Some(&ext), |p| p.exists());
    cancel.check()?;
    save_new(&resized, &ext, &out)?;
    tracing::info!("image resize: {} {}×{} → {} {w}×{h}", path.display(), img.width(), img.height(), out.display());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, Rgba, RgbaImage};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn tmp() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("fluentos-img-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Left half opaque red, right half fully transparent.
    fn rgba_png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let img = RgbaImage::from_fn(w, h, |x, _| if x < w / 2 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 0, 0]) });
        let p = dir.join(name);
        img.save(&p).unwrap();
        p
    }

    #[test]
    fn target_sizes() {
        assert_eq!(target_size(4000, 3000, ResizeMode::Half), Some((2000, 1500)));
        assert_eq!(target_size(1, 1, ResizeMode::Half), None);
        assert_eq!(target_size(3840, 2160, ResizeMode::Hd1080), Some((1920, 1080)));
        assert_eq!(target_size(4000, 3000, ResizeMode::Hd1080), Some((1440, 1080)));
        assert_eq!(target_size(1080, 1920, ResizeMode::Hd1080), Some((608, 1080)), "portrait fits the box");
        assert_eq!(target_size(1920, 1080, ResizeMode::Hd1080), None, "never upscales");
        assert_eq!(target_size(800, 600, ResizeMode::Hd1080), None);
    }

    #[test]
    fn rgba_png_to_jpeg_uses_a_white_matte_and_webp_keeps_alpha() {
        let d = tmp();
        let src = rgba_png(&d, "logo.png", 16, 8);
        let jpg = convert_image(&src, OutFormat::Jpeg, &mut |_| {}, &CancelState::new()).unwrap();
        assert_eq!(jpg, d.join("logo.jpg"));
        let back = image::open(&jpg).unwrap().to_rgb8();
        let clear = back.get_pixel(14, 4).0;
        assert!(clear.iter().all(|&c| c >= 245), "transparent → white, got {clear:?}");
        let red = back.get_pixel(2, 4).0;
        assert!(red[0] > 200 && red[1] < 60, "opaque stays red, got {red:?}");

        let webp = convert_image(&src, OutFormat::Webp, &mut |_| {}, &CancelState::new()).unwrap();
        assert_eq!(webp, d.join("logo.webp"));
        let w = image::open(&webp).unwrap();
        assert_eq!(w.dimensions(), (16, 8));
        assert_eq!(w.to_rgba8().get_pixel(14, 4).0[3], 0, "lossless WebP keeps alpha");
        // Collision → _1; the source is untouched.
        assert_eq!(convert_image(&src, OutFormat::Webp, &mut |_| {}, &CancelState::new()).unwrap(), d.join("logo_1.webp"));
        assert!(src.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn resize_half_and_1080p_never_upscales() {
        let d = tmp();
        let src = rgba_png(&d, "photo.png", 64, 48);
        let half = resize_image(&src, ResizeMode::Half, &mut |_| {}, &CancelState::new()).unwrap();
        assert_eq!(half, d.join("photo_50pct.png"));
        assert_eq!(image::open(&half).unwrap().dimensions(), (32, 24));
        let err = resize_image(&src, ResizeMode::Hd1080, &mut |_| {}, &CancelState::new()).unwrap_err();
        assert!(err.contains("无需缩小"), "{err}");
        assert!(!d.join("photo_1080p.png").exists());

        let wide = d.join("wide.jpg");
        DynamicImage::ImageRgb8(RgbImage::from_pixel(2400, 600, image::Rgb([10, 20, 30]))).save(&wide).unwrap();
        let hd = resize_image(&wide, ResizeMode::Hd1080, &mut |_| {}, &CancelState::new()).unwrap();
        assert_eq!(hd, d.join("wide_1080p.jpg"));
        assert_eq!(image::open(&hd).unwrap().dimensions(), (1920, 480));
        fs::remove_dir_all(&d).unwrap();
    }
}
