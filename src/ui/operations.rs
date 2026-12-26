//! 右クリックメニューやツールバーから呼ぶ git 操作。どれも確認ダイアログを経てから実行する。

use gpui_kit::*;

use crate::git::ops::{self as gitops, DiffTarget, MergeOptions, PushOptions, ResetMode};
use crate::git::stage::{LinesStaged, Picked, is_change};
use crate::git::undo::Kind;
use crate::git::{GitResult, RefLabel, Repo, Side, parse::short};
use crate::text;
use crate::ui::dialogs::{self, Choice, Confirm, Field, Opt};
use crate::ui::diff_view::LinePicks;
use crate::ui::repo_view::{OpenFile, RepoView};

/// 確認ダイアログの OK から、この画面の操作を呼ぶための関数。
pub(super) type ViewFn<'a> = &'a dyn Fn(&mut RepoView, &mut Window, &mut Context<RepoView>);

impl RepoView {
    pub(super) fn with_self(
        cx: &mut Context<Self>,
    ) -> impl Fn(&mut Window, &mut App, ViewFn<'_>) + Clone + 'static {
        let view = cx.entity().downgrade();
        move |window, cx, f| {
            view.update(cx, |this, cx| f(this, window, cx)).ok();
        }
    }

    // ---- ブランチ ----

    pub fn ask_create_branch(
        &mut self,
        start: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = Field::new(text::BRANCH_NAME, "", window, cx);
        // 不具合探しの途中では、今いるコミットを動かさない
        let bisecting = self.bisect.is_some();
        let checkout = Opt::new(text::CHECKOUT_AFTER_CREATE, !bisecting);
        let run = Self::with_self(cx);
        let (n, co) = (name.clone(), checkout.clone());
        let start_label = if start == "HEAD" {
            self.current_branch().unwrap_or("HEAD").to_string()
        } else {
            short(&start).to_string()
        };
        let mut dialog = Confirm::new(
            text::TITLE_CREATE_BRANCH,
            format!("{start_label} から新しいブランチを作ります。"),
        )
        .field(name);
        if !bisecting {
            dialog = dialog.option(checkout);
        }
        dialog
            .ok(text::TITLE_CREATE_BRANCH)
            .open(window, cx, move |window, cx| {
                let name = n.value(cx);
                if name.is_empty() {
                    dialogs::notify_error(window, cx, text::BRANCH_NAME_EMPTY);
                    return false;
                }
                let (start, checkout) = (start.clone(), co.get());
                run(window, cx, &|this, window, cx| {
                    let (name, start) = (name.clone(), start.clone());
                    this.quick_op(text::TITLE_CREATE_BRANCH, window, cx, move |r| {
                        let what = Kind::CreateBranch { name: name.clone() };
                        r.recorded(what, |r| r.create_branch(&name, &start, checkout))
                    });
                });
                true
            });
    }

    pub fn ask_checkout(&mut self, label: &RefLabel, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        match label.kind {
            crate::git::RefKind::Remote { .. } => self.ask_checkout_remote(label, window, cx),
            _ => {
                let name = label.name.clone();
                if self.stops_for_worktree(&name, window, cx) {
                    return;
                }
                let run = Self::with_self(cx);
                Confirm::new(text::TITLE_CHECKOUT, text::confirm_checkout(&name))
                    .target(name.clone())
                    .ok(text::CHECKOUT)
                    .open(window, cx, move |window, cx| {
                        let name = name.clone();
                        run(window, cx, &|this, window, cx| {
                            let name = name.clone();
                            this.quick_op(text::TITLE_CHECKOUT, window, cx, move |r| {
                                let what = Kind::Checkout { to: name.clone() };
                                r.recorded(what, |r| r.checkout_branch(&name))
                            });
                        });
                        true
                    });
            }
        }
    }

    pub fn ask_checkout_commit(
        &mut self,
        hash: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_CHECKOUT, text::confirm_checkout(short(&hash)))
            .target(short(&hash).to_string())
            .ok(text::CHECKOUT)
            .open(window, cx, move |window, cx| {
                let hash = hash.clone();
                run(window, cx, &|this, window, cx| {
                    let hash = hash.clone();
                    this.quick_op(text::TITLE_CHECKOUT, window, cx, move |r| {
                        let to = short(&hash).to_string();
                        r.recorded(Kind::Checkout { to }, |r| r.checkout_detached(&hash))
                    });
                });
                true
            });
    }

    pub fn ask_checkout_remote(
        &mut self,
        label: &RefLabel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let local = label
            .remote_branch_name()
            .unwrap_or(&label.name)
            .to_string();
        let remote_ref = label.name.clone();
        let name = Field::new(text::BRANCH_NAME, &local, window, cx);
        let run = Self::with_self(cx);
        let n = name.clone();
        Confirm::new(
            text::TITLE_CHECKOUT,
            format!("{remote_ref} を追跡するローカルブランチを作ってチェックアウトします。"),
        )
        .target(remote_ref.clone())
        .field(name)
        .ok(text::CHECKOUT)
        .open(window, cx, move |window, cx| {
            let local = n.value(cx);
            if local.is_empty() {
                dialogs::notify_error(window, cx, text::BRANCH_NAME_EMPTY);
                return false;
            }
            let remote_ref = remote_ref.clone();
            run(window, cx, &|this, window, cx| {
                let (local, remote_ref) = (local.clone(), remote_ref.clone());
                this.quick_op(text::TITLE_CHECKOUT, window, cx, move |r| {
                    let what = Kind::Checkout { to: local.clone() };
                    r.recorded(what, |r| r.checkout_remote(&local, &remote_ref))
                });
            });
            true
        });
    }

    pub fn ask_rename_branch(&mut self, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = Field::new(text::BRANCH_NAME, &old, window, cx);
        let run = Self::with_self(cx);
        let n = name.clone();
        Confirm::new(
            text::TITLE_RENAME_BRANCH,
            format!("ブランチ「{old}」の名前を変えます。"),
        )
        .field(name)
        .ok(text::TITLE_RENAME_BRANCH)
        .open(window, cx, move |window, cx| {
            let new = n.value(cx);
            if new.is_empty() {
                dialogs::notify_error(window, cx, text::BRANCH_NAME_EMPTY);
                return false;
            }
            let old = old.clone();
            run(window, cx, &|this, window, cx| {
                let (old, new) = (old.clone(), new.clone());
                let mut filter = this.filter.clone();
                filter.rename(&old, &new);
                this.run_op(
                    text::TITLE_RENAME_BRANCH,
                    window,
                    cx,
                    move |r| {
                        let what = Kind::RenameBranch {
                            old: old.clone(),
                            new: new.clone(),
                        };
                        r.recorded(what, |r| r.rename_branch(&old, &new))
                    },
                    // 絞り込みを新しい名前に引き継ぐ
                    move |this, _, _, cx| this.set_filter(filter.clone(), cx),
                );
            });
            true
        });
    }

    pub fn ask_delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.keeps_worktree_branch(&name, window, cx) {
            return;
        }
        let force = Opt::new(text::FORCE_DELETE, false);
        let run = Self::with_self(cx);
        let f = force.clone();
        Confirm::new(
            text::TITLE_DELETE_BRANCH,
            text::confirm_delete_branch(&name),
        )
        .target(name.clone())
        .option(force)
        .ok(text::TITLE_DELETE_BRANCH)
        .danger()
        .open(window, cx, move |window, cx| {
            let (name, force) = (name.clone(), f.get());
            run(window, cx, &|this, window, cx| {
                let name = name.clone();
                this.quick_op(text::TITLE_DELETE_BRANCH, window, cx, move |r| {
                    let what = Kind::DeleteBranch { name: name.clone() };
                    r.recorded(what, |r| r.delete_branch(&name, force))
                });
            });
            true
        });
    }

    pub fn ask_delete_remote_branch(
        &mut self,
        label: &RefLabel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::git::RefKind::Remote { remote } = &label.kind else {
            return;
        };
        let remote = remote.clone();
        let branch = label
            .remote_branch_name()
            .unwrap_or(&label.name)
            .to_string();
        let full = label.name.clone();
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_DELETE_BRANCH,
            text::confirm_delete_remote_branch(&full),
        )
        .target(full)
        .ok(text::TITLE_DELETE_BRANCH)
        .danger()
        .open(window, cx, move |window, cx| {
            let (remote, branch) = (remote.clone(), branch.clone());
            run(window, cx, &|this, window, cx| {
                let (remote, branch) = (remote.clone(), branch.clone());
                let op = this.after_auto_fetch(move |r| {
                    let name = format!("{remote}/{branch}");
                    r.recorded(Kind::DeleteRemoteBranch { name }, |r| {
                        r.delete_remote_branch(&remote, &branch)
                    })
                });
                this.quick_op(text::TITLE_DELETE_BRANCH, window, cx, op);
            });
            true
        });
    }

    // ---- マージ・リベース ----

    /// `source` を `target` にマージする（`target` が今のブランチでなければ先にチェックアウトする）。
    pub fn ask_merge(
        &mut self,
        source: String,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        if self.stops_for_worktree(&target, window, cx) {
            return;
        }
        let no_ff = Opt::new(text::NO_FF, false);
        let squash = Opt::new(text::SQUASH, false);
        let run = Self::with_self(cx);
        let (nf, sq) = (no_ff.clone(), squash.clone());
        let switch_first = self.current_branch() != Some(target.as_str());
        let mut message = text::confirm_merge(&source, &target);
        if switch_first {
            message.push_str(&format!("（先に「{target}」をチェックアウトします）"));
        }
        Confirm::new(text::TITLE_MERGE, message)
            .target(format!("{source}  →  {target}"))
            .option(no_ff)
            .option(squash)
            .ok(text::TITLE_MERGE)
            .open(window, cx, move |window, cx| {
                let opts = MergeOptions {
                    no_ff: nf.get(),
                    squash: sq.get(),
                };
                let (source, target) = (source.clone(), target.clone());
                run(window, cx, &|this, window, cx| {
                    let (source, target) = (source.clone(), target.clone());
                    this.run_op(
                        text::TITLE_MERGE,
                        window,
                        cx,
                        move |r| {
                            let what = Kind::Merge {
                                source: source.clone(),
                                target: target.clone(),
                                squash: opts.squash,
                            };
                            r.recorded(what, |r| {
                                if switch_first {
                                    r.checkout_branch(&target)?;
                                }
                                r.merge(&source, opts)
                            })
                        },
                        |_, _, _, _| {},
                    );
                });
                true
            });
    }

    /// `branch` を `onto` の上にリベースする。
    pub fn ask_rebase(
        &mut self,
        branch: String,
        onto: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        if self.stops_for_worktree(&branch, window, cx) {
            return;
        }
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_REBASE, text::confirm_rebase(&branch, &onto))
            .target(format!("{branch}  →  {onto}"))
            .ok(text::TITLE_REBASE)
            .open(window, cx, move |window, cx| {
                let (branch, onto) = (branch.clone(), onto.clone());
                run(window, cx, &|this, window, cx| {
                    let (branch, onto) = (branch.clone(), onto.clone());
                    let switch_first = this.current_branch() != Some(branch.as_str());
                    this.run_op(
                        text::TITLE_REBASE,
                        window,
                        cx,
                        move |r| {
                            let what = Kind::Rebase {
                                branch: branch.clone(),
                                onto: onto.clone(),
                            };
                            r.recorded(what, |r| {
                                if switch_first {
                                    r.checkout_branch(&branch)?;
                                }
                                r.rebase(&onto)
                            })
                        },
                        |_, _, _, _| {},
                    );
                });
                true
            });
    }

    /// ブランチのラベルを別のラベルへドロップしたとき。
    pub fn ask_drop_branch(
        &mut self,
        dragged: String,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        if dragged == target {
            return;
        }
        let current = self.current_branch().unwrap_or("HEAD").to_string();
        let merge_label = text::merge_into_current(&dragged, &target);
        let rebase_label = text::rebase_current_onto(&dragged, &target);
        let labels: Vec<&'static str> = vec![leak(merge_label), leak(rebase_label)];
        let choice = Choice::new(labels, if target == current { 0 } else { 1 });
        let c = choice.clone();
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_MERGE,
            format!("「{dragged}」を「{target}」へドロップしました。"),
        )
        .choice(choice)
        .open(window, cx, move |window, cx| {
            let (dragged, target) = (dragged.clone(), target.clone());
            let pick = c.get();
            let run = run.clone();
            // 選択画面を閉じてから開かないと、直後に閉じられるのは次の確認画面になる。
            window.defer(cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    if pick == 0 {
                        this.ask_merge(dragged.clone(), target.clone(), window, cx);
                    } else {
                        this.ask_rebase(dragged.clone(), target.clone(), window, cx);
                    }
                });
            });
            true
        });
    }

    // ---- 途中で止まっている操作 ----

    pub fn ask_abort_in_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tidy_progress.is_some() {
            return self.ask_abort_tidy(window, cx);
        }
        let Some(ip) = self.in_progress else { return };
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_ABORT, text::CONFIRM_ABORT)
            .ok(text::ABORT)
            .danger()
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    this.quick_op(text::ABORT, window, cx, move |r| r.recorded_abort(ip));
                });
                true
            });
    }

    pub fn continue_in_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tidy_progress.is_some() {
            return self.continue_tidy(window, cx);
        }
        let Some(ip) = self.in_progress else { return };
        self.quick_op(text::CONTINUE, window, cx, move |r| {
            r.recorded_resume(|r| r.continue_in_progress(ip).map(drop))
        });
    }

    pub fn ask_skip_in_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tidy_progress.is_some() {
            return self.ask_skip_tidy(window, cx);
        }
        let Some(ip) = self.in_progress.filter(|ip| ip.can_skip()) else {
            return;
        };
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_SKIP, text::CONFIRM_SKIP)
            .ok(text::SKIP_COMMIT)
            .danger()
            .open(window, cx, move |window, cx| {
                run(window, cx, &|this, window, cx| {
                    this.quick_op(text::SKIP_COMMIT, window, cx, move |r| {
                        r.recorded_resume(|r| r.skip_in_progress(ip).map(drop))
                    });
                });
                true
            });
    }

    // ---- コンフリクトの解決 ----

    /// コンフリクトしているファイルを解決画面で開く。
    pub fn open_conflict(&mut self, path: String, cx: &mut Context<Self>) {
        self.open(
            OpenFile {
                target: gitops::DiffTarget::Conflict,
                path,
                old_path: None,
            },
            cx,
        );
    }

    /// ファイルごとどちらかの版にして解決済みにする。
    pub fn ask_resolve_with_side(
        &mut self,
        path: String,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side_name = match side {
            Side::Ours => text::OURS,
            Side::Theirs => text::THEIRS,
        };
        let ok = match side {
            Side::Ours => text::USE_OURS,
            Side::Theirs => text::USE_THEIRS,
        };
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_USE_SIDE,
            text::confirm_use_side(side_name, &path),
        )
        .target(path.clone())
        .ok(ok)
        .open(window, cx, move |window, cx| {
            let path = path.clone();
            run(window, cx, &|this, window, cx| {
                let path = path.clone();
                this.quick_op(ok, window, cx, move |r| r.resolve_with_side(&path, side));
            });
            true
        });
    }

    /// 作業ツリーの今の中身で解決済みにする。印が残っていれば確かめる。
    pub fn ask_mark_resolved(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.repo.has_conflict_markers(&path) {
            self.quick_op(text::MARK_RESOLVED, window, cx, move |r| {
                r.mark_resolved(&path)
            });
            return;
        }
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_MARK_RESOLVED, text::CONFIRM_MARKERS_LEFT)
            .target(path.clone())
            .ok(text::MARK_RESOLVED)
            .danger()
            .open(window, cx, move |window, cx| {
                let path = path.clone();
                run(window, cx, &|this, window, cx| {
                    let path = path.clone();
                    this.quick_op(text::MARK_RESOLVED, window, cx, move |r| {
                        r.mark_resolved(&path)
                    });
                });
                true
            });
    }

    /// 解決画面で選んだとおりにファイルを書き直し、解決済みにする。
    pub fn save_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.conflict.clone() else {
            return;
        };
        let Some(file) = c.file.as_ref().filter(|_| c.all_picked()) else {
            return;
        };
        let content = file.resolve(&c.picks);
        let path = c.path.clone();
        self.run_op(
            text::SAVE_AND_RESOLVE,
            window,
            cx,
            move |r| r.save_resolution(&path, &content),
            |this, resolved, _, cx| {
                if resolved {
                    this.close_diff(cx);
                }
            },
        );
    }

    /// ファイルを OS で関連付けられたアプリで開く。
    pub fn open_in_editor(&mut self, path: String, cx: &mut Context<Self>) {
        cx.open_with_system(&self.repo.root().join(path));
    }

    // ---- リモート ----

    pub fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_pull_report(cx);
        let op = self.after_auto_fetch(|r| r.fetch(true));
        self.run_op(text::FETCH, window, cx, op, |this, _, _, _| {
            this.note_fetched(&this.refs.remotes.clone())
        });
    }

    pub fn ask_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let Some(branch) = self.current_branch().map(str::to_string) else {
            dialogs::notify_error(window, cx, text::DETACHED_HEAD);
            return;
        };
        let rebase = Opt::new(text::PULL_REBASE, false);
        let rb = rebase.clone();
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_PULL, text::confirm_pull(&branch))
            .target(branch.clone())
            .option(rebase)
            .ok(text::PULL)
            .open(window, cx, move |window, cx| {
                let rebase = rb.get();
                run(window, cx, &|this, window, cx| {
                    this.clear_pull_report(cx);
                    let what = Kind::Pull {
                        branch: branch.clone(),
                    };
                    let op = this
                        .after_auto_fetch(move |r| r.recorded(what, |r| r.pull(rebase).map(drop)));
                    this.quick_op(text::PULL, window, cx, op);
                });
                true
            });
    }

    pub fn ask_push(
        &mut self,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(branch) = branch.or_else(|| self.current_branch().map(str::to_string)) else {
            dialogs::notify_error(window, cx, text::DETACHED_HEAD);
            return;
        };
        if self.refs.remotes.is_empty() {
            dialogs::notify_error(window, cx, text::NO_UPSTREAM_REMOTE);
            return;
        }
        let local = self.refs.find(&format!("refs/heads/{branch}")).cloned();
        let upstream_remote = local
            .as_ref()
            .and_then(|l| l.upstream.as_ref())
            .and_then(|u| {
                self.refs
                    .remotes
                    .iter()
                    .find(|r| u.starts_with(&format!("{r}/")))
                    .cloned()
            });
        let has_upstream = upstream_remote.is_some();
        let default_remote = upstream_remote
            .or_else(|| self.refs.remotes.iter().find(|r| *r == "origin").cloned())
            .unwrap_or_else(|| self.refs.remotes[0].clone());
        let remote_choice = Choice::new(
            self.refs.remotes.iter().map(|r| leak(r.clone())).collect(),
            self.refs
                .remotes
                .iter()
                .position(|r| *r == default_remote)
                .unwrap_or(0),
        );
        let set_upstream = Opt::new(text::SET_UPSTREAM, !has_upstream);
        let force = Opt::new(text::FORCE_WITH_LEASE, false);
        let (rc, su, fo) = (remote_choice.clone(), set_upstream.clone(), force.clone());
        let remotes = self.refs.remotes.clone();
        let run = Self::with_self(cx);
        let mut dialog = Confirm::new(
            text::TITLE_PUSH,
            text::confirm_push(&branch, &default_remote),
        )
        .target(branch.clone());
        if remotes.len() > 1 {
            dialog = dialog.choice(remote_choice);
        }
        dialog
            .option(set_upstream)
            .option(force)
            .ok(text::PUSH)
            .open(window, cx, move |window, cx| {
                let opts = PushOptions {
                    remote: remotes[rc.get().min(remotes.len() - 1)].clone(),
                    branch: branch.clone(),
                    set_upstream: su.get(),
                    force_with_lease: fo.get(),
                };
                run(window, cx, &|this, window, cx| {
                    let opts = opts.clone();
                    if opts.force_with_lease {
                        // 強制プッシュはもう一度、対象をはっきり見せて確認する
                        let run2 = Self::with_self(cx);
                        Confirm::new(text::TITLE_PUSH, text::confirm_force_push(&opts.branch))
                            .target(format!("{} → {}", opts.branch, opts.remote))
                            .ok(text::PUSH)
                            .danger()
                            .open(window, cx, move |window, cx| {
                                let opts = opts.clone();
                                run2(window, cx, &|this, window, cx| {
                                    let opts = opts.clone();
                                    let op = this.after_auto_fetch(move |r| push(r, &opts));
                                    this.quick_op(text::PUSH, window, cx, op);
                                });
                                true
                            });
                    } else {
                        let op = this.after_auto_fetch(move |r| push(r, &opts));
                        this.quick_op(text::PUSH, window, cx, op);
                    }
                });
                true
            });
    }

    pub fn open_pull_request_page(&mut self, branch: String, cx: &mut Context<Self>) {
        let remote = self
            .refs
            .find(&format!("refs/heads/{branch}"))
            .and_then(|l| l.upstream.clone())
            .and_then(|u| {
                self.refs
                    .remotes
                    .iter()
                    .find(|r| u.starts_with(&format!("{r}/")))
                    .cloned()
            })
            .or_else(|| self.refs.remotes.first().cloned());
        let Some(remote) = remote else { return };
        if let Ok(Some(url)) = self.repo.remote_url(&remote)
            && let Some(page) = gitops::github_compare_url(&url, &branch)
        {
            cx.open_url(&page);
        }
    }

    pub fn has_github_remote(&self) -> bool {
        self.refs.remotes.iter().any(|r| {
            matches!(self.repo.remote_url(r), Ok(Some(u)) if gitops::github_repo_url(&u).is_some())
        })
    }

    // ---- タグ ----

    pub fn ask_create_tag(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = Field::new(text::TAG_NAME, "", window, cx);
        let message = Field::new(text::TAG_MESSAGE, "", window, cx);
        let (n, m) = (name.clone(), message.clone());
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_CREATE_TAG,
            format!("コミット {} にタグを付けます。", short(&hash)),
        )
        .field(name)
        .field(message)
        .ok(text::TITLE_CREATE_TAG)
        .open(window, cx, move |window, cx| {
            let name = n.value(cx);
            if name.is_empty() {
                dialogs::notify_error(window, cx, text::BRANCH_NAME_EMPTY);
                return false;
            }
            let msg = m.value(cx);
            let hash = hash.clone();
            run(window, cx, &|this, window, cx| {
                let (name, msg, hash) = (name.clone(), msg.clone(), hash.clone());
                this.quick_op(text::TITLE_CREATE_TAG, window, cx, move |r| {
                    let what = Kind::CreateTag { name: name.clone() };
                    let msg = (!msg.is_empty()).then_some(msg.as_str());
                    r.recorded(what, |r| r.create_tag(&name, &hash, msg))
                });
            });
            true
        });
    }

    pub fn ask_delete_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_DELETE_TAG, text::confirm_delete_tag(&name))
            .target(name.clone())
            .ok(text::TITLE_DELETE_TAG)
            .danger()
            .open(window, cx, move |window, cx| {
                let name = name.clone();
                run(window, cx, &|this, window, cx| {
                    let name = name.clone();
                    this.quick_op(text::TITLE_DELETE_TAG, window, cx, move |r| {
                        let what = Kind::DeleteTag { name: name.clone() };
                        r.recorded(what, |r| r.delete_tag(&name))
                    });
                });
                true
            });
    }

    pub fn push_tag(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self
            .refs
            .remotes
            .iter()
            .find(|r| *r == "origin")
            .or(self.refs.remotes.first())
            .cloned()
        else {
            dialogs::notify_error(window, cx, text::NO_UPSTREAM_REMOTE);
            return;
        };
        let run = Self::with_self(cx);
        Confirm::new(
            text::PUSH_TAG,
            format!("タグ「{name}」を {remote} へプッシュします。"),
        )
        .target(name.clone())
        .ok(text::PUSH)
        .open(window, cx, move |window, cx| {
            let (name, remote) = (name.clone(), remote.clone());
            run(window, cx, &|this, window, cx| {
                let (name, remote) = (name.clone(), remote.clone());
                let op = this.after_auto_fetch(move |r| {
                    let what = Kind::PushTag {
                        name: name.clone(),
                        remote: remote.clone(),
                    };
                    r.recorded(what, |r| r.push_tag(&remote, &name).map(drop))
                });
                this.quick_op(text::PUSH_TAG, window, cx, op);
            });
            true
        });
    }

    // ---- コミット操作 ----

    pub fn ask_cherry_pick(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_CHERRY_PICK,
            text::confirm_cherry_pick(short(&hash)),
        )
        .ok(text::CHERRY_PICK)
        .open(window, cx, move |window, cx| {
            let hash = hash.clone();
            run(window, cx, &|this, window, cx| {
                let hash = hash.clone();
                let commit = this.commit_title(&hash);
                this.quick_op(text::TITLE_CHERRY_PICK, window, cx, move |r| {
                    let what = Kind::CherryPick { commit };
                    r.recorded(what, |r| r.cherry_pick(&hash).map(drop))
                });
            });
            true
        });
    }

    pub fn ask_revert(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_REVERT, text::confirm_revert(short(&hash)))
            .ok(text::REVERT)
            .open(window, cx, move |window, cx| {
                let hash = hash.clone();
                run(window, cx, &|this, window, cx| {
                    let hash = hash.clone();
                    let commit = this.commit_title(&hash);
                    this.quick_op(text::TITLE_REVERT, window, cx, move |r| {
                        r.recorded(Kind::Revert { commit }, |r| r.revert(&hash).map(drop))
                    });
                });
                true
            });
    }

    pub fn ask_reset(&mut self, hash: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.stops_for_bisect(window, cx) {
            return;
        }
        let branch = self.current_branch().unwrap_or("HEAD").to_string();
        let choice = Choice::new(
            vec![text::RESET_SOFT, text::RESET_MIXED, text::RESET_HARD],
            1,
        );
        let c = choice.clone();
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_RESET,
            text::confirm_reset(&branch, short(&hash)),
        )
        .target(format!("{branch}  →  {}", short(&hash)))
        .choice(choice)
        .ok(text::TITLE_RESET)
        .danger()
        .open(window, cx, move |window, cx| {
            let mode = match c.get() {
                0 => ResetMode::Soft,
                1 => ResetMode::Mixed,
                _ => ResetMode::Hard,
            };
            let hash = hash.clone();
            let branch = branch.clone();
            run(window, cx, &|this, window, cx| {
                let hash = hash.clone();
                if mode == ResetMode::Hard {
                    // hard リセットは変更が消えるので、もう一度確認する
                    let run2 = Self::with_self(cx);
                    let of = branch.clone();
                    Confirm::new(
                        text::TITLE_RESET,
                        format!(
                            "{}\n{}",
                            text::RESET_HARD,
                            text::confirm_reset(&branch, short(&hash))
                        ),
                    )
                    .target(format!("{branch}  →  {}", short(&hash)))
                    .ok(text::TITLE_RESET)
                    .danger()
                    .open(window, cx, move |window, cx| {
                        let (hash, branch) = (hash.clone(), of.clone());
                        run2(window, cx, &|this, window, cx| {
                            this.reset(branch.clone(), hash.clone(), mode, window, cx)
                        });
                        true
                    });
                } else {
                    this.reset(branch.clone(), hash, mode, window, cx);
                }
            });
            true
        });
    }

    fn reset(
        &mut self,
        branch: String,
        hash: String,
        mode: ResetMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_op(text::TITLE_RESET, window, cx, move |r| {
            let what = Kind::Reset {
                branch,
                to: short(&hash).to_string(),
                mode: mode.into(),
            };
            r.recorded(what, |r| r.reset(&hash, mode))
        });
    }

    /// 記録に出す、コミットの短いハッシュと件名。
    fn commit_title(&self, hash: &str) -> String {
        match self.index_of.get(hash) {
            Some(i) => format!("{} {}", short(hash), self.commits[*i].subject),
            None => short(hash).to_string(),
        }
    }

    // ---- スタッシュ ----

    fn stash_message(&self, selector: &str) -> String {
        let mut all = self.refs.stashes.iter();
        all.find(|s| s.selector == selector)
            .map(|s| s.message.clone())
            .unwrap_or_default()
    }

    pub fn ask_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = Field::new(text::STASH_MESSAGE, "", window, cx);
        let untracked = Opt::new(text::INCLUDE_UNTRACKED, true);
        let (m, u) = (message.clone(), untracked.clone());
        let run = Self::with_self(cx);
        Confirm::new(
            text::TITLE_STASH,
            "作業ツリーの変更をスタッシュに退避します。",
        )
        .field(message)
        .option(untracked)
        .ok(text::STASH)
        .open(window, cx, move |window, cx| {
            let (msg, untracked) = (m.value(cx), u.get());
            run(window, cx, &|this, window, cx| {
                let msg = msg.clone();
                this.quick_op(text::TITLE_STASH, window, cx, move |r| {
                    let what = Kind::Stash {
                        message: msg.clone(),
                    };
                    r.recorded(what, |r| r.stash_push(&msg, untracked))
                });
            });
            true
        });
    }

    pub fn stash_apply(
        &mut self,
        selector: String,
        pop: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = if pop {
            text::STASH_POP
        } else {
            text::STASH_APPLY
        };
        let message = self.stash_message(&selector);
        self.quick_op(what, window, cx, move |r| {
            r.recorded(Kind::ApplyStash { message, pop }, |r| match pop {
                true => r.stash_pop(&selector),
                false => r.stash_apply(&selector),
            })
        });
    }

    pub fn ask_stash_drop(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_DROP_STASH, text::confirm_drop_stash(&selector))
            .target(selector.clone())
            .ok(text::TITLE_DROP_STASH)
            .danger()
            .open(window, cx, move |window, cx| {
                let selector = selector.clone();
                run(window, cx, &|this, window, cx| {
                    let selector = selector.clone();
                    let message = this.stash_message(&selector);
                    this.quick_op(text::TITLE_DROP_STASH, window, cx, move |r| {
                        let what = Kind::DropStash { message };
                        r.recorded(what, |r| r.stash_drop(&selector))
                    });
                });
                true
            });
    }

    // ---- ステージング ----

    pub fn stage_paths(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_op(text::STAGE, window, cx, move |r| {
            let p: Vec<&str> = paths.iter().map(String::as_str).collect();
            r.stage(&p)
        });
    }

    pub fn unstage_paths(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_op(text::UNSTAGE, window, cx, move |r| {
            let p: Vec<&str> = paths.iter().map(String::as_str).collect();
            r.unstage(&p)
        });
    }

    pub fn stage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_op(text::STAGE_ALL, window, cx, |r| r.stage_all());
    }

    pub fn unstage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_op(text::UNSTAGE_ALL, window, cx, |r| r.unstage_all());
    }

    /// 未ステージの変更を破棄する（未追跡のファイルは削除される）。
    pub fn ask_discard(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let untracked: Vec<String> = paths
            .iter()
            .filter(|p| {
                self.status.unstaged.iter().any(|e| {
                    &e.change.path == *p && e.change.kind == crate::git::ChangeKind::Untracked
                })
            })
            .cloned()
            .collect();
        let tracked: Vec<String> = paths
            .iter()
            .filter(|p| !untracked.contains(p))
            .cloned()
            .collect();
        let target = if paths.len() <= 8 {
            paths.join("\n")
        } else {
            format!("{}\n…ほか {} 件", paths[..8].join("\n"), paths.len() - 8)
        };
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_DISCARD, text::confirm_discard(&paths))
            .target(target)
            .ok(text::DISCARD)
            .danger()
            .open(window, cx, move |window, cx| {
                let (tracked, untracked) = (tracked.clone(), untracked.clone());
                run(window, cx, &|this, window, cx| {
                    let (tracked, untracked) = (tracked.clone(), untracked.clone());
                    this.quick_op(text::TITLE_DISCARD, window, cx, move |r| {
                        let t: Vec<&str> = tracked.iter().map(String::as_str).collect();
                        let u: Vec<&str> = untracked.iter().map(String::as_str).collect();
                        let what = Kind::Discard {
                            first: t.iter().chain(&u).next().unwrap_or(&"").to_string(),
                            count: t.len() + u.len(),
                        };
                        r.recorded(what, |r| r.discard(&t, &u))
                    });
                });
                true
            });
    }

    /// 差分ビューの hunk をステージ（または取り消し）する。
    pub fn stage_hunk(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hunk) = self.diff.as_ref().and_then(|d| d.hunks.get(index)) else {
            return;
        };
        let lines = hunk.lines.iter().enumerate();
        let picked = lines
            .filter(|(_, l)| is_change(l.kind))
            .map(|(i, _)| (index, i))
            .collect();
        let what = match self.staged_open() {
            true => text::UNSTAGE_HUNK,
            false => text::STAGE_HUNK,
        };
        self.stage_lines(what, picked, window, cx);
    }

    /// 選んだ行をステージ（または取り消し）する。
    pub fn stage_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let what = match self.staged_open() {
            true => text::UNSTAGE_LINES,
            false => text::STAGE_LINES,
        };
        self.stage_lines(what, self.line_picks.lines.clone(), window, cx);
    }

    fn staged_open(&self) -> bool {
        let file = self.open_file.as_ref();
        file.is_some_and(|f| f.target == DiffTarget::Staged)
    }

    fn stage_lines(
        &mut self,
        what: &str,
        picked: Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(diff), Some(file)) = (self.diff.clone(), self.open_file.clone()) else {
            return;
        };
        let opened = file.clone();
        // 差分は画面のものと同じ中身。別のスレッドに渡すので写す
        let diff = (*diff).clone();
        self.run_op(
            what,
            window,
            cx,
            move |r| {
                let old = file.old_path.as_deref();
                r.stage_lines(&file.target, &file.path, old, &diff, &picked)
            },
            move |this, end, window, cx| {
                // 終わるまでに、ほかのファイルを開いていることがある
                let still_open = this.open_file.as_ref() == Some(&opened);
                if still_open {
                    this.line_picks = LinePicks::none(end == LinesStaged::Stale);
                }
                if end == LinesStaged::Stale {
                    dialogs::notify_error(window, cx, text::PICKS_LOST);
                }
            },
        );
    }

    // ---- 書き出し ----

    pub fn ask_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else {
            return;
        };
        let files = detail.files.clone();
        let rev = detail.hash.clone();
        let repo_name = self
            .repo
            .root()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "export".into());
        let name =
            crate::git::ops::export_dir_name(&repo_name, self.comparison_base.as_deref(), &rev);
        let n = files
            .iter()
            .filter(|f| f.kind != crate::git::ChangeKind::Deleted)
            .count();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(text::TITLE_EXPORT.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(parent) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |_this, window, cx| {
                let run = Self::with_self(cx);
                let dest_s = parent.join(&name).display().to_string();
                Confirm::new(text::TITLE_EXPORT, text::confirm_export(n))
                    .target(dest_s)
                    .ok(text::EXPORT_FILES)
                    .open(window, cx, move |window, cx| {
                        let (files, rev, parent, name) =
                            (files.clone(), rev.clone(), parent.clone(), name.clone());
                        run(window, cx, &|this, window, cx| {
                            let (files, rev, parent, name) =
                                (files.clone(), rev.clone(), parent.clone(), name.clone());
                            this.run_op(
                                text::TITLE_EXPORT,
                                window,
                                cx,
                                move |r| r.export_files_to_new_dir(&rev, &files, &parent, &name),
                                move |_, (dir, n), window, cx| {
                                    dialogs::notify_success(
                                        window,
                                        cx,
                                        &text::exported(n, &dir.display().to_string()),
                                    );
                                },
                            );
                        });
                        true
                    });
            })
            .ok();
        })
        .detach();
    }
}

impl RepoView {
    /// そのファイルを変えたコミットの一覧を出す。選ぶとそのコミットへ移る。
    pub fn show_file_history(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        use crate::ui::theme::{Palette, hex};
        use gpui_kit::component::WindowExt as _;
        let repo = self.repo.clone();
        let p = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { repo.file_log(&p, 500) })
                .await;
            this.update_in(cx, |this, window, cx| {
                let commits = match result {
                    Ok(c) => c,
                    Err(e) => {
                        dialogs::show_git_error(window, cx, &text::failed(text::FILE_HISTORY), &e);
                        return;
                    }
                };
                let view = cx.entity().downgrade();
                let loaded: std::collections::HashSet<String> =
                    this.index_of.keys().cloned().collect();
                let title = text::file_history_title(&path);
                window.open_dialog(cx, move |dialog, _w, _cx| {
                    let mut list = div()
                        .id("file-history")
                        .flex()
                        .flex_col()
                        .max_h(px(460.))
                        .overflow_y_scroll();
                    for (i, c) in commits.iter().enumerate() {
                        let hash = c.hash.clone();
                        let in_list = loaded.contains(&hash);
                        let v = view.clone();
                        let subject = if in_list {
                            c.subject.clone()
                        } else {
                            format!("{} {}", c.subject, text::NOT_IN_LIST)
                        };
                        list = list.child(
                            div()
                                .id(("hist", i))
                                .flex()
                                .flex_row()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(hex(Palette::RAISED)))
                                .on_click(move |_, window, cx| {
                                    if in_list {
                                        v.update(cx, |this, cx| this.select_commit_hash(&hash, cx))
                                            .ok();
                                        window.close_dialog(cx);
                                    }
                                })
                                .child(
                                    div()
                                        .w(px(70.))
                                        .font_family(dialogs::MONO)
                                        .child(c.short_hash().to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(subject),
                                )
                                .child(div().w(px(110.)).child(c.author_name.clone()))
                                .child(div().w(px(120.)).child(text::format_date(c.author_time))),
                        );
                    }
                    dialog
                        .title(title.clone())
                        .w(px(760.))
                        .bg(crate::ui::theme::dialog_bg())
                        .child(list)
                });
            })
            .ok();
        })
        .detach();
    }

    /// このリポジトリだけのコミットの作者（名前・メールアドレス）を設定する。
    pub fn ask_repo_author(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name0 = self
            .repo
            .config_get_local("user.name")
            .ok()
            .flatten()
            .unwrap_or_default();
        let email0 = self
            .repo
            .config_get_local("user.email")
            .ok()
            .flatten()
            .unwrap_or_default();
        let name = Field::new(text::AUTHOR_NAME, &name0, window, cx);
        let email = Field::new(text::AUTHOR_EMAIL, &email0, window, cx);
        let (n, e) = (name.clone(), email.clone());
        let run = Self::with_self(cx);
        Confirm::new(text::TITLE_REPO_AUTHOR, text::REPO_AUTHOR_HINT)
            .target(self.repo.root().display().to_string())
            .field(name)
            .field(email)
            .ok(text::SAVE)
            .open(window, cx, move |window, cx| {
                let (name, email) = (n.value(cx), e.value(cx));
                run(window, cx, &|this, window, cx| {
                    let (name, email) = (name.clone(), email.clone());
                    this.quick_op(text::TITLE_REPO_AUTHOR, window, cx, move |r| {
                        r.config_set_local("user.name", &name)?;
                        r.config_set_local("user.email", &email)
                    });
                });
                true
            });
    }
}

fn push(repo: &Repo, opts: &PushOptions) -> GitResult<()> {
    let what = Kind::Push {
        branch: opts.branch.clone(),
        remote: opts.remote.clone(),
    };
    repo.recorded(what, |r| r.push(opts).map(drop))
}

/// 選択肢の文言を `'static` にする（ダイアログを開くたびに数個だけ作られる）。
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
