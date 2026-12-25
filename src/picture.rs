//! 画像の差分のために、画像を読んで画面に出せる大きさにする（UI に依存しない）。
//!
//! リポジトリにある画像は、誰が作ったものか分からない。大きすぎるものは開く前に断り、壊れた
//! ものや時間のかかりすぎるものは、アプリを道連れにせずに理由だけを返す。

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, RgbaImage, imageops};
use resvg::{tiny_skia, usvg};

/// 開くファイルの大きさの上限。
pub const MAX_BYTES: u64 = 64 << 20;
/// 開く画像の画素数の上限。1 画素 4 バイトで 160 MB になる
pub const MAX_PIXELS: u64 = 40_000_000;
/// 読む間に使ってよいメモリ。16 ビットの画像は 1 画素 8 バイトになる
const MAX_ALLOC: u64 = 400 << 20;
/// 画面に出す画像の、長いほうの辺
const MAX_EDGE: u32 = 1600;
/// SVG は文字なので、上限を小さくする
const MAX_SVG_BYTES: usize = 4 << 20;
const MAX_SVG_NODES: u32 = 100_000;
const MAX_SVG_DEPTH: u32 = 200;
/// 描くのをあきらめるまでの時間
const LIMIT: Duration = Duration::from_secs(15);

/// 画像として開いてみる拡張子。
const EXTENSIONS: [&str; 12] = [
    "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "ico", "tif", "tiff", "svg", "apng",
];

/// 画面に出せる形にした画像。
pub struct Picture {
    /// もとの大きさ
    pub width: u32,
    pub height: u32,
    /// 動く画像か（最初のコマだけを出す）
    pub animated: bool,
    /// 大きい順に、半分ずつにしたもの。画素は BGRA
    pub levels: Vec<RgbaImage>,
}

/// 出せない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// ファイルが大きすぎる
    TooHeavy,
    TooManyPixels(u32, u32),
    /// SVG の中身が多すぎる
    TooComplex,
    /// 壊れているか、決まりから外れている
    Broken,
    /// 読めない形式
    Unknown,
    /// Git LFS の印だけで、中身が手元にない
    Lfs,
    TooSlow,
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    ext.to_ascii_lowercase()
}

/// 画像として見せるファイルか。
pub fn is_picture(path: &str) -> bool {
    EXTENSIONS.contains(&extension(path).as_str())
}

/// 文字としても見られる画像か。
pub fn is_svg(path: &str) -> bool {
    extension(path) == "svg"
}

/// 画像を読む。どんな中身でも、落ちずに返る。
/// 順番を待つ間に `cancel` が立ったら、読まずに `Broken` を返す。
pub fn read(path: &str, bytes: Arc<[u8]>, cancel: &Arc<AtomicBool>) -> Result<Picture, Unreadable> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Unreadable::TooHeavy);
    }
    // 大きい画像をいくつも続けて開いても、メモリを使うのは 1 枚分にする
    static ONE: Mutex<()> = Mutex::new(());
    static ONE_SVG: Mutex<()> = Mutex::new(());
    let svg = is_svg(path);
    let cancel = cancel.clone();
    let (done, wait) = channel();
    let work = move || {
        let lock = if svg { &ONE_SVG } else { &ONE };
        let _one = lock.lock().unwrap_or_else(|e| e.into_inner());
        let read = || {
            if cancel.load(Ordering::Relaxed) {
                Err(Unreadable::Broken)
            } else if svg {
                draw_svg(&bytes)
            } else {
                decode(&bytes)
            }
        };
        let result = catch_unwind(AssertUnwindSafe(read));
        let _ = done.send(result.unwrap_or(Err(Unreadable::Broken)));
    };
    // 入れ子の深い SVG で、スタックがあふれないようにする
    let thread = std::thread::Builder::new()
        .name("picture".into())
        .stack_size(64 << 20)
        .spawn(work);
    if thread.is_err() {
        return Err(Unreadable::Broken);
    }
    match wait.recv_timeout(LIMIT) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(Unreadable::TooSlow),
        Err(RecvTimeoutError::Disconnected) => Err(Unreadable::Broken),
    }
}

fn check_size(width: u32, height: u32) -> Result<(), Unreadable> {
    if width == 0 || height == 0 {
        return Err(Unreadable::Broken);
    }
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Unreadable::TooManyPixels(width, height));
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Picture, Unreadable> {
    let format = image::guess_format(bytes).map_err(|_| Unreadable::Unknown)?;
    use ImageFormat::*;
    if !matches!(format, Png | Jpeg | Gif | WebP | Bmp | Ico | Tiff) {
        return Err(Unreadable::Unknown);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let why = |e: image::ImageError| match e {
        image::ImageError::Limits(_) => Unreadable::TooHeavy,
        image::ImageError::Unsupported(_) => Unreadable::Unknown,
        _ => Unreadable::Broken,
    };
    // 画素を読む前に、大きさだけを見る
    let mut decoder = reader.into_decoder().map_err(why)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    if decoder.total_bytes() > MAX_ALLOC {
        return Err(Unreadable::TooHeavy);
    }
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let full = DynamicImage::from_decoder(decoder).map_err(why)?;
    let mut small = shrink(full);
    let sideways = matches!(
        turned,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    if turned != Orientation::NoTransforms {
        let mut image = DynamicImage::ImageRgba8(small);
        image.apply_orientation(turned);
        small = image.into_rgba8();
    }
    let (width, height) = if sideways {
        (height, width)
    } else {
        (width, height)
    };
    Ok(Picture {
        width,
        height,
        animated: is_animated(bytes, format),
        levels: levels(small),
    })
}

/// 画面に出す大きさまで縮める。
fn shrink(full: DynamicImage) -> RgbaImage {
    let has_alpha = full.color().has_alpha();
    let fit = |w: u32, h: u32| {
        let scale = f64::from(MAX_EDGE) / f64::from(w.max(h));
        let to = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
        (scale < 1.0).then(|| (to(w), to(h)))
    };
    match fit(full.width(), full.height()) {
        None => full.into_rgba8(),
        Some((w, h)) if !has_alpha => full.thumbnail_exact(w, h).into_rgba8(),
        Some((w, h)) => shrink_clear(full.into_rgba8(), w, h),
    }
}

/// 透けた所のある画像を縮める。見えない画素の色が、縁ににじまないようにする。
fn shrink_clear(mut image: RgbaImage, w: u32, h: u32) -> RgbaImage {
    for p in image.pixels_mut() {
        let a = u16::from(p[3]);
        (0..3).for_each(|i| p[i] = ((u16::from(p[i]) * a + 127) / 255) as u8);
    }
    let mut small = imageops::thumbnail(&image, w, h);
    small.pixels_mut().for_each(|p| restore(&mut p.0));
    small
}

/// 透明度を掛けた色を、もとに戻す。
fn restore(p: &mut [u8; 4]) {
    let a = u16::from(p[3]);
    if a > 0 && a < 255 {
        (0..3).for_each(|i| p[i] = ((u16::from(p[i]) * 255 + a / 2) / a).min(255) as u8);
    }
}

/// 小さく出すときに粗く見えないよう、半分ずつにしたものも作る。
fn levels(first: RgbaImage) -> Vec<RgbaImage> {
    let mut all = vec![first];
    while let Some(last) = all.last().filter(|i| i.width().max(i.height()) > 400) {
        let (w, h) = (last.width().div_ceil(2), last.height().div_ceil(2));
        let half = shrink_clear(last.clone(), w, h);
        all.push(half);
    }
    for p in all.iter_mut().flat_map(|i| i.pixels_mut()) {
        p.0.swap(0, 2);
    }
    all
}

/// 2 コマ目があるか。中身は読まず、印だけを見る。
fn is_animated(bytes: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::WebP => {
            bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|f| f & 2 != 0)
        }
        ImageFormat::Png => {
            // 動く PNG の印（acTL）は、画素（IDAT）より前にある
            let mut at = 8;
            while let Some(head) = bytes.get(at..at + 8) {
                match &head[4..] {
                    b"acTL" => return true,
                    b"IDAT" => return false,
                    _ => {}
                }
                let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
                at = at.saturating_add(len).saturating_add(12);
            }
            false
        }
        ImageFormat::Gif => gif_frames(bytes).unwrap_or(0) > 1,
        _ => false,
    }
}

/// GIF のコマの数。2 まで数える。
fn gif_frames(bytes: &[u8]) -> Option<usize> {
    let table = |flags: u8| {
        if flags & 0x80 != 0 {
            3 << ((flags & 7) + 1)
        } else {
            0
        }
    };
    let mut at = 13 + table(*bytes.get(10)?);
    let mut frames = 0;
    loop {
        match bytes.get(at)? {
            0x21 => at += 2,
            0x2c => {
                frames += 1;
                if frames > 1 {
                    return Some(frames);
                }
                at += 11 + table(*bytes.get(at + 9)?);
            }
            _ => return Some(frames),
        }
        // 長さの付いたかたまりが、0 まで続く
        loop {
            let len = usize::from(*bytes.get(at)?);
            at += 1 + len;
            if len == 0 {
                break;
            }
        }
    }
}

/// SVG を描く。スクリプトは動かず、ほかのファイルやネットワークも読まない。
fn draw_svg(bytes: &[u8]) -> Result<Picture, Unreadable> {
    if bytes.len() > MAX_SVG_BYTES {
        return Err(Unreadable::TooHeavy);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Unreadable::Broken)?;
    let text = text.trim_start_matches('\u{feff}');
    let parsing = usvg::roxmltree::ParsingOptions {
        // Illustrator などが書く DTD は読む。外のファイルを指すものは、もともと読まれない
        allow_dtd: true,
        nodes_limit: MAX_SVG_NODES,
        ..Default::default()
    };
    let doc =
        usvg::roxmltree::Document::parse_with_options(text, parsing).map_err(|e| match e {
            usvg::roxmltree::Error::NodesLimitReached => Unreadable::TooComplex,
            _ => Unreadable::Broken,
        })?;
    if too_deep(&doc) {
        return Err(Unreadable::TooComplex);
    }
    let tree = usvg::Tree::from_xmltree(&doc, &svg_options(text)).map_err(|e| match e {
        usvg::Error::ElementsLimitReached => Unreadable::TooComplex,
        _ => Unreadable::Broken,
    })?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    let whole = |n: f32| (n.round() as u32).max(1);
    // 描く大きさはここで決めるので、書いてある大きさがどれだけ大きくても、使うメモリは変わらない
    let scale = (MAX_EDGE as f32 / w.max(h)).min(2.0);
    let (to_w, to_h) = (whole(w * scale), whole(h * scale));
    let mut canvas = tiny_skia::Pixmap::new(to_w, to_h).ok_or(Unreadable::Broken)?;
    let fit = tiny_skia::Transform::from_scale(to_w as f32 / w, to_h as f32 / h);
    resvg::render(&tree, fit, &mut canvas.as_mut());
    let mut image = RgbaImage::from_raw(to_w, to_h, canvas.take()).ok_or(Unreadable::Broken)?;
    image.pixels_mut().for_each(|p| restore(&mut p.0));
    Ok(Picture {
        width: whole(w),
        height: whole(h),
        animated: false,
        levels: levels(image),
    })
}

fn too_deep(doc: &usvg::roxmltree::Document<'_>) -> bool {
    let mut depth = 0;
    let mut node = doc.root();
    loop {
        if let Some(child) = node.first_child() {
            depth += 1;
            if depth > MAX_SVG_DEPTH {
                return true;
            }
            node = child;
            continue;
        }
        loop {
            if let Some(next) = node.next_sibling() {
                node = next;
                break;
            }
            match node.parent() {
                Some(parent) => node = parent,
                None => return false,
            }
            depth -= 1;
        }
    }
}

fn svg_options(text: &str) -> usvg::Options<'static> {
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    });
    // 中に埋め込まれた画像の、画素数の合計
    let pixels = AtomicU64::new(0);
    let embedded = move |_mime: &str, data: Arc<Vec<u8>>, _: &usvg::Options<'_>| {
        let format = image::guess_format(&data).ok()?;
        let reader = ImageReader::with_format(Cursor::new(data.as_slice()), format);
        let (w, h) = reader.into_dimensions().ok()?;
        let n = u64::from(w) * u64::from(h);
        if pixels.fetch_add(n, Ordering::Relaxed).saturating_add(n) > MAX_PIXELS {
            return None;
        }
        match format {
            ImageFormat::Png => Some(usvg::ImageKind::PNG(data)),
            ImageFormat::Jpeg => Some(usvg::ImageKind::JPEG(data)),
            ImageFormat::Gif => Some(usvg::ImageKind::GIF(data)),
            ImageFormat::WebP => Some(usvg::ImageKind::WEBP(data)),
            _ => None,
        }
    };
    let mut options = usvg::Options {
        // 既定のものは、書いてある場所のファイルを読みに行く
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(embedded),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    // 書体を集めるのは時間がかかるので、文字があるときだけにする
    if text.contains("<text") || text.contains(":text") {
        options.fontdb = FONTS.clone();
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    use image::{Rgb, RgbImage, Rgba};

    fn open(path: &str, bytes: impl Into<Vec<u8>>) -> Result<Picture, Unreadable> {
        read(path, bytes.into().into(), &Arc::default())
    }

    fn fail(path: &str, bytes: impl Into<Vec<u8>>) -> Unreadable {
        open(path, bytes).err().expect("読めてしまった")
    }

    fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// 左上が赤、ほかは青の画像。
    fn sample(w: u32, h: u32) -> DynamicImage {
        let dot = |x, y| match (x < w / 2, y < h / 2) {
            (true, true) => Rgb([255, 0, 0]),
            _ => Rgb([0, 0, 255]),
        };
        RgbImage::from_fn(w, h, dot).into()
    }

    #[test]
    fn every_format_opens() {
        use ImageFormat::*;
        for format in [Png, Jpeg, Gif, WebP, Bmp, Ico, Tiff] {
            // ICO の中の PNG は、透明度のあるものだけが決まり
            let image = match format {
                Ico => sample(40, 20).into_rgba8().into(),
                _ => sample(40, 20),
            };
            // 中身で見分けるので、名前が違っていてもよい
            let p = open("a.png", encode(&image, format)).ok().unwrap();
            assert_eq!(
                (p.width, p.height, p.animated),
                (40, 20, false),
                "{format:?}"
            );
            let [b, g, r, a] = p.levels[0].get_pixel(2, 2).0;
            assert!(r > 200 && g < 60 && b < 60 && a == 255, "{format:?}");
        }
        assert!(is_picture("a/b.PNG") && is_picture("c.svg") && !is_picture("png"));
        assert!(!is_picture("a.png/b.txt") && is_svg("x.SVG"));
    }

    #[test]
    fn large_ones_are_made_smaller() {
        let p = open("a.png", encode(&sample(4000, 1000), ImageFormat::Png));
        let p = p.ok().unwrap();
        assert_eq!((p.width, p.height), (4000, 1000));
        let sizes: Vec<_> = p.levels.iter().map(|l| l.dimensions()).collect();
        assert_eq!(sizes, [(1600, 400), (800, 200), (400, 100)]);
        // 見えない画素の色は、縁ににじまない
        let clear = |x, _| match x < 1001 {
            true => Rgba([0, 255, 0, 0]),
            false => Rgba([200, 0, 0, 255]),
        };
        let image = RgbaImage::from_fn(2000, 10, clear);
        let p = open("a.png", encode(&image.into(), ImageFormat::Png));
        let p = p.ok().unwrap();
        for px in p
            .levels
            .iter()
            .flat_map(|l| l.pixels())
            .filter(|p| p[3] > 0)
        {
            assert!(px[1] < 8 && px[2] > 190, "{px:?}");
        }
    }

    /// 大きさだけを書き換えた PNG。
    fn png_that_claims(w: u32, h: u32) -> Vec<u8> {
        let mut png = encode(&sample(8, 8), ImageFormat::Png);
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let mut crc = !0u32;
        for b in &png[12..29] {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        png
    }

    #[test]
    fn too_many_pixels_are_refused_before_reading() {
        let start = std::time::Instant::now();
        for (w, h) in [(8000, 5001), (60_000, 60_000), (50_000, 1000)] {
            let end = fail("a.png", png_that_claims(w, h));
            assert_eq!(end, Unreadable::TooManyPixels(w, h));
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        // 上限までなら読もうとする（画素が足りないので壊れている）
        assert_eq!(
            fail("a.png", png_that_claims(8000, 5000)),
            Unreadable::Broken
        );
        let heavy = vec![0; MAX_BYTES as usize + 1];
        assert_eq!(fail("a.png", heavy), Unreadable::TooHeavy);
    }

    #[test]
    fn broken_files_never_crash() {
        assert_eq!(fail("a.png", *b""), Unreadable::Unknown);
        assert_eq!(fail("a.png", *b"hello"), Unreadable::Unknown);
        assert_eq!(fail("a.svg", *b"hello"), Unreadable::Broken);
        assert_eq!(fail("a.svg", [0xff, 0xfe, 0, 1]), Unreadable::Broken);
        use ImageFormat::*;
        let mut seed = 1u32;
        for format in [Png, Jpeg, Gif, WebP, Bmp, Ico, Tiff] {
            let whole = encode(&sample(64, 48), format);
            // 途中で切れたものと、所々が書き換わったもの
            for i in 0..40 {
                let mut bad = whole.clone();
                if i % 2 == 0 {
                    bad.truncate(whole.len() * i / 40);
                } else {
                    for _ in 0..i {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        let at = (seed >> 8) as usize % bad.len();
                        bad[at] = seed as u8;
                    }
                }
                let _ = open("a.png", bad);
            }
        }
    }

    #[test]
    fn moving_pictures_are_noticed() {
        let mut out = Vec::new();
        let mut gif = image::codecs::gif::GifEncoder::new(&mut out);
        for _ in 0..2 {
            let frame = image::Frame::new(sample(10, 10).into_rgba8());
            gif.encode_frame(frame).unwrap();
        }
        drop(gif);
        assert!(open("a.gif", out).ok().unwrap().animated);
    }

    #[test]
    fn photos_stand_upright() {
        // 向き 6（右に 90 度回して見せる）の付いた JPEG
        let jpeg = encode(&sample(40, 20), ImageFormat::Jpeg);
        let exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let turned = [&jpeg[..2], exif, &jpeg[2..]].concat();
        let p = open("a.jpg", turned).ok().unwrap();
        assert_eq!((p.width, p.height), (20, 40));
        // 左上の赤は、右上に来る
        let [b, _, r, _] = p.levels[0].get_pixel(17, 3).0;
        assert!(r > 200 && b < 60);
    }

    fn svg(body: &str) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
             width=\"20\" height=\"10\">{body}</svg>"
        )
    }

    #[test]
    fn svg_is_drawn() {
        let p = open(
            "a.svg",
            svg("<rect width=\"10\" height=\"10\" fill=\"#ff0000\"/>"),
        );
        let p = p.ok().unwrap();
        assert_eq!((p.width, p.height), (20, 10));
        assert_eq!(p.levels[0].dimensions(), (40, 20));
        assert_eq!(p.levels[0].get_pixel(5, 5).0, [0, 0, 255, 255]);
        assert_eq!(p.levels[0].get_pixel(35, 5).0[3], 0);
        // とても大きいと書いてあっても、描く大きさは変わらない
        let huge = svg("<rect width=\"10\" height=\"10\"/>").replace("\"20\"", "\"900000\"");
        assert_eq!(open("a.svg", huge).ok().unwrap().levels[0].width(), 1600);
    }

    #[test]
    fn svg_reads_nothing_outside() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.png");
        std::fs::write(&secret, encode(&sample(20, 10), ImageFormat::Png)).unwrap();
        let path = secret.to_str().unwrap().replace('\\', "/");
        let inner = dir.path().join("inner.svg");
        std::fs::write(&inner, svg("<rect width=\"20\" height=\"10\"/>")).unwrap();
        let inner = inner.to_str().unwrap().replace('\\', "/");
        for body in [
            format!("<image width=\"20\" height=\"10\" xlink:href=\"{path}\"/>"),
            format!("<image width=\"20\" height=\"10\" href=\"file:///{path}\"/>"),
            format!("<image width=\"20\" height=\"10\" href=\"{inner}\"/>"),
            format!("<use href=\"{inner}#a\"/>"),
            "<image width=\"20\" height=\"10\" href=\"https://example.invalid/a.png\"/>".into(),
            "<style>@import url(https://example.invalid/a.css);</style>".into(),
            "<script>document.documentElement.innerHTML='<rect width=\"20\" height=\"10\"/>'</script>".into(),
            "<foreignObject width=\"20\" height=\"10\"><p>x</p></foreignObject>".into(),
        ] {
            let p = open("a.svg", svg(&body)).ok().unwrap();
            assert!(p.levels[0].pixels().all(|p| p[3] == 0), "{body}");
        }
        // 外の実体も読まない
        let entity = format!(
            "<!DOCTYPE svg [<!ENTITY x SYSTEM \"file:///{path}\">]>{}",
            svg("<text>&x;</text>")
        );
        let _ = open("a.svg", entity);
    }

    #[test]
    fn heavy_svg_is_refused() {
        // 入れ子で増える参照
        let mut body = String::from("<g id=\"g0\"><rect width=\"1\" height=\"1\"/></g>");
        for i in 1..12 {
            let uses = format!("<use href=\"#g{}\"/>", i - 1).repeat(10);
            body += &format!("<g id=\"g{i}\">{uses}</g>");
        }
        let start = std::time::Instant::now();
        let end = fail("a.svg", svg(&body));
        assert!(matches!(
            end,
            Unreadable::TooComplex | Unreadable::TooSlow | Unreadable::Broken
        ));
        assert!(start.elapsed() < LIMIT + Duration::from_secs(5));
        // 深い入れ子
        let deep = format!("{}{}", "<g>".repeat(50_000), "</g>".repeat(50_000));
        assert_eq!(fail("a.svg", svg(&deep)), Unreadable::TooComplex);
        // 増え続ける実体
        let mut dtd = String::from("<!DOCTYPE svg [<!ENTITY a0 \"aaaaaaaaaa\">");
        for i in 1..10 {
            let refs = format!("&a{};", i - 1).repeat(10);
            dtd += &format!("<!ENTITY a{i} \"{refs}\">");
        }
        let _ = open("a.svg", format!("{dtd}]>{}", svg("<text>&a9;</text>")));
        // 埋め込んだ画像も、画素数を見る
        let bomb = png_that_claims(60_000, 60_000);
        let bomb: String = base64(&bomb);
        let body =
            format!("<image width=\"20\" height=\"10\" href=\"data:image/png;base64,{bomb}\"/>");
        let p = open("a.svg", svg(&body)).ok().unwrap();
        assert!(p.levels[0].pixels().all(|p| p[3] == 0));
    }

    fn base64(bytes: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = (0..3).fold(0u32, |n, i| n << 8 | u32::from(*c.get(i).unwrap_or(&0)));
            for i in 0..4 {
                out.push(match i <= c.len() {
                    true => ABC[(n >> (18 - 6 * i)) as usize & 63] as char,
                    false => '=',
                });
            }
        }
        out
    }

    #[test]
    fn embedded_pictures_are_drawn() {
        let png = base64(&encode(&sample(20, 10), ImageFormat::Png));
        let body =
            format!("<image width=\"20\" height=\"10\" href=\"data:image/png;base64,{png}\"/>");
        let p = open("a.svg", svg(&body)).ok().unwrap();
        assert!(p.levels[0].get_pixel(4, 4).0[2] > 200);
    }
}
