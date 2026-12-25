//! 自動フェッチ: 決まった間隔で裏のフェッチを始め、結果をリモートの行に出す。
//!
//! 知らせるのは、プルの数字・ブランチの ↓・別のタブの青い点・リモートの行だけ。通知は出さない。

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::auto_fetch::{Checked, LIMIT};
use crate::git::watched::QuietFetch;
use crate::git::{GitResult, Repo};
use crate::text;
use crate::ui::dialogs::MONO;
use crate::ui::repo_view::RepoView;
use crate::ui::theme::{Palette, hex};

impl RepoView {
    /// 予定の時刻なら、裏のフェッチを始める。画面の見張り（0.5 秒ごと）から呼ぶ。
    pub(super) fn auto_fetch_tick(&mut self, cx: &mut Context<Self>) {
        let minutes = self.settings(cx).remote.auto_fetch_minutes;
        let interval = interval_seconds(minutes);
        // ほかの操作や、コンフリクトの解決の途中では始めない。終わったら始める
        let free = self.busy.is_none()
            && !self.loading
            && self.loaded_once
            && self.in_progress.is_none()
            && self.tidy_progress.is_none()
            && !self.status.conflicted();
        if !free {
            return;
        }
        self.auto_fetch.keep_only(&self.refs.remotes);
        if !self.auto_fetch.is_due(text::now_unix(), interval) || self.refs.remotes.is_empty() {
            return;
        }
        let Some(running) = self.auto_fetch.turn().begin() else {
            return;
        };
        let repo = self.repo.clone();
        cx.spawn(async move |this, cx| {
            let (checked, stopped) = cx
                .background_executor()
                .spawn(async move {
                    let mut checked: Vec<(String, GitResult<QuietFetch>)> = Vec::new();
                    // 設定を読めないようなときは、次の回にまた試す
                    for name in repo.auto_fetch_remotes().unwrap_or_default() {
                        if running.is_stopped() {
                            return (checked, true);
                        }
                        let result = repo.fetch_quietly(&name, running.cancel(), LIMIT);
                        if matches!(result, Ok(QuietFetch::Stopped)) {
                            return (checked, true);
                        }
                        checked.push((name, result));
                    }
                    (checked, false)
                })
                .await;
            this.update(cx, |this, cx| {
                let now = text::now_unix();
                for (name, result) in checked {
                    match result {
                        Ok(fetched) => {
                            // コミットの読み直しは、`.git` の変更の見張りがする
                            this.unseen |= fetched == QuietFetch::Changed;
                            this.auto_fetch.succeeded(&name, now);
                        }
                        Err(e) => this.auto_fetch.failed(&name, now, e.message),
                    }
                }
                let minutes = this.settings(cx).remote.auto_fetch_minutes;
                this.auto_fetch
                    .schedule(now, interval_seconds(minutes), stopped);
                cx.emit(crate::ui::repo_view::RepoViewEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// リモートを使う操作を、裏のフェッチが終わってから始めるようにする。
    /// 同時に動くと、同じ参照の取り合いでどちらかが失敗する。
    pub(super) fn after_auto_fetch<T, F>(
        &self,
        op: F,
    ) -> impl FnOnce(&Repo) -> GitResult<T> + Send + 'static + use<T, F>
    where
        F: FnOnce(&Repo) -> GitResult<T> + Send + 'static,
    {
        let turn = self.auto_fetch.turn().clone();
        move |repo| {
            turn.settle();
            op(repo)
        }
    }

    /// 手でフェッチできたリモートも、確かめたことにする。
    pub(super) fn note_fetched(&mut self, remotes: &[String]) {
        let now = text::now_unix();
        for name in remotes {
            self.auto_fetch.succeeded(name, now);
        }
    }

    /// リモートの行の右に出す、確かめた時刻か、失敗の印。
    pub(super) fn remote_check(&self, name: &str, cx: &App) -> Option<AnyElement> {
        interval_seconds(self.settings(cx).remote.auto_fetch_minutes)?;
        let checked = self.auto_fetch.result(name)?;
        let base = div().flex_shrink_0().flex().items_center().gap(px(4.));
        Some(if checked.failed.is_some() {
            base.text_color(hex(Palette::WARNING))
                .child(Icon::new(IconName::TriangleAlert).xsmall())
                .child(text::CHECK_FAILED)
                .into_any_element()
        } else {
            base.child(text::checked_at(checked.at?, text::now_unix()))
                .into_any_element()
        })
    }

    /// リモートの行に乗せたときの説明: URL と、確かめた結果・次の予定。
    pub(super) fn remote_tooltip(
        &self,
        name: &str,
        cx: &App,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static + use<> {
        let minutes = self.settings(cx).remote.auto_fetch_minutes;
        let on = interval_seconds(minutes).is_some();
        let checked: Option<Checked> = self.auto_fetch.result(name).filter(|_| on).cloned();
        let next = self.auto_fetch.next().filter(|_| on);
        let content = Rc::new((self.shown_url(name), checked, next));
        move |window, cx| {
            let content = content.clone();
            Tooltip::element(move |_, _| {
                let (url, checked, next) = &*content;
                let now = text::now_unix();
                let failed = checked.as_ref().and_then(|c| c.failed.as_ref());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .py_1()
                    .max_w(px(440.))
                    .text_size(px(12.))
                    .child(url.clone())
                    .when_some(failed, |d, (at, message)| {
                        d.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(text::check_failed_at(*at, now)),
                        )
                        .child(
                            div()
                                .font_family(MONO)
                                .text_color(hex(Palette::DANGER))
                                .child(first_lines(message)),
                        )
                    })
                    .when_some(*next, |d, next| {
                        let last = checked.as_ref().and_then(|c| c.at);
                        let line = if failed.is_some() {
                            text::check_again(last, next, now)
                        } else {
                            text::next_check(next, minutes, now)
                        };
                        d.child(div().text_color(hex(Palette::TEXT_DIM)).child(line))
                    })
            })
            .build(window, cx)
        }
    }
}

/// 設定の分を秒にする。0 は「しない」。ファイルに小さい数が書いてあっても、相手に負担をかけない。
fn interval_seconds(minutes: u32) -> Option<i64> {
    (minutes > 0).then(|| i64::from(minutes.clamp(5, 24 * 60)) * 60)
}

/// 長いエラーは、初めの数行だけにする。
fn first_lines(message: &str) -> String {
    const MAX: usize = 6;
    let mut lines: Vec<&str> = message.lines().take(MAX + 1).collect();
    if lines.len() > MAX {
        lines[MAX] = "…";
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{first_lines, interval_seconds};

    #[test]
    fn intervals() {
        assert_eq!(interval_seconds(0), None);
        assert_eq!(interval_seconds(1), Some(300));
        assert_eq!(interval_seconds(15), Some(900));
        assert_eq!(interval_seconds(u32::MAX), Some(86_400));
    }

    #[test]
    fn long_errors_are_shortened() {
        assert_eq!(first_lines("a\nb"), "a\nb");
        assert_eq!(first_lines(&"x\n".repeat(9)).lines().count(), 7);
    }
}
