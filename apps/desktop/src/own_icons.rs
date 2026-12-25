//! The user's own icons for sessions and folders (SESS-127). A picture file is read once, when the user adds it:
//! MyXterm keeps a small copy (at most 64 x 64, PNG) in the `icons` folder of its data folder, and only that copy is
//! ever drawn. The original may be moved or deleted, and a portable copy takes its icons along.
//!
//! A copy is named `own-<number> <name>.png`. The number is made from the pixels ([`OwnIcon`]), so adding the same
//! picture again gives the same icon.

use crate::list_picker::{ListPicker, PickItem};
use gpui::{App, AppContext, Entity, RenderImage, SharedString, SvgRenderer, Task};
use image::{ImageFormat, RgbaImage};
use myxterm_l10n::tr;
use myxterm_sessions::icon::OwnIcon;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

/// The copy's largest side: 16 logical pixels at 400 %.
const SIDE: u32 = 64;
/// The largest file read when an icon is added, and the largest side of the picture in it.
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
/// How many copies are listed, and how large one can be (a 64 x 64 PNG is far smaller).
const MAX_ICONS: usize = 1000;
const MAX_COPY: u64 = 64 * 1024;
/// The longest name, in characters.
const MAX_NAME: usize = 40;

/// The id of the list's row that adds a picture; no icon can have it.
pub const ADD_ID: &str = "+own";

struct Own {
    name: SharedString,
    file: PathBuf,
    picture: RgbaImage,
    /// The picture as it is drawn, by its size in device pixels.
    drawn: HashMap<u32, Arc<RenderImage>>,
}

#[derive(Default)]
struct Library {
    icons: BTreeMap<OwnIcon, Own>,
    /// Ids that were looked for and not found: another MyXterm may have added them, so the folder is read once more
    /// for each, not for every frame.
    missed: HashSet<OwnIcon>,
}

fn library() -> MutexGuard<'static, Library> {
    static LIBRARY: LazyLock<Mutex<Library>> = LazyLock::new(Mutex::default);
    LIBRARY.lock().unwrap_or_else(|p| p.into_inner())
}

/// The folder of the copies (it may not exist). The demo never shows or changes the user's own.
fn folder() -> Option<PathBuf> {
    if std::env::var_os("MYXTERM_DEMO").is_some() {
        return Some(
            std::env::temp_dir().join(format!("myxterm-demo-icons-{}", std::process::id())),
        );
    }
    myxterm_sessions::data_dir().map(|d| d.join("icons"))
}

/// Reads the folder: at the start, and when a list of icons opens (another MyXterm may have changed it).
pub fn load() {
    if let Some(dir) = folder() {
        library().read(&dir);
    }
}

impl Library {
    /// Takes in the copies in `dir` that aren't known yet and forgets those that are gone.
    fn read(&mut self, dir: &Path) {
        let mut there = HashSet::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Some((icon, name)) = e.file_name().to_str().and_then(parse_file_name) else {
                continue;
            };
            if there.len() >= MAX_ICONS {
                break;
            }
            if self.icons.contains_key(&icon) {
                there.insert(icon);
                continue;
            }
            let Some(picture) = read_copy(&e.path()) else {
                continue;
            };
            there.insert(icon);
            let own = Own {
                name: name.into(),
                file: e.path(),
                picture,
                drawn: HashMap::new(),
            };
            self.icons.insert(icon, own);
        }
        self.icons.retain(|i, _| there.contains(i));
        self.missed.clear();
    }

    fn get(&mut self, icon: OwnIcon) -> Option<&mut Own> {
        if !self.icons.contains_key(&icon) && !self.missed.contains(&icon) {
            let mut missed = std::mem::take(&mut self.missed);
            if let Some(dir) = folder() {
                self.read(&dir);
            }
            missed.insert(icon);
            self.missed = missed;
        }
        self.icons.get_mut(&icon)
    }
}

/// `own-0123456789abcdef Proxmox.png` → the icon and "Proxmox".
fn parse_file_name(file: &str) -> Option<(OwnIcon, String)> {
    let stem = file.strip_suffix(".png")?;
    let (id, name) = stem.split_once(' ').unwrap_or((stem, ""));
    Some((OwnIcon::parse(id)?, clean_name(name)))
}

/// A name that is safe in a file name on every system.
fn clean_name(name: &str) -> String {
    let bad = |c: char| c.is_control() || "<>:\"/\\|?*".contains(c);
    let name = name.replace(bad, " ");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = name.chars().take(MAX_NAME).collect();
    short.trim_end().to_string()
}

fn read_copy(file: &Path) -> Option<RgbaImage> {
    // symlink_metadata: a link is left out, never followed.
    let m = std::fs::symlink_metadata(file).ok()?;
    if !m.is_file() || m.len() > MAX_COPY {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    let picture = decode(&bytes, ImageFormat::Png, SIDE)?;
    Some(picture)
}

fn decode(bytes: &[u8], format: ImageFormat, max_side: u32) -> Option<RgbaImage> {
    use image::ImageDecoder;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let turned = decoder.orientation().ok();
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    Some(picture.into_rgba8())
}

/// The picture in `bytes`, whatever the file is called, or why it can't be an icon.
fn picture(bytes: &[u8], svg: &SvgRenderer) -> Result<RgbaImage, &'static str> {
    let damaged = || tr!("the file is damaged");
    let picture = match image::guess_format(bytes) {
        Ok(f @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Ico | ImageFormat::Bmp)) => {
            let reader = image::ImageReader::with_format(Cursor::new(bytes), f);
            let (w, h) = reader.into_dimensions().unwrap_or_default();
            if w.max(h) > MAX_SIDE {
                return Err(tr!("it is more than 8192 pixels wide or high"));
            }
            let odd_ico = || (f == ImageFormat::Ico).then(|| ico_pngs(bytes)).flatten();
            decode(bytes, f, MAX_SIDE)
                .or_else(odd_ico)
                .ok_or_else(damaged)?
        }
        _ if !std::str::from_utf8(bytes).is_ok_and(|t| t.contains("<svg")) => {
            return Err(tr!("it has to be a PNG, JPG, ICO, BMP or SVG file"));
        }
        _ => svg_picture(bytes, svg).ok_or_else(damaged)?,
    };
    // An icon like that would look like a missing one.
    match picture.pixels().any(|p| p.0[3] > 0) {
        true => Ok(picture),
        false => Err(tr!("there is nothing to see in it")),
    }
}

/// The largest PNG in an ICO file. The `image` crate takes only those with an alpha channel; Windows takes all.
fn ico_pngs(ico: &[u8]) -> Option<RgbaImage> {
    let entries = ico.get(6..)?.as_chunks::<16>().0;
    let number = |b: &[u8]| Some(u32::from_le_bytes(b.try_into().ok()?) as usize);
    let png = |e: &[u8; 16]| {
        let (len, at) = (number(&e[8..12])?, number(&e[12..16])?);
        decode(
            ico.get(at..at.checked_add(len)?)?,
            ImageFormat::Png,
            MAX_SIDE,
        )
    };
    let count = u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]);
    let pngs = entries
        .iter()
        .take(usize::from(count.min(64)))
        .filter_map(png);
    pngs.max_by_key(RgbaImage::width)
}

fn svg_picture(bytes: &[u8], svg: &SvgRenderer) -> Option<RgbaImage> {
    let drawing = svg.parse_svg(bytes).ok()?;
    // As wide as the copy; the height follows (up to a limit in GPUI). A very flat one would have none: larger then.
    let drawn = [SIDE, 16 * SIDE].into_iter().find_map(|side| {
        let side = gpui::DevicePixels(side as i32);
        let size = gpui::SvgSize::Size(gpui::size(side, side));
        svg.render_parsed(&drawing, size).ok()
    })?;
    let (w, h) = (drawn.size(0).width.0, drawn.size(0).height.0);
    let mut rgba = drawn.as_bytes(0)?.to_vec();
    swap_red_and_blue(&mut rgba);
    RgbaImage::from_raw(w.try_into().ok()?, h.try_into().ok()?, rgba)
}

/// GPUI's images are BGRA.
fn swap_red_and_blue(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}

/// `picture` with colours that count as much as they are seen; otherwise clear pixels leave a dark edge. A large one is
/// averaged down to a size that is still far above an icon's, which keeps a photo from taking a gigabyte.
fn seen(picture: &RgbaImage) -> image::Rgba32FImage {
    const ENOUGH: u32 = 16 * SIDE;
    let (w, h) = picture.dimensions();
    let block = w.max(h).div_ceil(ENOUGH).max(1);
    image::Rgba32FImage::from_fn(w.div_ceil(block), h.div_ceil(block), |x, y| {
        let (left, top) = (x * block, y * block);
        let (right, bottom) = ((left + block).min(w), (top + block).min(h));
        let mut sum = [0.0; 4];
        for (y, x) in (top..bottom).flat_map(|y| (left..right).map(move |x| (y, x))) {
            let [r, g, b, a] = picture.get_pixel(x, y).0.map(|v| f32::from(v) / 255.0);
            for (sum, v) in sum.iter_mut().zip([r * a, g * a, b * a, a]) {
                *sum += v;
            }
        }
        let n = ((right - left) * (bottom - top)) as f32;
        image::Rgba(sum.map(|v| v / n))
    })
}

/// `picture` as large as fits into `side` x `side`, in the middle of a clear square.
fn square(picture: &RgbaImage, side: u32) -> RgbaImage {
    use image::{Rgba, imageops};
    let (w, h) = picture.dimensions();
    let mut out = RgbaImage::new(side, side);
    if w == 0 || h == 0 {
        return out;
    }
    if (w, h) == (side, side) {
        return picture.clone();
    }
    let scale = f64::from(side) / f64::from(w.max(h));
    let fit = |n: u32| ((f64::from(n) * scale).round() as u32).clamp(1, side);
    let filter = imageops::FilterType::CatmullRom;
    let small = imageops::resize(&seen(picture), fit(w), fit(h), filter);
    let (left, top) = ((side - small.width()) / 2, (side - small.height()) / 2);
    for (x, y, p) in small.enumerate_pixels() {
        let [r, g, b, a] = p.0;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let plain = |v: f32| if a > 0.0 { byte(v / a) } else { 0 };
        out.put_pixel(
            left + x,
            top + y,
            Rgba([plain(r), plain(g), plain(b), byte(a)]),
        );
    }
    out
}

fn number(picture: &RgbaImage) -> OwnIcon {
    let mut h = Sha256::new();
    h.update(picture.width().to_le_bytes());
    h.update(picture.as_raw());
    let hash = h.finalize();
    let mut first = [0; 8];
    first.copy_from_slice(&hash[..8]);
    OwnIcon(u64::from_be_bytes(first))
}

/// Adds the picture in `file` and returns its icon, or why that didn't work.
pub fn add_file(file: &Path, svg: &SvgRenderer) -> Result<OwnIcon, String> {
    let failed = |why: String| tr!("Can't use this picture as an icon: {why}.", why = why);
    let unreadable = |e: std::io::Error| failed(e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(failed(tr!("the file is larger than 16 MB").into()));
    }
    let picture = picture(&bytes, svg).map_err(|why| failed(why.into()))?;
    drop(bytes);
    let side = picture.width().max(picture.height()).min(SIDE);
    let picture = square(&picture, side);
    let icon = number(&picture);
    let name = clean_name(&file.file_stem().unwrap_or_default().to_string_lossy());
    let dir = folder().ok_or_else(|| failed(tr!("there is no data folder").into()))?;

    let mut library = library();
    library.read(&dir);
    if library.icons.contains_key(&icon) {
        return Ok(icon);
    }
    if library.icons.len() >= MAX_ICONS {
        return Err(failed(tr!("there are 1000 icons already").into()));
    }
    let copy = write_copy(&dir, icon, &name, &picture).map_err(unreadable)?;
    let own = Own {
        name: name.into(),
        file: copy,
        picture,
        drawn: HashMap::new(),
    };
    library.icons.insert(icon, own);
    Ok(icon)
}

/// Writes the copy in one step: a half written file never has an icon's name.
fn write_copy(
    dir: &Path,
    icon: OwnIcon,
    name: &str,
    picture: &RgbaImage,
) -> std::io::Result<PathBuf> {
    let mut png = Cursor::new(Vec::new());
    picture
        .write_to(&mut png, ImageFormat::Png)
        .map_err(std::io::Error::other)?;
    std::fs::create_dir_all(dir)?;
    let id = icon.id();
    let copy = dir.join(format!("{} {name}", id).trim_end().to_string() + ".png");
    let part = dir.join(format!("{id}.{}.part", std::process::id()));
    let written =
        std::fs::write(&part, png.into_inner()).and_then(|()| std::fs::rename(&part, &copy));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written.map(|()| copy)
}

/// Deletes MyXterm's copy. Sessions and folders with this icon show their default one again, and get it back when
/// the same picture is added once more.
pub fn remove(icon: OwnIcon) -> Result<(), String> {
    let mut library = library();
    let Some(own) = library.icons.get(&icon) else {
        return Ok(());
    };
    match std::fs::remove_file(&own.file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(tr!("Can't remove the icon: {why}.", why = e))
        }
        _ => {
            library.icons.remove(&icon);
            Ok(())
        }
    }
}

/// Whether there is a copy to draw.
pub fn known(icon: OwnIcon) -> bool {
    library().get(icon).is_some()
}

/// The name the picture was added with.
pub fn name(icon: OwnIcon) -> Option<SharedString> {
    let name = library().get(icon)?.name.clone();
    Some(if name.is_empty() {
        tr!("Own icon").into()
    } else {
        name
    })
}

/// The picture for `side` device pixels, scaled once for each size: drawing it needs no scaling then.
pub fn drawn(icon: OwnIcon, side: u32) -> Option<Arc<RenderImage>> {
    let side = side.clamp(1, 4 * SIDE);
    let mut library = library();
    let own = library.get(icon)?;
    if let Some(image) = own.drawn.get(&side) {
        return Some(image.clone());
    }
    let mut picture = square(&own.picture, side);
    swap_red_and_blue(&mut picture);
    let image = Arc::new(RenderImage::new([image::Frame::new(picture)]));
    own.drawn.insert(side, image.clone());
    Some(image)
}

/// `items` (the default first, then the built-in icons) with the row that adds a picture as the second one, where it
/// is seen without scrolling, and the user's own icons at the end.
pub fn with_own(mut items: Vec<PickItem>) -> Vec<PickItem> {
    let row = |id: SharedString, label: SharedString, icon: crate::session_icons::Glyph| PickItem {
        id,
        label,
        detail: None,
        swatch: None,
        font: None,
        icon: Some(icon),
        words: None,
    };
    let mut add = row(
        ADD_ID.into(),
        tr!("Add your own\u{2026}").into(),
        "plus".into(),
    );
    add.words = Some("add own picture image file png jpg ico svg custom".into()); // l10n: not-ui search words
    items.insert(1.min(items.len()), add);
    load();
    let icons: Vec<OwnIcon> = library().icons.keys().copied().collect();
    let mut own: Vec<(String, PickItem)> = icons
        .into_iter()
        .filter_map(|i| {
            let name = name(i)?;
            Some((name.to_lowercase(), row(i.id().into(), name, i.into())))
        })
        .collect();
    own.sort_by(|a, b| (&a.0, &a.1.id).cmp(&(&b.0, &b.1.id)));
    items.extend(own.into_iter().map(|(_, item)| item));
    items
}

/// The list "Icon": the built-in icons in `items`, and the user's own.
pub fn picker(items: Vec<PickItem>, current: String, cx: &mut App) -> Entity<ListPicker> {
    let items = with_own(items);
    let own = removable(&items);
    cx.new(|cx| {
        let name = tr!(ctx = "list name", "Icon");
        let mut picker = ListPicker::new(name, items, current.into(), true, cx);
        picker.set_removable(own);
        picker
    })
}

fn removable(items: &[PickItem]) -> HashSet<SharedString> {
    let own = items.iter().filter(|it| OwnIcon::parse(&it.id).is_some());
    own.map(|it| it.id.clone()).collect()
}

/// Removes the own icon `id` and its row from the open list; the list says so if that didn't work. Returns whether
/// the icon is gone.
pub fn remove_from(picker: &Entity<ListPicker>, id: &str, cx: &mut App) -> bool {
    let Some(icon) = OwnIcon::parse(id) else {
        return false;
    };
    let failed = remove(icon).err();
    let gone = failed.is_none();
    picker.update(cx, |p, cx| {
        if gone {
            p.drop_row(id, cx);
        }
        p.set_status(failed.map(Into::into), cx);
    });
    gone
}

/// The system's file dialog, then the chosen picture as an icon. `None`: nothing was chosen.
pub fn choose(cx: &mut App) -> Task<Option<Result<OwnIcon, String>>> {
    let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr!("Use as icon").into()),
    });
    let svg = cx.svg_renderer();
    cx.spawn(async move |cx| {
        let file = match chosen.await {
            Ok(Ok(Some(files))) => files.into_iter().next()?,
            Ok(Ok(None)) => return None,
            _ => return Some(Err(tr!("This system has no file picker.").into())),
        };
        let added = cx.background_spawn(async move { add_file(&file, &svg) });
        Some(added.await)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([200, 30, 40, 255]);

    fn svg() -> SvgRenderer {
        SvgRenderer::new(Arc::new(crate::assets::Assets))
    }

    /// A picture of one colour, in the format its name says.
    fn bytes(name: &str, w: u32, h: u32, colour: [u8; 4]) -> Vec<u8> {
        let picture = image::DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba(colour)));
        let format = ImageFormat::from_path(name).expect("a format");
        let mut out = Cursor::new(Vec::new());
        match format {
            ImageFormat::Jpeg => picture.into_rgb8().write_to(&mut out, format),
            _ => picture.write_to(&mut out, format),
        }
        .expect("written");
        out.into_inner()
    }

    /// The same as a file. Only for tests in a throw-away profile.
    pub(crate) fn file(name: &str, w: u32, h: u32, colour: [u8; 4]) -> PathBuf {
        let dir = myxterm_sessions::data_dir()
            .expect("folder")
            .join("pictures");
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join(name), bytes(name, w, h, colour)).expect("write");
        dir.join(name)
    }

    fn near(a: Rgba<u8>, b: Rgba<u8>) -> bool {
        a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 4)
    }

    #[test]
    fn every_format_is_read_by_its_content() {
        for name in ["a.png", "a.jpg", "a.ico", "a.bmp"] {
            let bytes = bytes(name, 100, 50, RED.0);
            let picture = picture(&bytes, &svg()).expect(name);
            assert_eq!(picture.dimensions(), (100, 50), "{name}");
            assert!(near(*picture.get_pixel(50, 25), RED), "{name}");
        }
        let drawing = r##"<?xml version="1.0"?>
            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20">
            <rect width="10" height="10" fill="#c81e28"/></svg>"##;
        let picture = picture(drawing.as_bytes(), &svg()).expect("svg");
        assert_eq!(picture.dimensions(), (64, 128));
        assert!(near(*picture.get_pixel(32, 30), RED), "red and blue");
        assert_eq!(picture.get_pixel(32, 100).0[3], 0, "clear below");
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        let png = bytes("cut.png", 40, 40, RED.0);
        let clear = bytes("clear.png", 40, 40, [0; 4]);
        // A PNG that says it is 60000 pixels wide.
        let mut wide = png.clone();
        wide[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        let odd: [&[u8]; 9] = [
            b"",
            b"hello",
            &png[..png.len() / 2],
            &png[..8],
            &wide,
            &clear,
            b"<svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"/>"#,
            b"\x1f\x8b<svg",
        ];
        for (i, bytes) in odd.into_iter().enumerate() {
            assert!(picture(bytes, &svg()).is_err(), "{i}");
        }
    }

    #[test]
    fn a_refused_file_is_refused_for_its_own_reason() {
        let why = |bytes: &[u8]| picture(bytes, &svg()).expect_err("refused");
        let png = bytes("a.png", 40, 40, RED.0);
        assert!(why(&png[..png.len() / 2]).contains("damaged"));
        assert!(why(&bytes("wide.bmp", 9000, 1, RED.0)).contains("8192"));
        assert!(why(&bytes("clear.png", 40, 40, [0; 4])).contains("nothing to see"));
        assert!(why(b"hello").contains("PNG"));
        // A very flat drawing is a picture.
        let flat = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 5">
            <rect width="400" height="5" fill="#c81e28"/></svg>"##;
        assert!(picture(flat, &svg()).is_ok());
    }

    #[test]
    fn an_ico_can_hold_pngs_without_alpha() {
        let png = |side: u32| {
            let picture = image::RgbImage::from_pixel(side, side, image::Rgb([200, 30, 40]));
            let mut out = Cursor::new(Vec::new());
            picture.write_to(&mut out, ImageFormat::Png).expect("png");
            out.into_inner()
        };
        let pngs = [png(16), png(48)];
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        let mut at = 6 + 2 * 16;
        for (side, png) in [16u8, 48].into_iter().zip(&pngs) {
            ico.extend([side, side, 0, 0, 1, 0, 24, 0]);
            ico.extend((png.len() as u32).to_le_bytes());
            ico.extend((at as u32).to_le_bytes());
            at += png.len();
        }
        ico.extend(pngs.concat());
        let picture = picture(&ico, &svg()).expect("read");
        assert_eq!(picture.dimensions(), (48, 48));
        assert_eq!(*picture.get_pixel(20, 20), RED);
        assert!(super::picture(&ico[..60], &svg()).is_err());
    }

    #[test]
    fn a_large_picture_is_averaged_first() {
        let half = |x: u32, _| if x < 3000 { RED } else { Rgba([0, 0, 0, 0]) };
        let picture = RgbaImage::from_fn(6000, 1500, half);
        let seen = seen(&picture);
        assert_eq!(seen.dimensions(), (1000, 250));
        let small = square(&picture, 64);
        assert_eq!(*small.get_pixel(10, 32), RED);
        assert_eq!(small.get_pixel(50, 32).0[3], 0);
        assert_eq!(small.get_pixel(10, 10).0[3], 0);
    }

    #[test]
    fn a_picture_keeps_its_shape_and_its_edge() {
        let wide = square(&RgbaImage::from_pixel(100, 50, RED), 20);
        assert_eq!(wide.dimensions(), (20, 20));
        assert_eq!(wide.get_pixel(10, 2).0[3], 0, "clear above");
        assert_eq!(*wide.get_pixel(10, 10), RED);
        assert_eq!(wide.get_pixel(10, 17).0[3], 0, "clear below");
        let line = square(&RgbaImage::from_pixel(4000, 1, RED), 16);
        assert_eq!(line.pixels().filter(|p| p.0[3] > 0).count(), 16);
        // Red beside clear black: what is half seen is still red, not dark.
        let half = RgbaImage::from_fn(64, 64, |x, _| if x < 31 { RED } else { Rgba([0; 4]) });
        for p in square(&half, 16).pixels().filter(|p| p.0[3] > 20) {
            assert!(p.0[0].abs_diff(RED.0[0]) <= 8, "{p:?}");
        }
    }

    #[test]
    fn names_are_safe_and_come_back() {
        for (name, clean) in [
            ("Proxmox", "Proxmox"),
            ("  my   icon ", "my icon"),
            ("../../etc", ".. .. etc"),
            ("a:b*c?\u{7}\n", "a b c"),
            ("K\u{fc}che-1_(2)", "K\u{fc}che-1_(2)"),
            ("AT&T, Bu\u{308}ro!", "AT&T, Bu\u{308}ro!"),
            ("\u{939}\u{93f}\u{928}", "\u{939}\u{93f}\u{928}"),
            ("", ""),
        ] {
            assert_eq!(clean_name(name), clean);
        }
        assert_eq!(clean_name(&"x".repeat(500)).len(), MAX_NAME);
        let icon = OwnIcon(0xabc);
        let of = |s: &str| parse_file_name(s);
        assert_eq!(
            of("own-0000000000000abc my icon.png"),
            Some((icon, "my icon".into()))
        );
        assert_eq!(of("own-0000000000000abc.png"), Some((icon, "".into())));
        for other in ["icon.png", "own-abc.png", "own-0000000000000abc.12.part"] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn copies_are_added_once_drawn_and_removed() {
        crate::workspace::hosts_ui_tests::in_profile("own_icons::tests::copies_child");
    }

    #[test]
    #[ignore = "runs in a throw-away profile, started by copies_are_added_once_drawn_and_removed"]
    fn copies_child() {
        let dir = folder().expect("folder");
        let copies = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let source = file("Proxmox.png", 200, 200, RED.0);
        let icon = add_file(&source, &svg()).expect("added");
        assert_eq!(copies(), [format!("{} Proxmox.png", icon.id())]);
        // The same picture under another name is the same icon.
        let again = file("other.png", 200, 200, RED.0);
        assert_eq!(add_file(&again, &svg()), Ok(icon));
        assert_eq!(copies().len(), 1);
        // The original isn't needed any more, and a new start finds the copy.
        std::fs::remove_file(&source).expect("delete the original");
        *library() = Library::default();
        assert_eq!(name(icon).as_deref(), Some("Proxmox"));
        for side in [16, 28, 32, 64] {
            let image = drawn(icon, side).expect("drawn");
            assert_eq!(image.size(0).width.0, side as i32);
            let [b, g, r, a] = image.as_bytes(0).expect("pixels")[..4] else {
                panic!("four bytes")
            };
            assert!(near(Rgba([r, g, b, a]), RED), "{side}");
        }
        // Another MyXterm adds one: it is found when a session asks for it.
        let blue = add_file(&file("blue.png", 16, 16, [0, 0, 255, 255]), &svg()).expect("blue");
        library().icons.remove(&blue);
        assert!(known(blue));
        // One that isn't there is looked for once, and is found after it was added.
        let green = number(&RgbaImage::from_pixel(16, 16, Rgba([0, 255, 0, 255])));
        assert!(!known(green) && !known(green));
        let added = add_file(&file("green.png", 16, 16, [0, 255, 0, 255]), &svg());
        assert_eq!(added, Ok(green));
        assert!(known(green));
        // Files that aren't copies are left alone and never listed; a broken copy isn't drawn.
        std::fs::write(dir.join("notes.txt"), "mine").expect("write");
        let broken = OwnIcon(7);
        std::fs::write(dir.join(format!("{}.png", broken.id())), "x").expect("write");
        load();
        assert!(!known(broken));
        let listed: Vec<String> = with_own(Vec::new())
            .into_iter()
            .map(|it| it.label.to_string())
            .collect();
        assert_eq!(listed, ["Add your own\u{2026}", "blue", "green", "Proxmox"]);
        // Removing takes only the copy of this icon.
        remove(icon).expect("removed");
        assert!(!known(icon));
        assert_eq!(copies().len(), 4);
        remove(icon).expect("a second time changes nothing");
        // Something that is no picture is refused with the reason, and leaves nothing behind.
        std::fs::write(&source, "text").expect("write");
        let why = add_file(&source, &svg()).expect_err("refused");
        assert!(why.contains("PNG"), "{why}");
        assert!(add_file(Path::new("/nothing/here.png"), &svg()).is_err());
        assert_eq!(copies().len(), 4);
    }
}
