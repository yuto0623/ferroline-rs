//! 画像の差分の画面。差分の場所に、前と後を並べるか重ねて出す。

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{Frame, Rgba, RgbaImage};

use crate::git::ops::DiffTarget;
use crate::git::picture::{Content, Sides};
use crate::git::{GitResult, Repo};
use crate::picture::{self, Picture, Unreadable};
use crate::text;
use crate::ui::dialogs::icon_button;
use crate::ui::diff_view::{message, segment, segments, title_of_file, version_of};
use crate::ui::repo_view::{OpenFile, RepoView, Resizing};
use crate::ui::theme::{Palette, Tone, hex, is_dark, ui_font};

/// 重ねたときの境目の、初めの位置
const SPLIT: f32 = 0.52;
/// つまみの大きさ
const KNOB: f32 = 28.0;
/// 市松模様の 1 マスと、一度に描く大きさ
const CHECK: u32 = 8;
const CHECKER: u32 = 256;

/// 前と後の見せ方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Side,
    /// 重ねて、境目を動かす
    Swipe,
    /// 半分ずつ重ねる
    Fade,
}

/// 画面に出せる画像。
struct Shown {
    width: u32,
    height: u32,
    animated: bool,
    levels: Vec<Arc<RenderImage>>,
}

impl Shown {
    fn new(p: Picture) -> Shown {
        let image = |level| Arc::new(RenderImage::new(vec![Frame::new(level)]));
        Shown {
            width: p.width,
            height: p.height,
            animated: p.animated,
            levels: p.levels.into_iter().map(image).collect(),
        }
    }

    /// 画面で `width` 画素の幅に出すときに使う画像。細かすぎる画像を縮めると、ちらついて見える。
    fn level(&self, width: f32) -> &Arc<RenderImage> {
        let enough = |l: &&Arc<RenderImage>| i32::from(l.size(0).width) as f32 >= width * 0.99;
        let fine = self.levels.iter().take_while(enough);
        fine.last().unwrap_or(&self.levels[0])
    }
}

/// 使い終わって、GPU から外す画像。
static USED: Mutex<Vec<Arc<RenderImage>>> = Mutex::new(Vec::new());

impl Drop for Shown {
    fn drop(&mut self) {
        let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
        used.append(&mut self.levels);
    }
}

/// 使い終わった画像を、GPU のメモリから外す。画面を描き直すたびに呼ぶ。
pub(super) fn drop_used(cx: &mut App) {
    let used = std::mem::take(&mut *USED.lock().unwrap_or_else(|e| e.into_inner()));
    if !used.is_empty() {
        // 描き終わって、どこからも使われなくなってから
        cx.defer(move |cx| {
            for image in used {
                cx.drop_image(image, None);
            }
        });
    }
}

/// 前か後の、どちらか。
struct Side {
    size: u64,
    shown: Result<Rc<Shown>, Unreadable>,
}

type Read = [Option<(u64, Result<Shown, Unreadable>)>; 2];

enum State {
    Reading,
    Ready([Option<Side>; 2]),
    Failed(String),
}

/// 開いている画像。
pub(super) struct Pictures {
    state: State,
    /// 今の中身を読んだときの、もとのファイルの見分け
    key: Option<u64>,
    /// 文字の差分を見ているか（SVG だけ）
    as_text: bool,
    split: f32,
    /// 重ねた画像を出した場所
    area: Rc<Cell<Bounds<Pixels>>>,
    /// 新しく読み始めるか閉じるかしたら、前の読み込みをやめる
    cancel: Arc<AtomicBool>,
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Pictures {
    pub(super) fn of(file: &OpenFile) -> Option<Pictures> {
        let old = file.old_path.as_deref();
        let is = picture::is_picture(&file.path) || old.is_some_and(picture::is_picture);
        (is && file.target != DiffTarget::Conflict).then(|| Pictures {
            state: State::Reading,
            key: None,
            as_text: false,
            split: SPLIT,
            area: Rc::default(),
            cancel: Arc::default(),
        })
    }

    /// 前と後の、出せる画像。
    fn both(&self) -> Option<[&Rc<Shown>; 2]> {
        let State::Ready([Some(a), Some(b)]) = &self.state else {
            return None;
        };
        Some([a.shown.as_ref().ok()?, b.shown.as_ref().ok()?])
    }
}

/// 中身の見分け。同じなら読み直さない。
fn key_of(sides: &Sides) -> u64 {
    let mut h = DefaultHasher::new();
    for side in sides {
        side.is_some().hash(&mut h);
        if let Some(Content { size, bytes }) = side {
            size.hash(&mut h);
            bytes.as_ref().ok().hash(&mut h);
            format!("{:?}", bytes.as_ref().err()).hash(&mut h);
        }
    }
    h.finish()
}

/// 読んだ中身の見分けと、画像。前と同じ中身なら、画像は None。
fn read_sides(
    repo: &Repo,
    file: &OpenFile,
    known: Option<u64>,
    cancel: &Arc<AtomicBool>,
) -> GitResult<(u64, Option<Read>)> {
    let old = file.old_path.as_deref();
    let sides = repo.picture_sides(&file.target, &file.path, old)?;
    let key = key_of(&sides);
    if known == Some(key) {
        return Ok((key, None));
    }
    let [before, after] = sides;
    let read = |side: Option<Content>, path: &str| {
        let Content { size, bytes } = side?;
        let shown = bytes.and_then(|b| picture::read(path, b, cancel).map(Shown::new));
        Some((size, shown))
    };
    let before = read(before, old.unwrap_or(&file.path));
    Ok((key, Some([before, read(after, &file.path)])))
}

/// 枠に収める倍率。小さい画像は、拡大しない。
fn scale(sizes: &[(u32, u32)], frame: Size<Pixels>) -> f32 {
    let [w, h] = union(sizes);
    let (fw, fh) = (f32::from(frame.width), f32::from(frame.height));
    (fw / w).min(fh / h).clamp(0.0, 1.0)
}

/// 左上をそろえて重ねたときの、全体の大きさ。
fn union(sizes: &[(u32, u32)]) -> [f32; 2] {
    let w = sizes.iter().map(|s| s.0).max().unwrap_or(1);
    let h = sizes.iter().map(|s| s.1).max().unwrap_or(1);
    [w as f32, h as f32]
}

/// `sizes` を同じ倍率で出すときの、`mine` を置く場所（枠の真ん中）。
fn place(frame: Bounds<Pixels>, sizes: &[(u32, u32)], mine: [f32; 2]) -> Bounds<Pixels> {
    let k = scale(sizes, frame.size);
    // 細長い画像でも、見えなくなるほど細くしない
    let side = |v: f32| px((v * k).max(1.0));
    Bounds::centered_at(frame.center(), size(side(mine[0]), side(mine[1])))
}

/// 透けた所が分かるように敷く、市松模様。
fn paint_checker(bounds: Bounds<Pixels>, window: &mut Window) {
    static IMAGES: LazyLock<[Arc<RenderImage>; 2]> = LazyLock::new(|| {
        let make = |[a, b]: [u32; 2]| {
            let all = CHECKER + CHECK * 2;
            let image = RgbaImage::from_fn(all, all, |x, y| {
                let [_, r, g, b] = if (x / CHECK + y / CHECK).is_multiple_of(2) {
                    a
                } else {
                    b
                }
                .to_be_bytes();
                Rgba([b, g, r, 255])
            });
            Arc::new(RenderImage::new(vec![Frame::new(image)]))
        };
        let (a, b): (Tone, Tone) = (Palette::BG, Palette::CHECK);
        [make([a.light, b.light]), make([a.dark, b.dark])]
    });
    let image = &IMAGES[usize::from(is_dark())];
    let step = px(CHECKER as f32);
    let mut y = bounds.top();
    while y < bounds.bottom() {
        let mut x = bounds.left();
        while x < bounds.right() {
            // 縁の画素は、拡大するとまわりの色が混ざって継ぎ目に見えるので、1 マス内側だけを使う
            let tile = Bounds::new(point(x, y), size(step, step));
            let whole = tile.dilate(px(CHECK as f32));
            paint(tile.intersect(&bounds), whole, image, window);
            x += step;
        }
        y += step;
    }
}

/// `image` を `at` に、`clip` の中だけ描く。
fn paint(clip: Bounds<Pixels>, at: Bounds<Pixels>, image: &Arc<RenderImage>, window: &mut Window) {
    let result = window.paint_image(clip, at, Corners::default(), image.clone(), 0, false);
    if let Err(e) = result {
        eprintln!("画像を描けませんでした: {e:#}");
    }
}

fn paint_shown(
    shown: &Shown,
    clip: Bounds<Pixels>,
    origin: Point<Pixels>,
    k: f32,
    window: &mut Window,
) {
    let side = |v: u32| px((v as f32 * k).max(1.0));
    let at = Bounds::new(origin, size(side(shown.width), side(shown.height)));
    let level = shown.level(f32::from(at.size.width) * window.scale_factor());
    paint(clip, at, level, window);
}

/// 市松模様の枠。中身はこの上に重ねる。
fn frame() -> Stateful<Div> {
    div()
        .id("picture-frame")
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .rounded(px(4.))
        .border_1()
        .border_color(hex(Palette::BORDER))
        .child(full(|bounds, window, _| paint_checker(bounds, window)))
}

fn full(paint: impl 'static + FnOnce(Bounds<Pixels>, &mut Window, &mut App)) -> Canvas<()> {
    canvas(|_, _, _| (), move |b, _, window, cx| paint(b, window, cx))
        .absolute()
        .inset_0()
}

impl RepoView {
    /// 文字の差分の代わりに、画像を見せているか。
    pub(super) fn shows_pictures(&self) -> bool {
        self.blame.is_none() && self.pictures.as_ref().is_some_and(|p| !p.as_text)
    }

    pub(super) fn pictures_as_text(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.pictures {
            p.as_text = on;
            cx.notify();
        }
    }

    pub(super) fn set_picture_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.picture_mode = mode;
        cx.notify();
    }

    /// 重ねた画像の境目を、押している所へ動かす。
    pub(super) fn drag_swipe(&mut self, x: Pixels) {
        if let Some(p) = &mut self.pictures {
            let area = p.area.get();
            if area.size.width > px(0.) {
                p.split = ((x - area.left()) / area.size.width).clamp(0.0, 1.0);
            }
        }
    }

    /// 画像を裏で読む。中身が前と同じなら、何もしない。
    pub(super) fn refresh_pictures(&mut self, cx: &mut Context<Self>) {
        let (Some(p), Some(file)) = (&mut self.pictures, self.open_file.clone()) else {
            return;
        };
        p.cancel.store(true, Ordering::Relaxed);
        p.cancel = Arc::default();
        let (repo, known, cancel) = (self.repo.clone(), p.key, p.cancel.clone());
        cx.spawn(async move |this, cx| {
            let stop = cancel.clone();
            let read = cx
                .background_executor()
                .spawn(async move { read_sides(&repo, &file, known, &stop) })
                .await;
            this.update(cx, |this, cx| {
                let Some(p) = &mut this.pictures else { return };
                if !Arc::ptr_eq(&p.cancel, &cancel) {
                    return;
                }
                match read {
                    Ok((_, None)) => return,
                    Ok((key, Some(read))) => {
                        p.key = Some(key);
                        p.state = State::Ready(read.map(|side| {
                            side.map(|(size, shown)| Side {
                                size,
                                shown: shown.map(Rc::new),
                            })
                        }));
                    }
                    Err(e) => {
                        p.key = None;
                        p.state = State::Failed(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- 描画 ----

    pub(super) fn render_pictures(
        &mut self,
        file: &OpenFile,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.shows_pictures() {
            return None;
        }
        let p = self.pictures.as_ref()?;
        let both = p.both().is_some();
        let mode = |id, label, mode| {
            segment(id, label, self.picture_mode == mode)
                .on_click(cx.listener(move |this, _, _, cx| this.set_picture_mode(mode, cx)))
        };
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(42.))
            .pl(px(14.))
            .pr_2()
            .flex_shrink_0()
            .child(title_of_file(file))
            .child(version_of(&file.target))
            .when(both, |d| {
                d.child(
                    segments()
                        .child(mode("pictures-side", text::PICTURES_SIDE, Mode::Side))
                        .child(mode("pictures-swipe", text::PICTURES_SWIPE, Mode::Swipe))
                        .child(mode("pictures-fade", text::PICTURES_FADE, Mode::Fade)),
                )
            })
            .when(picture::is_svg(&file.path), |d| {
                d.child(
                    icon_button("as-text", IconName::FileText, text::PICTURE_AS_TEXT)
                        .on_click(cx.listener(|this, _, _, cx| this.pictures_as_text(true, cx))),
                )
            })
            .child(
                icon_button("close-diff", IconName::X, text::CLOSE)
                    .on_click(cx.listener(|this, _, _, cx| this.close_diff(cx))),
            );
        let body = match &p.state {
            State::Reading => message(text::LOADING),
            State::Failed(why) => div()
                .flex_1()
                .p(px(14.))
                .text_sm()
                .text_color(hex(Palette::TEXT_DIM))
                .child(text::PICTURES_FAILED)
                .child(div().text_xs().child(why.clone()))
                .into_any_element(),
            State::Ready([None, None]) => message(text::NO_DIFF),
            State::Ready(sides) => {
                let body = div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(14.))
                    .p(px(14.))
                    .bg(hex(Palette::SUBTLE));
                match p.both() {
                    Some(images) if self.picture_mode != Mode::Side => body
                        .flex_col()
                        .gap(px(8.))
                        .child(self.render_over(images.map(Rc::clone), cx))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .children([0, 1].into_iter().filter_map(|i| caption(sides, i))),
                        ),
                    _ => body
                        .flex_row()
                        .children([0, 1].into_iter().filter_map(|i| side(sides, i))),
                }
                .into_any_element()
            }
        };
        let view = div()
            .flex()
            .flex_col()
            .size_full()
            .font(ui_font())
            .child(header)
            .child(body);
        Some(view.into_any_element())
    }

    /// 前と後を重ねる。
    fn render_over(&self, images: [Rc<Shown>; 2], cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(p) = &self.pictures else {
            return frame();
        };
        let (area, split) = (p.area.clone(), p.split);
        let sizes = [0, 1].map(|i| (images[i].width, images[i].height));
        let [before, after] = images;
        if self.picture_mode == Mode::Fade {
            let layer = move |image: Rc<Shown>| {
                full(move |bounds, window, _| {
                    let all = place(bounds, &sizes, union(&sizes));
                    let k = scale(&sizes, bounds.size);
                    paint_shown(&image, bounds, all.origin, k, window);
                })
            };
            let over = div().absolute().inset_0().opacity(0.5);
            return frame().child(layer(before)).child(over.child(layer(after)));
        }
        let knob = canvas(
            move |bounds, window, cx| {
                let all = place(bounds, &sizes, union(&sizes));
                area.set(all);
                let x = all.left() + all.size.width * split;
                let mut knob = div()
                    .size(px(KNOB))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(white())
                    .text_color(hex(Palette::ON_KNOB))
                    .shadow_md()
                    .child(Icon::new(IconName::ChevronsLeftRight).small())
                    .into_any_element();
                let half = px(KNOB / 2.);
                let at = point(x - half, all.center().y - half);
                knob.prepaint_as_root(at, AvailableSpace::min_size(), window, cx);
                (all, x, knob)
            },
            move |bounds, (all, x, mut knob), window, cx| {
                let k = scale(&sizes, bounds.size);
                let left = Bounds::from_corners(bounds.origin, point(x, bounds.bottom()));
                let right = Bounds::from_corners(point(x, bounds.top()), bounds.bottom_right());
                paint_shown(&before, left, all.origin, k, window);
                paint_shown(&after, right, all.origin, k, window);
                let mut line = |w: f32, color: Hsla| {
                    let from = point(x - px(w / 2.), all.top());
                    let line = Bounds::new(from, size(px(w), all.size.height));
                    window.paint_quad(fill(line, color));
                };
                line(4., black().opacity(0.35));
                line(2., white());
                knob.paint(window, cx);
            },
        );
        frame()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.resizing = Some(Resizing::Swipe);
                    this.drag_swipe(ev.position.x);
                    cx.notify();
                }),
            )
            .child(knob.absolute().inset_0())
    }
}

/// 並べたときの片側。ない側は出さない。
fn side(sides: &[Option<Side>; 2], i: usize) -> Option<Div> {
    let this = sides[i].as_ref()?;
    let sizes: Vec<_> = sides
        .iter()
        .flatten()
        .filter_map(|s| s.shown.as_ref().ok())
        .map(|s| (s.width, s.height))
        .collect();
    let body = match &this.shown {
        Ok(shown) => {
            let shown = shown.clone();
            frame().child(full(move |bounds, window, _| {
                let mine = [shown.width as f32, shown.height as f32];
                let at = place(bounds, &sizes, mine);
                let k = scale(&sizes, bounds.size);
                paint_shown(&shown, bounds, at.origin, k, window);
            }))
        }
        Err(why) => div()
            .id("picture-frame")
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .p(px(14.))
            .rounded(px(4.))
            .border_1()
            .border_color(hex(Palette::BORDER))
            .bg(hex(Palette::BG))
            .text_sm()
            .text_center()
            .text_color(hex(Palette::TEXT_DIM))
            .child(div().min_w_0().child(text::unreadable(*why))),
    };
    let figure = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .child(body)
        .children(caption(sides, i));
    Some(figure)
}

/// 画像の下の 1 行。
fn caption(sides: &[Option<Side>; 2], i: usize) -> Option<Div> {
    let this = sides[i].as_ref()?;
    let other = sides[1 - i].as_ref();
    let (label, color) = match (i, other.is_some()) {
        (0, true) => (text::PICTURE_BEFORE, Palette::REMOVED),
        (0, false) => (text::PICTURE_REMOVED, Palette::REMOVED),
        (_, true) => (text::PICTURE_AFTER, Palette::ADDED),
        (_, false) => (text::PICTURE_ADDED, Palette::ADDED),
    };
    let shown = this.shown.as_ref().ok();
    let change = other.filter(|_| i == 1);
    let change = change.map(|o| text::size_change(o.size, this.size));
    let size = text::file_size(this.size) + &change.unwrap_or_default();
    Some(
        div()
            .flex()
            .flex_row()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .gap(px(12.))
            .text_xs()
            .text_color(hex(Palette::TEXT_DIM))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(hex(color))
                    .child(label),
            )
            .children(shown.map(|s| format!("{} × {}", s.width, s.height)))
            .child(size)
            .when(shown.is_some_and(|s| s.animated), |d| {
                d.child(text::PICTURE_FIRST_FRAME)
            }),
    )
}

#[cfg(all(test, windows))]
#[path = "picture_ui_tests.rs"]
pub(super) mod ui_tests;
