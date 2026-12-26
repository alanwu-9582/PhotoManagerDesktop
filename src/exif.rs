//! EXIF reading (JPEG / TIFF / HEIF, Sony creative style). Reads only the
//! first 256 KB of a file; HEIF goes meta → iinf (the Exif item) → iloc (where
//! it is), and the block found there is plain TIFF for the same IFD parser.
//! Field names and formatting match the Python and web versions, so filters,
//! stats, renaming and frames see the same strings.

use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom};

const HEADER_READ_BYTES: usize = 262_144;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Gps {
    pub latitude: f64,
    pub longitude: f64,
    pub latitude_ref: String,
    pub longitude_ref: String,
    pub altitude: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Info {
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    pub date_time: Option<String>,
    pub orientation: Option<u32>,
    pub exposure_time: Option<String>,
    pub exposure_time_raw: Option<f64>,
    pub f_number: Option<String>,
    pub exposure_program: Option<String>,
    pub iso: Option<u32>,
    pub date_time_original: Option<String>,
    pub exposure_bias: Option<String>,
    pub metering_mode: Option<String>,
    pub flash: Option<String>,
    pub focal_length: Option<String>,
    pub focal_length_raw: Option<f64>,
    #[serde(rename = "focalLength35mm")]
    pub focal_length_35mm: Option<String>,
    pub color_space: Option<String>,
    pub white_balance: Option<String>,
    pub white_balance_raw: Option<u32>,
    pub scene_capture_type: Option<String>,
    pub lens_model: Option<String>,
    pub creative_style: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub container: Option<String>,
    pub gps: Option<Gps>,
}

impl Info {
    /// A field by the key the Python version used (filters, card fields).
    pub fn field(&self, key: &str) -> Option<String> {
        let s = |v: &Option<String>| v.clone().filter(|s| !s.is_empty());
        match key {
            "make" => s(&self.make),
            "model" => s(&self.model),
            "lensModel" => s(&self.lens_model),
            "focalLength" => s(&self.focal_length),
            "fNumber" => s(&self.f_number),
            "exposureTime" => s(&self.exposure_time),
            "iso" => self.iso.map(|v| v.to_string()),
            "exposureBias" => s(&self.exposure_bias),
            "exposureProgram" => s(&self.exposure_program),
            "meteringMode" => s(&self.metering_mode),
            "whiteBalance" => s(&self.white_balance),
            "flash" => s(&self.flash),
            "colorSpace" => s(&self.color_space),
            "focalLength35mm" => s(&self.focal_length_35mm),
            "sceneCaptureType" => s(&self.scene_capture_type),
            "dateTimeOriginal" => s(&self.date_time_original),
            "creativeStyle" => s(&self.creative_style),
            "software" => s(&self.software),
            _ => None,
        }
    }
}

/// One raw tag for the full-info dialog.
#[derive(Clone, Debug)]
pub struct RawTag {
    pub section: &'static str,
    pub tag: u16,
    pub name: Option<&'static str>,
    pub value: String,
}

pub fn fmt_shutter(sec: f64) -> Option<String> {
    if sec >= 1.0 {
        return Some(if sec.fract() == 0.0 { format!("{sec:.0} s") } else { format!("{sec:.1} s") });
    }
    if sec <= 0.0 {
        return None;
    }
    Some(format!("1/{} s", (1.0 / sec).round()))
}

/// Round to `digits` and print without a trailing ".0".
pub fn num(v: f64, digits: i32) -> String {
    let k = 10f64.powi(digits);
    let r = (v * k).round() / k;
    format!("{r}")
}

fn exposure_program(v: u32) -> Option<&'static str> {
    Some(match v {
        0 => "未定義",
        1 => "手動",
        2 => "程式自動",
        3 => "光圈優先",
        4 => "快門優先",
        5 => "創意程式",
        6 => "動作程式",
        7 => "人像模式",
        8 => "風景模式",
        _ => return None,
    })
}

fn metering_mode(v: u32) -> Option<&'static str> {
    Some(match v {
        0 => "未知",
        1 => "平均測光",
        2 => "中央重點",
        3 => "點測光",
        4 => "多點測光",
        5 => "權衡測光",
        6 => "部分測光",
        255 => "其他",
        _ => return None,
    })
}

fn tag_name(section: &str, tag: u16) -> Option<&'static str> {
    let table: &[(u16, &str)] = match section {
        "ifd0" => &[
            (0x0100, "ImageWidth"), (0x0101, "ImageLength"), (0x0102, "BitsPerSample"), (0x0103, "Compression"),
            (0x0106, "PhotometricInterpretation"), (0x010E, "ImageDescription"), (0x010F, "Make"), (0x0110, "Model"),
            (0x0112, "Orientation"), (0x011A, "XResolution"), (0x011B, "YResolution"), (0x0128, "ResolutionUnit"),
            (0x0131, "Software"), (0x0132, "DateTime"), (0x013B, "Artist"), (0x0213, "YCbCrPositioning"),
            (0x8298, "Copyright"), (0x8769, "ExifIFDPointer"), (0x8825, "GPSInfoIFDPointer"),
        ],
        "exif" => &[
            (0x829A, "ExposureTime"), (0x829D, "FNumber"), (0x8822, "ExposureProgram"), (0x8827, "ISOSpeedRatings"),
            (0x8830, "SensitivityType"), (0x8832, "RecommendedExposureIndex"), (0x9000, "ExifVersion"),
            (0x9003, "DateTimeOriginal"), (0x9004, "DateTimeDigitized"), (0x9010, "OffsetTime"), (0x9011, "OffsetTimeOriginal"),
            (0x9101, "ComponentsConfiguration"), (0x9102, "CompressedBitsPerPixel"), (0x9201, "ShutterSpeedValue"),
            (0x9202, "ApertureValue"), (0x9203, "BrightnessValue"), (0x9204, "ExposureBiasValue"), (0x9205, "MaxApertureValue"),
            (0x9206, "SubjectDistance"), (0x9207, "MeteringMode"), (0x9208, "LightSource"), (0x9209, "Flash"),
            (0x920A, "FocalLength"), (0x927C, "MakerNote"), (0x9286, "UserComment"), (0x9290, "SubSecTime"),
            (0x9291, "SubSecTimeOriginal"), (0x9292, "SubSecTimeDigitized"), (0xA000, "FlashpixVersion"), (0xA001, "ColorSpace"),
            (0xA002, "PixelXDimension"), (0xA003, "PixelYDimension"), (0xA20E, "FocalPlaneXResolution"),
            (0xA20F, "FocalPlaneYResolution"), (0xA210, "FocalPlaneResolutionUnit"), (0xA217, "SensingMethod"),
            (0xA300, "FileSource"), (0xA301, "SceneType"), (0xA401, "CustomRendered"), (0xA402, "ExposureMode"),
            (0xA403, "WhiteBalance"), (0xA404, "DigitalZoomRatio"), (0xA405, "FocalLengthIn35mmFilm"),
            (0xA406, "SceneCaptureType"), (0xA407, "GainControl"), (0xA408, "Contrast"), (0xA409, "Saturation"),
            (0xA40A, "Sharpness"), (0xA40C, "SubjectDistanceRange"), (0xA420, "ImageUniqueID"), (0xA430, "CameraOwnerName"),
            (0xA431, "BodySerialNumber"), (0xA432, "LensSpecification"), (0xA433, "LensMake"), (0xA434, "LensModel"),
            (0xA435, "LensSerialNumber"),
        ],
        "gps" => &[
            (0x0000, "GPSVersionID"), (0x0001, "GPSLatitudeRef"), (0x0002, "GPSLatitude"), (0x0003, "GPSLongitudeRef"),
            (0x0004, "GPSLongitude"), (0x0005, "GPSAltitudeRef"), (0x0006, "GPSAltitude"), (0x0007, "GPSTimeStamp"),
            (0x0008, "GPSSatellites"), (0x0009, "GPSStatus"), (0x000A, "GPSMeasureMode"), (0x000B, "GPSDOP"),
            (0x000C, "GPSSpeedRef"), (0x000D, "GPSSpeed"), (0x0010, "GPSImgDirectionRef"), (0x0011, "GPSImgDirection"),
            (0x0012, "GPSMapDatum"), (0x001D, "GPSDateStamp"),
        ],
        _ => &[],
    };
    table.iter().find(|(t, _)| *t == tag).map(|(_, n)| *n)
}

// ---------------------------------------------------------------- binary

struct Buf<'a>(&'a [u8]);

impl Buf<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn u8(&self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }
    fn u16(&self, at: usize, little: bool) -> Option<u16> {
        let b: [u8; 2] = self.0.get(at..at + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    fn u32(&self, at: usize, little: bool) -> Option<u32> {
        let b: [u8; 4] = self.0.get(at..at + 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    fn string(&self, at: usize, len: usize) -> String {
        let end = (at + len).min(self.0.len());
        let raw = self.0.get(at.min(end)..end).unwrap_or(&[]);
        let raw = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        // latin-1
        raw.iter().map(|b| *b as char).collect()
    }
}

#[derive(Clone, Debug)]
enum Val {
    Str(String),
    Nums(Vec<f64>),
    /// type 7: (count, offset)
    Undef(usize),
}

impl Val {
    fn int(&self) -> Option<u32> {
        match self {
            Val::Nums(v) => v.first().map(|x| *x as u32),
            _ => None,
        }
    }
    fn float(&self) -> Option<f64> {
        match self {
            Val::Nums(v) if v.len() == 1 => Some(v[0]),
            _ => None,
        }
    }
    fn text(&self) -> Option<String> {
        match self {
            Val::Str(s) if !s.is_empty() => Some(s.clone()),
            _ => None,
        }
    }
}

struct Entry {
    typ: u16,
    count: u32,
    value: Option<Val>,
    pos: usize,
}

fn type_size(t: u16) -> usize {
    match t {
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => 1,
    }
}

fn read_value(buf: &Buf, typ: u16, count: u32, pos: usize, tiff: usize, little: bool) -> Option<Val> {
    let size = type_size(typ) * count as usize;
    let data = if size > 4 { tiff + buf.u32(pos, little)? as usize } else { pos };
    if data + size > buf.len() {
        return None;
    }
    if typ == 2 {
        return Some(Val::Str(buf.string(data, count as usize).trim().to_string()));
    }
    if typ == 7 {
        return Some(Val::Undef(count as usize));
    }
    let one = |i: usize| -> Option<f64> {
        Some(match typ {
            1 | 6 => buf.u8(data + i)? as f64,
            3 => buf.u16(data + i * 2, little)? as f64,
            8 => buf.u16(data + i * 2, little)? as i16 as f64,
            4 => buf.u32(data + i * 4, little)? as f64,
            9 => buf.u32(data + i * 4, little)? as i32 as f64,
            5 => {
                let (n, d) = (buf.u32(data + i * 8, little)?, buf.u32(data + i * 8 + 4, little)?);
                if d == 0 { 0.0 } else { n as f64 / d as f64 }
            }
            10 => {
                let (n, d) = (buf.u32(data + i * 8, little)? as i32, buf.u32(data + i * 8 + 4, little)? as i32);
                if d == 0 { 0.0 } else { n as f64 / d as f64 }
            }
            _ => buf.u8(data + i)? as f64,
        })
    };
    let n = (count as usize).min(4096);
    Some(Val::Nums((0..n).map(one).collect::<Option<Vec<_>>>()?))
}

type Ifd = Vec<(u16, Entry)>;

fn read_ifd(buf: &Buf, offset: usize, tiff: usize, little: bool) -> Option<(Ifd, u32)> {
    let n = buf.u16(offset, little)? as usize;
    let mut pos = offset + 2;
    let mut tags = Vec::with_capacity(n);
    for _ in 0..n {
        if pos + 12 > buf.len() {
            break;
        }
        let tag = buf.u16(pos, little)?;
        let typ = buf.u16(pos + 2, little)?;
        let count = buf.u32(pos + 4, little)?;
        let value = read_value(buf, typ, count, pos + 8, tiff, little);
        tags.push((tag, Entry { typ, count, value, pos: pos + 8 }));
        pos += 12;
    }
    let next = buf.u32(pos, little).unwrap_or(0);
    Some((tags, next))
}

fn get<'a>(ifd: &'a Ifd, tag: u16) -> Option<&'a Entry> {
    ifd.iter().find(|(t, _)| *t == tag).map(|(_, e)| e)
}

fn val<'a>(ifd: &'a Ifd, tag: u16) -> Option<&'a Val> {
    get(ifd, tag).and_then(|e| e.value.as_ref())
}

fn dms(v: Option<&Val>, r: &Option<String>) -> Option<f64> {
    let Some(Val::Nums(d)) = v else { return None };
    if d.len() < 3 {
        return None;
    }
    let x = d[0].abs() + d[1].abs() / 60.0 + d[2].abs() / 3600.0;
    Some(if matches!(r.as_deref(), Some("S") | Some("W")) { -x } else { x })
}

fn parse_gps(tags: &Ifd) -> Option<Gps> {
    let lat_ref = val(tags, 0x0001).and_then(Val::text);
    let lon_ref = val(tags, 0x0003).and_then(Val::text);
    let lat = dms(val(tags, 0x0002), &lat_ref)?;
    let lon = dms(val(tags, 0x0004), &lon_ref)?;
    let mut alt = val(tags, 0x0006).and_then(Val::float);
    if val(tags, 0x0005).and_then(Val::int) == Some(1) {
        alt = alt.map(|a| -a);
    }
    Some(Gps {
        latitude: lat,
        longitude: lon,
        latitude_ref: lat_ref.unwrap_or_else(|| if lat >= 0.0 { "N" } else { "S" }.into()),
        longitude_ref: lon_ref.unwrap_or_else(|| if lon >= 0.0 { "E" } else { "W" }.into()),
        altitude: alt,
    })
}

fn dump(tags: &Ifd, section: &'static str, out: &mut Vec<RawTag>) {
    let mut sorted: Vec<&(u16, Entry)> = tags.iter().collect();
    sorted.sort_by_key(|(t, _)| *t);
    for (tag, e) in sorted {
        let value = match &e.value {
            None => String::new(),
            Some(Val::Str(s)) => s.clone(),
            Some(Val::Undef(n)) => format!("<{n} bytes>"),
            Some(Val::Nums(v)) if v.len() == 1 => num(v[0], 6),
            Some(Val::Nums(v)) => {
                let shown: Vec<String> = v.iter().take(16).map(|x| num(*x, 4)).collect();
                shown.join(", ") + if v.len() > 16 { "…" } else { "" }
            }
        };
        out.push(RawTag { section, tag: *tag, name: tag_name(section, *tag), value });
    }
}

fn sony_style(buf: &Buf, mn: usize, tiff: usize, little: bool) -> Option<String> {
    let start = if buf.string(mn, 12).starts_with("SONY") { mn + 12 } else { mn };
    let (tags, _) = read_ifd(buf, start, tiff, little)?;
    val(&tags, 0xB020).and_then(Val::text).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------- HEIF

const HEIF_BRANDS: [&str; 13] = ["heic", "heix", "heim", "heis", "hevc", "hevx", "hevm", "hevs", "mif1", "msf1", "heif", "avif", "avis"];

fn is_heif(buf: &Buf) -> bool {
    if buf.len() < 12 || buf.string(4, 4) != "ftyp" {
        return false;
    }
    if HEIF_BRANDS.contains(&buf.string(8, 4).to_lowercase().as_str()) {
        return true;
    }
    let size = buf.u32(0, false).unwrap_or(0) as usize;
    let mut at = 16;
    while at + 4 <= size.min(buf.len()) {
        if HEIF_BRANDS.contains(&buf.string(at, 4).to_lowercase().as_str()) {
            return true;
        }
        at += 4;
    }
    false
}

/// Boxes between `from` and `to`: visit(type, body, body length) → false stops.
fn walk(buf: &Buf, from: usize, to: usize, visit: &mut dyn FnMut(&str, usize, usize) -> bool) {
    let mut at = from;
    while at + 8 <= to {
        let Some(mut size) = buf.u32(at, false).map(|s| s as usize) else { return };
        let typ = buf.string(at + 4, 4);
        let mut head = 8;
        if size == 1 {
            if at + 16 > to {
                return;
            }
            size = buf.u32(at + 12, false).unwrap_or(0) as usize;
            head = 16;
        } else if size == 0 {
            size = to - at;
        }
        if size < head || at + size > to {
            return;
        }
        if !visit(&typ, at + head, size - head) {
            return;
        }
        at += size;
    }
}

fn exif_item_id(buf: &Buf, from: usize, len: usize) -> Option<u32> {
    let version = buf.u8(from)?;
    let at = from + 4 + if version == 0 { 2 } else { 4 };
    let mut found = None;
    walk(buf, at, from + len, &mut |typ, body, _| {
        if typ == "infe" {
            let v = buf.u8(body).unwrap_or(0);
            if v >= 2 {
                let id = if v == 2 { buf.u16(body + 4, false).map(u32::from) } else { buf.u32(body + 4, false) };
                if buf.string(body + if v == 2 { 8 } else { 10 }, 4) == "Exif" {
                    found = id;
                }
            }
        }
        true
    });
    found
}

fn item_location(buf: &Buf, from: usize, len: usize, wanted: u32) -> Option<(u64, u64)> {
    let version = buf.u8(from)?;
    let mut at = from + 4;
    let s1 = buf.u8(at)?;
    let (off_size, len_size) = ((s1 >> 4) as usize, (s1 & 0xF) as usize);
    let s2 = buf.u8(at + 1)?;
    let base_size = (s2 >> 4) as usize;
    let index_size = if version >= 1 { (s2 & 0xF) as usize } else { 0 };
    at += 2;
    let count = if version < 2 { buf.u16(at, false)? as u32 } else { buf.u32(at, false)? };
    at += if version < 2 { 2 } else { 4 };
    let rint = |pos: usize, n: usize| -> u64 {
        match n {
            4 => buf.u32(pos, false).unwrap_or(0) as u64,
            8 => ((buf.u32(pos, false).unwrap_or(0) as u64) << 32) + buf.u32(pos + 4, false).unwrap_or(0) as u64,
            2 => buf.u16(pos, false).unwrap_or(0) as u64,
            _ => 0,
        }
    };
    for _ in 0..count {
        if at >= from + len {
            break;
        }
        let id = if version < 2 { buf.u16(at, false)? as u32 } else { buf.u32(at, false)? };
        at += if version < 2 { 2 } else { 4 };
        if version >= 1 {
            at += 2;
        }
        at += 2;
        let base = rint(at, base_size);
        at += base_size;
        let extents = buf.u16(at, false)?;
        at += 2;
        for e in 0..extents {
            at += index_size;
            let off = rint(at, off_size);
            at += off_size;
            let length = rint(at, len_size);
            at += len_size;
            if id == wanted && e == 0 {
                return Some((base + off, length));
            }
        }
    }
    None
}

fn locate_heif_exif(buf: &Buf) -> Option<(u64, u64)> {
    let mut found = None;
    walk(buf, 0, buf.len(), &mut |typ, body, size| {
        if typ != "meta" {
            return true;
        }
        let (mut id, mut iloc) = (None, None);
        walk(buf, body + 4, body + size, &mut |t, b, l| {
            if t == "iinf" {
                id = exif_item_id(buf, b, l);
            } else if t == "iloc" {
                iloc = Some((b, l));
            }
            true
        });
        if let (Some(id), Some((b, l))) = (id, iloc) {
            found = item_location(buf, b, l, id);
        }
        false
    });
    found
}

fn is_tiff(buf: &Buf, at: usize) -> bool {
    match buf.u16(at, false) {
        Some(0x4949) => buf.u16(at + 2, true) == Some(42),
        Some(0x4D4D) => buf.u16(at + 2, false) == Some(42),
        _ => false,
    }
}

fn find_jpeg_app1(buf: &Buf) -> Option<usize> {
    let mut at = 2;
    while at + 4 < buf.len() {
        let marker = buf.u16(at, false)?;
        if marker & 0xFF00 != 0xFF00 {
            break;
        }
        let size = buf.u16(at + 2, false)? as usize;
        if marker == 0xFFE1 && buf.string(at + 4, 6).starts_with("Exif") {
            return Some(at + 10);
        }
        if marker == 0xFFDA {
            break;
        }
        at += 2 + size;
    }
    None
}

// ---------------------------------------------------------------- carry over

/// The EXIF block (TIFF bytes) of a JPEG, to write into an edited copy. Orientation is set to 1:
/// the edited pixels are already upright.
/// shortcut: JPEG sources only (TIFF/HEIC EXIF is not carried), sizes in the block stay the original's.
pub fn jpeg_block(path: &str) -> Option<Vec<u8>> {
    let mut head = Vec::with_capacity(HEADER_READ_BYTES);
    std::fs::File::open(path).ok()?.take(HEADER_READ_BYTES as u64).read_to_end(&mut head).ok()?;
    let buf = Buf(&head);
    if buf.u16(0, false) != Some(0xFFD8) {
        return None;
    }
    let tiff = find_jpeg_app1(&buf)?;
    // segment length (at marker + 2) counts itself and "Exif\0\0"
    let len = (buf.u16(tiff - 8, false)? as usize).checked_sub(8)?;
    let mut block = head.get(tiff..tiff + len)?.to_vec();
    upright(&mut block);
    Some(block)
}

/// Set IFD0's Orientation (0x0112) to 1, in place.
fn upright(tiff: &mut [u8]) {
    let little = match Buf(tiff).u16(0, false) {
        Some(0x4949) => true,
        Some(0x4D4D) => false,
        _ => return,
    };
    let b = Buf(tiff);
    let Some(ifd) = b.u32(4, little).map(|v| v as usize) else { return };
    let Some(n) = b.u16(ifd, little) else { return };
    for i in 0..n as usize {
        let e = ifd + 2 + i * 12;
        if Buf(tiff).u16(e, little) == Some(0x0112) {
            let one = if little { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
            if let Some(v) = tiff.get_mut(e + 8..e + 10) {
                v.copy_from_slice(&one);
            }
            return;
        }
    }
}

// ---------------------------------------------------------------- entry

pub struct Extracted {
    pub info: Info,
    pub raw: Vec<RawTag>,
    /// the camera's embedded JPEG thumbnail
    pub thumb: Option<Vec<u8>>,
}

pub fn read(path: &str) -> Option<Info> {
    extract(path, false, false).map(|e| e.info)
}

pub fn extract(path: &str, want_raw: bool, want_thumb: bool) -> Option<Extracted> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = Vec::with_capacity(HEADER_READ_BYTES);
    (&mut file).take(HEADER_READ_BYTES as u64).read_to_end(&mut head).ok()?;
    let mut data = head;
    let mut base = 0u64;
    let mut container = "jpeg";
    let tiff;
    {
        let buf = Buf(&data);
        if buf.len() < 4 {
            return None;
        }
        if buf.u16(0, false) == Some(0xFFD8) {
            tiff = find_jpeg_app1(&buf)?;
        } else if is_tiff(&buf, 0) {
            tiff = 0;
            container = "tiff";
        } else if is_heif(&buf) {
            container = "heif";
            let (at, len) = locate_heif_exif(&buf)?;
            if len == 0 {
                return None;
            }
            file.seek(SeekFrom::Start(at)).ok()?;
            let mut block = vec![];
            (&mut file).take(len.min(4 << 20)).read_to_end(&mut block).ok()?;
            data = block;
            base = at;
            let buf = Buf(&data);
            if buf.len() < 12 {
                return None;
            }
            let skip = buf.u32(0, false)? as usize;
            let candidates = [if buf.string(4, 4) == "Exif" { Some(10) } else { None }, Some(4 + skip), Some(4), Some(0)];
            tiff = candidates.into_iter().flatten().find(|c| is_tiff(&buf, *c))?;
        } else {
            return None;
        }
    }
    let buf = Buf(&data);
    if tiff + 8 > buf.len() || !is_tiff(&buf, tiff) {
        return None;
    }
    let little = buf.u16(tiff, false) == Some(0x4949);
    let (mut info, raw, thumb_loc) = parse(&buf, tiff, little, want_raw, want_thumb)?;
    info.container = Some(container.into());
    let mut thumb = None;
    if let Some((off, len)) = thumb_loc {
        if file.seek(SeekFrom::Start(base + tiff as u64 + off as u64)).is_ok() {
            let mut bytes = vec![0; len as usize];
            if file.read_exact(&mut bytes).is_ok() && bytes.starts_with(&[0xFF, 0xD8]) {
                thumb = Some(bytes);
            }
        }
    }
    Some(Extracted { info, raw, thumb })
}

type Parsed = (Info, Vec<RawTag>, Option<(u32, u32)>);

fn parse(buf: &Buf, tiff: usize, little: bool, want_raw: bool, want_thumb: bool) -> Option<Parsed> {
    let (ifd0, next) = read_ifd(buf, tiff + buf.u32(tiff + 4, little)? as usize, tiff, little)?;
    let text = |ifd: &Ifd, t| val(ifd, t).and_then(Val::text);
    let int_of = |ifd: &Ifd, t| match get(ifd, t) {
        Some(Entry { typ: 3 | 4, value: Some(v), .. }) => v.int(),
        _ => None,
    };
    let mut info = Info {
        make: text(&ifd0, 0x010F),
        model: text(&ifd0, 0x0110),
        software: text(&ifd0, 0x0131),
        date_time: text(&ifd0, 0x0132),
        orientation: val(&ifd0, 0x0112).and_then(Val::int),
        width: int_of(&ifd0, 0x0100),
        height: int_of(&ifd0, 0x0101),
        ..Default::default()
    };
    let pointer = |ifd: &Ifd, t| get(ifd, t).and_then(|e| buf.u32(e.pos, little)).map(|o| tiff + o as usize);
    let exif = pointer(&ifd0, 0x8769).and_then(|at| read_ifd(buf, at, tiff, little)).map(|(t, _)| t);
    if let Some(exif) = &exif {
        if let Some(et) = val(exif, 0x829A).and_then(Val::float) {
            info.exposure_time = fmt_shutter(et);
            info.exposure_time_raw = (et > 0.0).then_some(et);
        }
        if let Some(f) = val(exif, 0x829D).and_then(Val::float).filter(|f| *f != 0.0) {
            info.f_number = Some(format!("f/{}", num(f, 1)));
        }
        info.exposure_program = val(exif, 0x8822).and_then(Val::int).and_then(exposure_program).map(String::from);
        info.iso = int_of(exif, 0x8827);
        info.date_time_original = text(exif, 0x9003);
        if let Some(eb) = val(exif, 0x9204).and_then(Val::float) {
            info.exposure_bias = Some(format!("{}{} EV", if eb >= 0.0 { "+" } else { "" }, num(eb, 2)));
        }
        info.metering_mode = val(exif, 0x9207).and_then(Val::int).and_then(metering_mode).map(String::from);
        if let Some(fl) = int_of(exif, 0x9209) {
            info.flash = Some(format!("{} (0x{fl:x})", if fl & 1 == 1 { "已擊發" } else { "未擊發" }));
        }
        if let Some(foc) = val(exif, 0x920A).and_then(Val::float).filter(|f| *f != 0.0) {
            info.focal_length = Some(format!("{} mm", num(foc, 1)));
            info.focal_length_raw = Some(foc);
        }
        info.focal_length_35mm = val(exif, 0xA405).and_then(Val::int).filter(|v| *v != 0).map(|v| format!("{v} mm"));
        info.color_space = match val(exif, 0xA001).and_then(Val::int) {
            Some(1) => Some("sRGB".into()),
            Some(65535) => Some("未校正".into()),
            _ => None,
        };
        let wb = val(exif, 0xA403).and_then(Val::int);
        info.white_balance = match wb {
            Some(0) => Some("自動".into()),
            Some(1) => Some("手動".into()),
            _ => None,
        };
        info.white_balance_raw = wb;
        info.scene_capture_type = match val(exif, 0xA406).and_then(Val::int) {
            Some(0) => Some("標準".into()),
            Some(1) => Some("風景".into()),
            Some(2) => Some("人像".into()),
            Some(3) => Some("夜景".into()),
            _ => None,
        };
        info.lens_model = text(exif, 0xA434);
        if let (Some(w), Some(h)) = (int_of(exif, 0xA002), int_of(exif, 0xA003)) {
            if w > 0 && h > 0 {
                (info.width, info.height) = (Some(w), Some(h));
            }
        }
        if let Some(mn) = get(exif, 0x927C) {
            if info.make.as_deref().is_some_and(|m| m.to_uppercase().contains("SONY")) {
                let at = if mn.count > 4 { buf.u32(mn.pos, little).map(|o| tiff + o as usize) } else { Some(mn.pos) };
                info.creative_style = at.and_then(|at| sony_style(buf, at, tiff, little));
            }
        }
    }
    let gps = pointer(&ifd0, 0x8825).and_then(|at| read_ifd(buf, at, tiff, little)).map(|(t, _)| t);
    info.gps = gps.as_ref().and_then(parse_gps);
    if info.width.is_none() || info.height.is_none() {
        (info.width, info.height) = (None, None);
    }
    let mut raw = vec![];
    if want_raw {
        dump(&ifd0, "ifd0", &mut raw);
        if let Some(e) = &exif {
            dump(e, "exif", &mut raw);
        }
        if let Some(g) = &gps {
            dump(g, "gps", &mut raw);
        }
    }
    let mut thumb_loc = None;
    if want_thumb && next != 0 {
        if let Some((ifd1, _)) = read_ifd(buf, tiff + next as usize, tiff, little) {
            if let (Some(off), Some(len)) = (val(&ifd1, 0x0201).and_then(Val::int), val(&ifd1, 0x0202).and_then(Val::int)) {
                if len > 0 {
                    thumb_loc = Some((off, len));
                }
            }
        }
    }
    Some((info, raw, thumb_loc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carried_exif_is_upright() {
        // big-endian TIFF, IFD0 at 8 with one entry: Orientation = 6
        let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
        tiff.extend([0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0]);
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 50, 255]));
        let path = std::env::temp_dir().join("pm_exif_carry.jpg");
        let path = path.to_string_lossy().to_string();
        crate::imaging::save(&img, &path, 90, Some(tiff.clone())).unwrap();
        let block = jpeg_block(&path).expect("exif written");
        let _ = std::fs::remove_file(&path);
        assert_eq!(block.len(), tiff.len());
        assert_eq!(&block[18..20], &[0, 1], "orientation reset to 1");
    }

    /// A tiny big-endian TIFF: IFD0 with Make, Orientation and an Exif IFD with FNumber and ExposureTime.
    fn sample() -> Vec<u8> {
        let mut b = vec![b'M', b'M', 0, 42, 0, 0, 0, 8];
        // IFD0 at 8: 3 entries
        b.extend([0, 3]);
        b.extend([0x01, 0x0F, 0, 2, 0, 0, 0, 4, b'S', b'O', b'N', 0]); // Make "SON" (fits in 4)
        b.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]); // Orientation 6
        b.extend([0x87, 0x69, 0, 4, 0, 0, 0, 1, 0, 0, 0, 50]); // Exif IFD at 50
        b.extend([0, 0, 0, 0]);
        assert_eq!(b.len(), 50);
        b.extend([0, 2]);
        b.extend([0x82, 0x9D, 0, 5, 0, 0, 0, 1, 0, 0, 0, 80]); // FNumber → 80
        b.extend([0x82, 0x9A, 0, 5, 0, 0, 0, 1, 0, 0, 0, 88]); // ExposureTime → 88
        b.extend([0, 0, 0, 0]);
        b.resize(80, 0);
        b.extend([0, 0, 0, 28, 0, 0, 0, 10]); // 2.8
        b.extend([0, 0, 0, 1, 0, 0, 0, 250]); // 1/250
        b
    }

    #[test]
    fn parses_tiff() {
        let data = sample();
        let (info, _, _) = parse(&Buf(&data), 0, false, false, false).unwrap();
        assert_eq!(info.make.as_deref(), Some("SON"));
        assert_eq!(info.orientation, Some(6));
        assert_eq!(info.f_number.as_deref(), Some("f/2.8"));
        assert_eq!(info.exposure_time.as_deref(), Some("1/250 s"));
        assert_eq!(fmt_shutter(2.0).as_deref(), Some("2 s"));
        assert_eq!(num(4.0, 1), "4");
    }
}
