//! 行ごとの作者の画面。差分の場所に出す。
//!
//! 本文を先に出し、作者は裏で読みながら、分かった行から埋めていく。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::git::blame::{At, Cannot, Origin, Part, Text};
use crate::git::ops::DiffTarget;
use crate::git::watched::Ended;
use crate::git::{GitResult, parse::short};
use crate::text;
use crate::ui::avatars;
use crate::ui::dialogs::{MONO, icon_button};
use crate::ui::diff_view::{LINE_H, NO_W, cell_count, inline_width, message, title_of};
use crate::ui::file_list::FileGroup;
use crate::ui::repo_view::{OpenFile, RepoView, Selection};
use crate::ui::theme::{LANE_COLORS, Palette, hex, hexa, lane_color, ui_font};

/// 分かった行を画面に出す間隔。
const TICK: Duration = Duration::from_millis(100);
/// 作者の列の幅の、いちばん広いとき
const META_W: f32 = 326.0;
const CARD_W: f32 = 350.0;
const CARD_H: f32 = 92.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Reading,
    Done,
    /// 途中でやめた
    Stopped,
    Cannot(Cannot),
    Failed(String),
}

/// 見ている版と、戻ったときに見せる行。
#[derive(Clone)]
struct Place {
    path: String,
    at: At,
    line: usize,
}

/// 開いている「行ごとの作者」。閉じると、裏の読み込みもやめる。
pub(super) struct Blame {
    /// 開いた版。ファイルが消えていれば、実際に見せるのは `text.at` の版になる
    place: Place,
    /// 前に見ていた版
    trail: Vec<Place>,
    text: Option<Arc<Text>>,
    /// 読んだときの HEAD。まだコミットしていない行の見分けが変わる
    head: Option<String>,
    parts: Vec<Part>,
    /// 行ごとの、`parts` の番号
    of_line: Vec<Option<u32>>,
    /// 作者の分かった行の数
    known: usize,
    /// いちばん古い時刻と、いちばん新しい時刻
    span: Option<(i64, i64)>,
    /// いちばん長い行の、半角で数えた幅
    cells: usize,
    state: State,
    /// 詳しく見ている行
    card: Option<usize>,
    /// コミットへ移る間は、選択が変わっても閉じない
    stay: bool,
    scroll: UniformListScrollHandle,
    cancel: Arc<AtomicBool>,
}

impl Drop for Blame {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Blame {
    fn new(place: Place, trail: Vec<Place>) -> Blame {
        Blame {
            place,
            trail,
            text: None,
            head: None,
            parts: Vec::new(),
            of_line: Vec::new(),
            known: 0,
            span: None,
            cells: 0,
            state: State::Reading,
            card: None,
            stay: false,
            scroll: UniformListScrollHandle::new(),
            cancel: Arc::default(),
        }
    }

    fn set_text(&mut self, text: Arc<Text>) {
        // 前の本文の作者を読んでいたら、やめさせる
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.parts.clear();
        self.of_line = vec![None; text.lines.len()];
        self.known = 0;
        self.span = None;
        self.cells = text.lines.iter().map(|l| cell_count(l)).max().unwrap_or(0);
        self.card = None;
        self.state = State::Reading;
        self.text = Some(text);
    }

    fn add(&mut self, parts: Vec<Part>) {
        for part in parts {
            let n = self.parts.len() as u32;
            let end = (part.start + part.count).min(self.of_line.len());
            for line in &mut self.of_line[part.start.min(end)..end] {
                self.known += usize::from(line.is_none());
                *line = Some(n);
            }
            if let Some(o) = &part.origin {
                let (old, new) = self.span.unwrap_or((o.time, o.time));
                self.span = Some((old.min(o.time), new.max(o.time)));
            }
            self.parts.push(part);
        }
    }

    fn part(&self, line: usize) -> Option<&Part> {
        let n = (*self.of_line.get(line)?)?;
        self.parts.get(n as usize)
    }

    /// `line` が、同じコミットの続きの先頭か。
    fn starts_block(&self, line: usize) -> bool {
        let hash = |l: usize| {
            let part = self.part(l)?;
            Some(part.origin.as_ref().map(|o| o.hash.as_str()))
        };
        line == 0 || hash(line) != hash(line - 1)
    }

    /// 新しさ（0 がいちばん古く、1 がいちばん新しい）。
    fn newness(&self, time: i64) -> f32 {
        match self.span {
            Some((old, new)) if new > old => (time - old) as f32 / (new - old) as f32,
            _ => 1.0,
        }
    }

    /// 実際に見せている版。
    fn at(&self) -> &At {
        self.text.as_ref().map_or(&self.place.at, |t| &t.at)
    }

    /// 見えているいちばん上の行。
    fn top(&self) -> usize {
        let y = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        (y / LINE_H).max(0.0) as usize
    }
}

/// 開いているファイルの、どの版を見るか。
fn version(file: &OpenFile) -> At {
    match &file.target {
        DiffTarget::Commit { hash, parent } => At::Commit {
            hash: hash.clone(),
            before: parent.clone(),
        },
        DiffTarget::Range { from, to } => At::Commit {
            hash: to.clone(),
            before: Some(from.clone()),
        },
        DiffTarget::Staged => At::Index,
        DiffTarget::Unstaged | DiffTarget::Untracked | DiffTarget::Conflict => At::Worktree,
    }
}

impl RepoView {
    /// 変更ファイルの一覧から開く。
    pub(super) fn open_blame(&mut self, group: FileGroup, path: &str, cx: &mut Context<Self>) {
        let entries = match group {
            FileGroup::Commit => {
                let files = self.detail.as_ref().map(|d| &d.files);
                let file = files.and_then(|f| f.iter().find(|f| f.path == path));
                let Some(file) = file.cloned() else { return };
                self.open_commit_file(&file, cx);
                return self.show_blame(cx);
            }
            FileGroup::Staged => &self.status.staged,
            _ => &self.status.unstaged,
        };
        let entry = entries.iter().find(|e| e.change.path == path);
        let Some(entry) = entry.map(|e| e.change.clone()) else {
            return;
        };
        let target = match (group, entry.kind) {
            (FileGroup::Staged, _) => DiffTarget::Staged,
            (_, crate::git::ChangeKind::Untracked) => DiffTarget::Untracked,
            _ => DiffTarget::Unstaged,
        };
        self.open(
            OpenFile {
                target,
                path: entry.path,
                old_path: entry.old_path,
            },
            cx,
        );
        self.show_blame(cx);
    }

    /// 差分から切り替える。
    pub fn show_blame(&mut self, cx: &mut Context<Self>) {
        let Some(file) = &self.open_file else { return };
        let place = Place {
            path: file.path.clone(),
            at: version(file),
            line: 0,
        };
        self.start_blame(place, Vec::new(), cx);
    }

    pub(super) fn hide_blame(&mut self, cx: &mut Context<Self>) {
        self.blame = None;
        cx.notify();
    }

    fn start_blame(&mut self, place: Place, trail: Vec<Place>, cx: &mut Context<Self>) {
        self.blame = Some(Blame::new(place, trail));
        self.refresh_blame(cx);
        cx.notify();
    }

    /// 本文を読み、前と違えば作者を調べ直す。
    pub(super) fn refresh_blame(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.blame else { return };
        let fixed = matches!(b.at(), At::Commit { .. }) && b.place.at == *b.at();
        if b.text.is_some() && fixed {
            // コミットの中身は変わらない
            return;
        }
        let (repo, place) = (self.repo.clone(), b.place.clone());
        let head = self.refs.head.clone();
        self.blame_gen += 1;
        let generation = self.blame_gen;
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { repo.blame_text(&place.path, &place.at) })
                .await;
            this.update(cx, |this, cx| {
                if this.blame_gen == generation {
                    this.got_blame_text(read, head, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn got_blame_text(
        &mut self,
        read: GitResult<Result<Text, Cannot>>,
        head: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(b) = &mut self.blame else { return };
        let text = match read {
            Ok(Ok(text)) => text,
            other => {
                let line = b.top();
                let place = Place {
                    line,
                    ..b.place.clone()
                };
                let (trail, stay) = (std::mem::take(&mut b.trail), b.stay);
                *b = Blame::new(place, trail);
                b.stay = stay;
                b.state = match other {
                    Ok(Err(why)) => State::Cannot(why),
                    Err(e) => State::Failed(e.to_string()),
                    Ok(Ok(_)) => unreachable!(),
                };
                cx.notify();
                return;
            }
        };
        if b.head == head && b.text.as_deref() == Some(&text) {
            return;
        }
        let first = b.text.is_none();
        b.head = head;
        b.set_text(Arc::new(text));
        if first && b.place.line > 0 {
            let line = b.place.line.min(b.of_line.len().saturating_sub(1));
            b.scroll.scroll_to_item(line, ScrollStrategy::Center);
        }
        self.read_authors(cx);
        cx.notify();
    }

    /// 作者を裏で調べる。
    fn read_authors(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.blame else { return };
        let Some(text) = b.text.clone() else { return };
        let (repo, cancel) = (self.repo.clone(), b.cancel.clone());
        // 分かった行と、終わったときの結果
        type Shared = (Vec<Part>, Option<GitResult<Ended>>);
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let (to, stop) = (shared.clone(), cancel.clone());
        cx.background_executor()
            .spawn(async move {
                let lock = || to.lock().unwrap_or_else(|e| e.into_inner());
                let end = repo.blame(&text, &stop, &mut |part| lock().0.push(part));
                lock().1 = Some(end);
            })
            .detach();
        cx.spawn(async move |this, cx| {
            let mut wait = TICK / 5;
            loop {
                cx.background_executor().timer(wait).await;
                wait = TICK;
                let (parts, end) = {
                    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                    (std::mem::take(&mut s.0), s.1.take())
                };
                let ended = end.is_some();
                let going = this.update(cx, |this, cx| {
                    let Some(b) = &mut this.blame else {
                        return false;
                    };
                    if !Arc::ptr_eq(&b.cancel, &cancel) {
                        return false;
                    }
                    if !parts.is_empty() || ended {
                        cx.notify();
                    }
                    b.add(parts);
                    match end {
                        Some(Ok(Ended::Done)) => b.state = State::Done,
                        Some(Ok(_)) => b.state = State::Stopped,
                        Some(Err(e)) => b.state = State::Failed(e.to_string()),
                        None => {}
                    }
                    !ended
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_blame(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = &mut self.blame {
            b.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn retry_blame(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = &mut self.blame
            && let Some(text) = b.text.clone()
        {
            b.set_text(text);
            self.read_authors(cx);
            cx.notify();
        }
    }

    /// Esc で閉じるものがあれば閉じる。
    pub(super) fn dismiss_blame_card(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.blame.as_mut().and_then(|b| b.card.take()).is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    fn set_blame_card(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        if let Some(b) = &mut self.blame {
            b.card = line.filter(|l| b.part(*l).is_some());
            cx.notify();
        }
    }

    /// 行のコミットへ移る。見ている本文は閉じない。
    pub(super) fn go_to_blamed(&mut self, hash: &str, cx: &mut Context<Self>) {
        if let Some(b) = &mut self.blame {
            b.card = None;
            b.stay = true;
        }
        if self.index_of.contains_key(hash) || self.filter.is_active() {
            // 絞り込みで隠れているときは、詳細の「親」を押したときと同じく、右に詳細だけを出す
            self.select_commit_hash(hash, cx);
        } else {
            self.reveal_commit(hash, cx);
        }
        self.blame_may_close();
    }

    /// コミットへ移り終えたら、選択を変えたときに閉じるようにする。
    pub(super) fn blame_may_close(&mut self) {
        if self.pending_reveal.is_none()
            && let Some(b) = &mut self.blame
        {
            b.stay = false;
        }
    }

    /// 選択が変わって、開いているファイルを閉じる。
    pub(super) fn leave_file(&mut self) {
        if self.blame.as_ref().is_some_and(|b| b.stay) {
            return;
        }
        self.open_file = None;
        self.diff = None;
        self.blame = None;
    }

    /// その行を変える前の版を見る。
    pub(super) fn blame_before(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(b) = &mut self.blame else { return };
        let Some(part) = b.part(line) else { return };
        let Some((hash, path)) = part.origin.as_ref().and_then(|o| o.previous.clone()) else {
            return;
        };
        let to = Place {
            path,
            at: At::Commit { hash, before: None },
            line: part.from + (line - part.start),
        };
        let here = Place {
            line,
            ..b.place.clone()
        };
        let mut trail = std::mem::take(&mut b.trail);
        trail.push(here);
        self.start_blame(to, trail, cx);
    }

    fn blame_back(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &mut self.blame else { return };
        let mut trail = std::mem::take(&mut b.trail);
        if let Some(place) = trail.pop() {
            self.start_blame(place, trail, cx);
        }
    }

    // ---- 描画 ----

    pub(super) fn render_blame(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let b = self.blame.as_ref()?;
        let (dir, name) = b.place.path.rsplit_once('/').unwrap_or(("", &b.place.path));
        let at = match b.at() {
            At::Commit { hash, .. } => text::as_of(short(hash)),
            At::Index => text::BLAME_INDEX.into(),
            At::Worktree => text::BLAME_WORKTREE.into(),
        };
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            Button::new(id)
                .label(label)
                .xsmall()
                .ghost()
                .selected(on)
                .toggled(on)
                .when(on, |b| {
                    b.bg(hex(Palette::TOGGLE_ON))
                        .font_weight(FontWeight::SEMIBOLD)
                })
        };
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(42.))
            .pl(px(if b.trail.is_empty() { 14. } else { 6. }))
            .pr_2()
            .flex_shrink_0()
            .font(ui_font())
            .when(!b.trail.is_empty(), |d| {
                d.child(
                    icon_button("blame-back", IconName::ArrowLeft, text::BLAME_BACK)
                        .on_click(cx.listener(|this, _, _, cx| this.blame_back(cx))),
                )
            })
            .child(title_of(name, dir, b.place.path.clone()))
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(hex(Palette::TEXT_DIM))
                    .child(at),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .p(px(2.))
                    .rounded(px(6.))
                    .bg(hex(Palette::SUBTLE))
                    .border_1()
                    .border_color(hex(Palette::BORDER))
                    .child(
                        toggle("show-diff", text::DIFF, false)
                            .on_click(cx.listener(|this, _, _, cx| this.hide_blame(cx))),
                    )
                    .child(toggle("show-blame", text::BLAME, true)),
            )
            .child(
                icon_button("close-diff", IconName::X, text::CLOSE)
                    .on_click(cx.listener(|this, _, _, cx| this.close_diff(cx))),
            );
        let body = match (&b.state, &b.text) {
            (State::Cannot(why), _) => message(text::cannot_blame(*why)),
            (_, None) if matches!(b.state, State::Failed(_)) => message(text::BLAME_FAILED),
            (_, None) => message(text::LOADING),
            (_, Some(t)) if t.lines.is_empty() => message(text::EMPTY_FILE),
            (_, Some(_)) => div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.render_blame_lines(window, cx))
                .children(self.render_blame_card(cx))
                .into_any_element(),
        };
        let view = div()
            .flex()
            .flex_col()
            .size_full()
            .font_family(MONO)
            .child(header)
            .child(body)
            .children(self.render_blame_state(cx));
        Some(view.into_any_element())
    }

    fn render_blame_lines(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(b) = &self.blame else {
            return div().into_any_element();
        };
        let meta_w = |view: Option<Pixels>| {
            let view = view.map_or(META_W / 0.42, f32::from);
            (view * 0.42).clamp(140., META_W)
        };
        let scroll = b.scroll.clone();
        let view_w = scroll.0.borrow().last_item_size.map(|z| z.item.width);
        let min_w = inline_width(b.cells, false, window) + px(meta_w(view_w));
        uniform_list(
            "blame-lines",
            b.of_line.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                // 作者の列は、横にずらしても見える位置に置く
                let (view_w, shift) = {
                    let s = scroll.0.borrow();
                    (
                        s.last_item_size.map(|z| z.item.width),
                        -s.base_handle.offset().x,
                    )
                };
                let meta_w = meta_w(view_w);
                range
                    .map(|line| {
                        let row = this.render_blame_row(line, meta_w, shift, cx);
                        div().w_full().min_w(min_w).child(row).into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&b.scroll)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .size_full()
        .into_any_element()
    }

    fn render_blame_row(
        &self,
        line: usize,
        meta_w: f32,
        shift: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((b, content)) = self.blame.as_ref().and_then(|b| {
            let content = b.text.as_ref()?.lines.get(line)?;
            Some((b, content.replace('\t', "    ")))
        }) else {
            return div().h(px(LINE_H)).into_any_element();
        };
        let part = b.part(line);
        let origin = part.and_then(|p| p.origin.as_ref());
        let selected = match (&self.selection, origin) {
            (Some(Selection::Commit(h)), Some(o)) => *h == o.hash,
            _ => false,
        };
        let open = b.card == Some(line);
        let first = b.starts_block(line);
        let bar = match (part, origin) {
            (None, _) => transparent_black(),
            (Some(_), None) => hex(Palette::WARNING),
            (_, Some(o)) => hexa(Palette::ACCENT, 0.14 + 0.86 * b.newness(o.time)),
        };
        let tint = match (open, selected) {
            (true, _) => hexa(Palette::ACCENT, 0.18),
            (_, true) => hexa(Palette::ACCENT, 0.09),
            _ => transparent_black(),
        };
        let meta = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .w(px(meta_w - 4.))
            .h_full()
            .flex_shrink_0()
            .pl(px(8.))
            .pr(px(8.))
            .overflow_hidden()
            .whitespace_nowrap()
            .border_r_1()
            .border_color(hex(Palette::BORDER))
            .font(ui_font())
            .text_xs();
        let meta = match (part, origin) {
            (Some(_), None) if first => meta.child(
                div()
                    .pl(px(25.))
                    .text_color(hex(Palette::WARNING))
                    .child(text::NOT_COMMITTED),
            ),
            (_, Some(o)) if first => meta
                .child(self.blame_avatar(o, cx))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(hex(Palette::TEXT_DIM))
                        .child(text::format_day(o.time)),
                )
                .child(div().flex_1().min_w_0().truncate().child(o.subject.clone())),
            _ => meta,
        };
        div()
            .id(("blame-line", line))
            .relative()
            .w_full()
            .h(px(LINE_H))
            .bg(tint)
            .when(first && line > 0, |d| {
                d.border_t_1().border_color(hex(Palette::BORDER))
            })
            .when(part.is_some(), |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| this.set_blame_card(Some(line), cx)))
            .child(
                div()
                    .pl(px(meta_w + NO_W + 12.))
                    .whitespace_nowrap()
                    .text_size(px(13.))
                    .line_height(px(LINE_H))
                    .text_color(hex(Palette::TEXT))
                    .child(content),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(shift)
                    .bg(hex(Palette::BG))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .h_full()
                            .bg(tint)
                            .child(div().w(px(4.)).h_full().flex_shrink_0().bg(bar))
                            .child(meta)
                            .child(
                                div()
                                    .w(px(NO_W))
                                    .pr_2()
                                    .text_right()
                                    .text_xs()
                                    .line_height(px(LINE_H))
                                    .text_color(hex(Palette::TEXT_FAINT))
                                    .child((line + 1).to_string()),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 作者の丸。アイコンを取れていればその絵、なければ頭文字。
    fn blame_avatar(&self, o: &Origin, cx: &mut Context<Self>) -> Div {
        // 同じ人は、いつも同じ色にする
        let mix = |n: usize, b: u8| (n ^ usize::from(b)).wrapping_mul(16_777_619);
        let color = lane_color(o.email.bytes().fold(17, mix) % LANE_COLORS.len());
        let circle = div()
            .size(px(17.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(color)
            .text_color(color)
            .overflow_hidden();
        match avatars::lookup(&o.email, &o.hash, self.github.as_ref(), cx) {
            Some(path) => circle.child(img(path).size_full().rounded_full()),
            None => circle.child(
                div()
                    .text_size(px(8.))
                    .font_weight(FontWeight::BOLD)
                    .child(text::initials(&o.author)),
            ),
        }
    }

    /// 押した行のコミット。
    fn render_blame_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.blame.as_ref()?;
        let line = b.card?;
        let part = b.part(line)?;
        let (view, y) = {
            let s = b.scroll.0.borrow();
            (s.last_item_size?.item, s.base_handle.offset().y)
        };
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let y = f32::from(y) + line as f32 * LINE_H;
        if y <= -LINE_H || y >= h {
            return None;
        }
        let below = y + LINE_H + 4.;
        let top = if below + CARD_H <= h {
            below
        } else {
            (y - CARD_H - 4.).max(4.)
        };
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .text_color(hex(Palette::ACCENT))
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(label)
        };
        let card = div()
            .id("blame-card")
            .occlude()
            .absolute()
            .left(px(40_f32.min(w * 0.1)))
            .top(px(top))
            .w(px(CARD_W.min(w * 0.9)))
            .min_h(px(CARD_H))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .rounded(px(6.))
            .bg(hex(Palette::PANEL))
            .border_1()
            .border_color(hex(Palette::FLOAT_BORDER))
            .shadow_lg()
            .font(ui_font())
            .text_xs()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.dismiss_blame_card(cx);
            }));
        let Some(o) = &part.origin else {
            let bold = div().font_weight(FontWeight::SEMIBOLD);
            return Some(
                card.child(bold.child(text::NOT_COMMITTED))
                    .child(
                        div()
                            .text_color(hex(Palette::TEXT_DIM))
                            .child(text::NOT_COMMITTED_HINT),
                    )
                    .into_any_element(),
            );
        };
        let hash = o.hash.clone();
        let facts = [o.author.clone(), text::format_date(o.time)];
        let card = card
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(o.subject.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(hex(Palette::TEXT_DIM))
                    .children(facts)
                    .child(div().font_family(MONO).child(short(&o.hash).to_string())),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.))
                    .pt(px(2.))
                    .child(
                        link("blame-go", text::GO_TO_COMMIT).on_click(
                            cx.listener(move |this, _, _, cx| this.go_to_blamed(&hash, cx)),
                        ),
                    )
                    .map(|d| match o.previous {
                        Some(_) => d.child(link("blame-before", text::BLAME_BEFORE).on_click(
                            cx.listener(move |this, _, _, cx| this.blame_before(line, cx)),
                        )),
                        // ここで初めてできた行
                        None => d.child(
                            div()
                                .text_color(hex(Palette::TEXT_FAINT))
                                .child(text::BLAME_FIRST),
                        ),
                    }),
            );
        Some(card.into_any_element())
    }

    /// 下の 1 行。読んでいる間の進み具合と、途中で終わった理由。
    fn render_blame_state(&self, cx: &mut Context<Self>) -> Option<Div> {
        let b = self.blame.as_ref()?;
        let all = b.of_line.len();
        let (label, color) = match &b.state {
            State::Reading if all > 0 => (text::blame_progress(b.known, all), Palette::TEXT_FAINT),
            State::Stopped => (text::blame_stopped(b.known, all), Palette::WARNING),
            State::Failed(e) => (text::one_line(e), Palette::DANGER),
            State::Done => (text::BLAME_HINT.into(), Palette::TEXT_FAINT),
            _ => return None,
        };
        let button = match b.state {
            State::Reading => Some(
                Button::new("stop-blame")
                    .label(text::STOP)
                    .on_click(cx.listener(|this, _, _, cx| this.stop_blame(cx))),
            ),
            State::Stopped | State::Failed(_) if all > 0 => Some(
                Button::new("retry-blame")
                    .label(text::BLAME_RETRY)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_blame(cx))),
            ),
            _ => None,
        };
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(28.))
                .flex_shrink_0()
                .px(px(14.))
                .font(ui_font())
                .text_xs()
                .text_color(hex(color))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(button.map(|b| b.xsmall().ghost())),
        )
    }
}

#[cfg(all(test, windows))]
#[path = "blame_ui_tests.rs"]
pub(super) mod ui_tests;
