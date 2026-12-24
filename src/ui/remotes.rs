//! リモート（つなぎ先）の追加・変更・削除。サイドバーの「リモート」から呼ぶ。

use gpui_kit::*;

use crate::git::remote::{self, RemoteProblem};
use crate::text;
use crate::ui::dialogs::{self, Confirm, Field, Opt};
use crate::ui::repo_view::RepoView;

impl RepoView {
    /// 登録してある URL。ログイン情報が入っていることがあるので、そのまま画面に出さない。
    fn registered_url(&self, name: &str) -> String {
        let mut urls = self.refs.remote_urls.iter();
        urls.find(|(n, _)| n == name)
            .map(|(_, url)| url.clone())
            .unwrap_or_default()
    }

    /// 画面に出してよい URL（ログイン情報を隠したもの）。
    pub(super) fn shown_url(&self, name: &str) -> String {
        remote::redact(&self.registered_url(name))
    }

    pub fn ask_add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 最初の 1 つは、ふつう origin と呼ぶ
        let first = if self.refs.remotes.is_empty() {
            "origin"
        } else {
            ""
        };
        let name = Field::new(text::REMOTE_NAME_FIELD, first, window, cx);
        let url = Field::new(text::URL_FIELD, "", window, cx);
        let fetch = Opt::new(text::FETCH_AFTER_ADD, true);
        let (n, u, f) = (name.clone(), url.clone(), fetch.clone());
        let existing = self.refs.remotes.clone();
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_ADD_REMOTE, "")
            .field(name)
            .field(url)
            .option(fetch)
            .note(text::ADD_REMOTE_NOTE)
            .ok(text::ADD)
            .open(window, cx, move |window, cx| {
                let (name, url) = (n.value(cx), u.value(cx));
                let existing: Vec<&str> = existing.iter().map(String::as_str).collect();
                let problem =
                    remote::check_remote_name(&name, &existing).and(remote::check_url(&url));
                if !accept(problem, window, cx) {
                    return false;
                }
                let fetch = f.get();
                run(window, cx, &|this, window, cx| {
                    let (name, url) = (name.clone(), url.clone());
                    let added = name.clone();
                    let op = this.after_auto_fetch(move |r| r.add_remote(&name, &url));
                    this.run_op(
                        text::TITLE_ADD_REMOTE,
                        window,
                        cx,
                        op,
                        // 追加とフェッチを分け、つながらなくても追加は残ると分かるようにする
                        move |this, _, window, cx| {
                            if fetch {
                                this.fetch_remote(added, window, cx);
                            }
                        },
                    );
                });
                true
            });
    }

    pub fn ask_edit_remote(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let original = self.registered_url(&old);
        let shown = remote::redact(&original);
        let name = Field::new(text::REMOTE_NAME_FIELD, &old, window, cx);
        let url = Field::new(text::URL_FIELD, &shown, window, cx);
        let (n, u) = (name.clone(), url.clone());
        let existing: Vec<String> = self.refs.remotes.clone();
        let mut notes = vec![text::rename_remote_note(&old)];
        if shown != original {
            notes.push(text::URL_LOGIN_HIDDEN.into());
        }
        let push = self.repo.push_urls(&old).unwrap_or_default();
        if !push.is_empty() {
            notes.push(text::push_url_note(&remote::redact(&push.join("、"))));
        }
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_EDIT_REMOTE, "")
            .field(name)
            .field(url)
            .note(text::bullets(&notes))
            .ok(text::SAVE_CHANGES)
            .open(window, cx, move |window, cx| {
                let (new, edited) = (n.value(cx), u.value(cx));
                let others: Vec<&str> = existing
                    .iter()
                    .map(String::as_str)
                    .filter(|e| *e != old)
                    .collect();
                // 名前を変えないなら、git が受け付けている名前をここで断らない
                let named = if new == old {
                    Ok(())
                } else {
                    remote::check_remote_name(&new, &others)
                };
                // URL のないリモートは、名前だけを変えられる
                let kept = edited == shown;
                let addressed = if kept {
                    Ok(())
                } else {
                    remote::check_url(&edited)
                };
                if !accept(named.and(addressed), window, cx) {
                    return false;
                }
                let url = match remote::unredact(&edited, &original) {
                    _ if kept => None,
                    Some(url) => Some(url),
                    None => {
                        dialogs::notify_error(window, cx, text::URL_LOGIN_MOVED);
                        return false;
                    }
                };
                if new == old && url.is_none() {
                    return true;
                }
                run(window, cx, &|this, window, cx| {
                    let (old, new, url) = (old.clone(), new.clone(), url.clone());
                    let op =
                        this.after_auto_fetch(move |r| r.edit_remote(&old, &new, url.as_deref()));
                    this.quick_op(text::TITLE_EDIT_REMOTE, window, cx, op);
                });
                true
            });
    }

    /// 削除で何が消えて何が残るかを調べてから、確かめる。
    pub fn ask_remove_remote(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let lost = match self.repo.remote_removal(&name) {
            Ok(lost) => lost,
            Err(e) => {
                let title = text::failed(text::TITLE_REMOVE_REMOTE);
                dialogs::show_git_error(window, cx, &title, &e);
                return;
            }
        };
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_REMOVE_REMOTE,
            text::confirm_remove_remote(&name),
        )
        .target(format!("{name}  {}", self.shown_url(&name)))
        .note(text::bullets(&text::remove_remote_notes(&name, &lost)))
        .ok(text::DELETE)
        .danger()
        .open(window, cx, move |window, cx| {
            run(window, cx, &|this, window, cx| {
                let name = name.clone();
                let op = this.after_auto_fetch(move |r| r.remove_remote(&name));
                this.quick_op(text::TITLE_REMOVE_REMOTE, window, cx, op);
            });
            true
        });
    }

    pub fn fetch_remote(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_pull_report(cx);
        let what = text::fetch_from(&name);
        let fetched = [name.clone()];
        let op = self.after_auto_fetch(move |r| r.fetch_remote(&name, true));
        self.run_op(&what, window, cx, op, move |this, _, _, _| {
            this.note_fetched(&fetched)
        });
    }

    /// URL をコピーする。人に渡すことがあるので、ログイン情報は除く。
    pub fn copy_remote_url(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.registered_url(name);
        let safe = remote::without_login(&url);
        if safe != url {
            dialogs::notify_success(window, cx, text::COPIED_WITHOUT_LOGIN);
        }
        cx.write_to_clipboard(ClipboardItem::new_string(safe));
    }
}

/// 使えない名前や URL なら、理由を出して false を返す。
pub(super) fn accept(
    checked: Result<(), RemoteProblem>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if let Err(problem) = checked {
        dialogs::notify_error(window, cx, text::remote_problem(problem));
    }
    checked.is_ok()
}
