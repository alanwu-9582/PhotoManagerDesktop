//! Decoding and saving. JPEG previews use the decoder's DCT scaling (1/2,
//! 1/4, 1/8): a 24 MP photo becomes a thumbnail without decoding it whole.
//! Formats the image crate lacks (HEIC/HEIF/AVIF) go through Windows WIC,
//! which uses the system's HEIF extension. EXIF orientation is applied here.

use image::{RgbaImage, imageops};

pub fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// Files the library lists.
pub fn is_library_file(name: &str) -> bool {
    matches!(ext(name).as_str(), "jpg" | "jpeg" | "tif" | "tiff" | "heic" | "heif")
}

/// Files the edit tools open.
pub fn is_image_file(name: &str) -> bool {
    matches!(ext(name).as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "avif" | "heic" | "heif")
}

pub const IMAGE_EXTS: [&str; 11] = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "avif", "heic", "heif"];

pub fn fit(w: u32, h: u32, max_edge: Option<u32>) -> (u32, u32) {
    match max_edge {
        Some(m) if w.max(h) > m => {
            let k = m as f64 / w.max(h) as f64;
            (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
        }
        _ => (w, h),
    }
}

/// Decode and turn upright; `max_edge` shrinks the long edge to at most that.
pub fn decode(path: &str, max_edge: Option<u32>) -> Result<RgbaImage, String> {
    let orientation = crate::exif::read(path).and_then(|i| i.orientation).unwrap_or(1);
    let e = ext(path);
    let mut img = None;
    if matches!(e.as_str(), "jpg" | "jpeg") && max_edge.is_some() {
        img = decode_jpeg_scaled(path, max_edge.unwrap_or(0));
    }
    if img.is_none() && !matches!(e.as_str(), "heic" | "heif" | "avif") {
        img = image::open(path).ok().map(|i| i.to_rgba8());
    }
    let img = match img {
        Some(i) => i,
        None => wic::decode(path, max_edge).map_err(|err| format!("解不開這張照片：{err}"))?,
    };
    let img = shrink(img, max_edge);
    Ok(orient(img, orientation))
}

/// A smaller copy of `img` (or a plain copy when it is small enough); never copies the big one first.
pub fn shrunk(img: &RgbaImage, max_edge: u32) -> RgbaImage {
    let (w, h) = fit(img.width(), img.height(), Some(max_edge));
    if (w, h) == img.dimensions() {
        return img.clone();
    }
    imageops::resize(img, w, h, imageops::FilterType::Triangle)
}

pub fn shrink(img: RgbaImage, max_edge: Option<u32>) -> RgbaImage {
    let (w, h) = fit(img.width(), img.height(), max_edge);
    if (w, h) == img.dimensions() {
        return img;
    }
    imageops::resize(&img, w, h, imageops::FilterType::Triangle)
}

fn decode_jpeg_scaled(path: &str, max_edge: u32) -> Option<RgbaImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut d = jpeg_decoder::Decoder::new(std::io::BufReader::new(file));
    d.read_info().ok()?;
    let info = d.info()?;
    let (w, h) = fit(info.width as u32, info.height as u32, Some(max_edge));
    // the decoder picks the smallest DCT scale that is still at least this big
    d.scale(w.min(65535) as u16, h.min(65535) as u16).ok()?;
    let pixels = d.decode().ok()?;
    let info = d.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    let rgba: Vec<u8> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        jpeg_decoder::PixelFormat::L8 => pixels.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
        _ => return None,
    };
    RgbaImage::from_raw(w, h, rgba)
}

/// Apply EXIF orientation 2–8.
pub fn orient(img: RgbaImage, o: u32) -> RgbaImage {
    match o {
        2 => imageops::flip_horizontal(&img),
        3 => imageops::rotate180(&img),
        4 => imageops::flip_vertical(&img),
        5 => imageops::flip_horizontal(&imageops::rotate90(&img)),
        6 => imageops::rotate90(&img),
        7 => imageops::flip_horizontal(&imageops::rotate270(&img)),
        8 => imageops::rotate270(&img),
        _ => img,
    }
}

/// JPEG (alpha flattened on white, with `exif` as its EXIF block) or PNG, by the extension.
pub fn save(img: &RgbaImage, path: &str, quality: u8, exif: Option<Vec<u8>>) -> Result<(), String> {
    if ext(path) == "png" {
        return img.save(path).map_err(|e| e.to_string());
    }
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (d, s) in rgb.pixels_mut().zip(img.pixels()) {
        let a = s[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        *d = image::Rgb([mix(s[0]), mix(s[1]), mix(s[2])]);
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut out = std::io::BufWriter::new(file);
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    if let Some(e) = exif {
        use image::ImageEncoder;
        let _ = enc.set_exif_metadata(e);
    }
    enc.encode_image(&rgb).map_err(|e| e.to_string())
}

/// Encoded JPEG bytes (thumbnail cache).
pub fn jpeg_bytes(img: &RgbaImage, quality: u8) -> Vec<u8> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut out = vec![];
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb);
    out
}

mod wic {
    use image::RgbaImage;
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    use windows::core::{HSTRING, Interface};

    pub fn decode(path: &str, max_edge: Option<u32>) -> Result<RgbaImage, String> {
        unsafe { run(path, max_edge) }.map_err(|e| e.message().to_string())
    }

    unsafe fn run(path: &str, max_edge: Option<u32>) -> windows::core::Result<RgbaImage> {
        unsafe {
            // each worker thread joins the multithreaded apartment once; a second call is harmless
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let (nw, nh) = super::fit(w, h, max_edge);
            let source: IWICBitmapSource = if (nw, nh) != (w, h) {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&frame, nw, nh, WICBitmapInterpolationModeFant)?;
                scaler.cast()?
            } else {
                frame.cast()?
            };
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(&source, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut buf = vec![0u8; (nw * nh * 4) as usize];
            converter.CopyPixels(std::ptr::null(), nw * 4, &mut buf)?;
            Ok(RgbaImage::from_raw(nw, nh, buf).unwrap_or_default())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_orients() {
        assert_eq!(fit(4000, 3000, Some(400)), (400, 300));
        assert_eq!(fit(300, 200, Some(400)), (300, 200));
        let img = RgbaImage::new(4, 2);
        assert_eq!(orient(img.clone(), 6).dimensions(), (2, 4));
        assert_eq!(orient(img, 3).dimensions(), (4, 2));
        assert!(is_library_file("A.JPG") && !is_library_file("a.png") && is_image_file("a.png"));
    }
}
