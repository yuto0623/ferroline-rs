//! 右クリックメニュー（仕様書 6 章: 対象ごとに出し分ける）。

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use crate::filter::Rule;
use crate::git::submodule::Submodule;
use crate::git::worktree::Worktree;
use crate::git::{RefKind, RefLabel, Side, StashEntry};
use crate::settings::{ListColumn, ShownColumns};
use crate::text;
use crate::ui::file_list::FileGroup;
use crate::ui::repo_view::RepoView;

fn item(
    view: &WeakEntity<RepoView>,
    label: impl Into<SharedString>,
    f: impl Fn(&mut RepoView, &mut Window, &mut Context<RepoView>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        view.update(cx, |this, cx| f(this, window, cx)).ok();
    })
}

/// 表示するブランチを絞り込む項目。
fn filter_items(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    label: &RefLabel,
    cx: &App,
) -> PopupMenu {
    let Some(v) = view.upgrade() else { return menu };
    let v = v.read(cx);
    let filter = &v.filter;
    let hidden = filter.hides(label);
    let is_only = filter.only().is_some() && !hidden;
    let name = label.branch_key().unwrap_or_default();
    let related = matches!(filter.rule(), Some(Rule::Related { .. }));
    let only = if is_only {
        item(view, text::SHOW_ALL_BRANCHES, |this, _, cx| {
            this.show_all_branches(cx)
        })
        .icon(IconName::Eye)
    } else {
        let l = label.clone();
        item(view, text::SHOW_ONLY_BRANCH, move |this, _, cx| {
            this.show_only_branch(&l, cx)
        })
        .icon(IconName::Funnel)
    };
    let (title, icon) = if hidden {
        let by_rule = filter.hidden_by_rule(name);
        let title = if by_rule {
            text::ADD_TO_VIEW
        } else {
            text::SHOW_HIDDEN_BRANCH
        };
        (title, IconName::Eye)
    } else {
        (text::HIDE_BRANCH, IconName::EyeOff)
    };
    let (l, l2) = (label.clone(), label.clone());
    let mut menu = menu.separator();
    // もうこのブランチのつながりを見ているなら出さない
    if !(related && filter.focus() == Some(name)) {
        menu = menu.item(
            item(view, text::SHOW_RELATED, move |this, _, cx| {
                this.show_related_branches(&l2, cx)
            })
            .icon(IconName::GitBranch),
        );
    }
    menu = menu
        .item(only)
        .item(item(view, title, move |this, _, cx| this.toggle_branch(&l, cx)).icon(icon));
    if related && filter.can_fix_origin(name) {
        let name = name.to_string();
        menu = menu.item(
            item(view, text::FIX_ORIGIN, move |this, w, cx| {
                this.ask_origin(name.clone(), w, cx)
            })
            .icon(IconName::Pencil),
        );
    }
    menu
}

/// プルリクエストの見出しのメニュー。GitHub のリモートが 2 つ以上あるときに、見る先を選ぶ。
pub fn pulls_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, cx: &App) -> PopupMenu {
    let Some(v) = view.upgrade() else { return menu };
    let sources = v.read(cx).pull_sources();
    let mut menu = menu.item(
        item(view, text::PULLS_REFRESH, |this, _, cx| {
            this.check_pulls(true, cx)
        })
        .icon(IconName::RefreshCw),
    );
    if sources.len() > 1 {
        menu = menu.separator();
        // 先頭が、いま見ているもの
        for (i, (remote, repo)) in sources.into_iter().enumerate() {
            let label = text::pulls_from(&format!("{}/{}", repo.owner, repo.repo));
            let pick = item(view, label, move |this, _, cx| {
                this.choose_pull_source(remote.clone(), cx)
            });
            menu = menu.item(if i == 0 {
                pick.icon(IconName::Check)
            } else {
                pick
            });
        }
    }
    menu
}

pub fn pull_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, number: u64, cx: &App) -> PopupMenu {
    let link = view.upgrade().and_then(|v| v.read(cx).pull_link(number));
    let menu = menu
        .item(
            item(view, text::PULL_CHECK_OUT_MENU, move |this, w, cx| {
                this.ask_open_pull(number, w, cx)
            })
            .icon(IconName::Download),
        )
        .item(
            item(view, text::PULL_ON_GITHUB, move |this, _, cx| {
                this.open_pull_page(Some(number), cx)
            })
            .icon(IconName::ExternalLink),
        );
    match link {
        Some(link) => menu.item(copy_item(text::PULL_COPY_LINK, link)),
        None => menu,
    }
}

fn copy_item(label: &'static str, value: String) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
    })
}

/// コミットの行のメニュー。
#[allow(clippy::too_many_arguments)]
pub fn commit_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    hash: &str,
    subject: &str,
    labels: &[RefLabel],
    current: Option<&str>,
    selected_other: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let h = hash.to_string();
    menu = menu
        .item(item(view, text::CREATE_BRANCH_HERE, {
            let h = h.clone();
            move |this, w, cx| this.ask_create_branch(h.clone(), w, cx)
        }))
        .item(item(view, text::CREATE_TAG_HERE, {
            let h = h.clone();
            move |this, w, cx| this.ask_create_tag(h.clone(), w, cx)
        }))
        .item(item(view, text::CHECKOUT_COMMIT, {
            let h = h.clone();
            move |this, w, cx| this.ask_checkout_commit(h.clone(), w, cx)
        }))
        .separator()
        .item(item(view, text::CHERRY_PICK, {
            let h = h.clone();
            move |this, w, cx| this.ask_cherry_pick(h.clone(), w, cx)
        }))
        .item(item(view, text::REVERT, {
            let h = h.clone();
            move |this, w, cx| this.ask_revert(h.clone(), w, cx)
        }))
        .item(item(view, text::RESET_TO_HERE, {
            let h = h.clone();
            move |this, w, cx| this.ask_reset(h.clone(), w, cx)
        }))
        .item(item(view, text::TIDY_FROM_HERE, {
            let h = h.clone();
            move |this, w, cx| this.ask_tidy(h.clone(), w, cx)
        }))
        .separator()
        .item(
            item(view, text::FIND_BUG, {
                let h = h.clone();
                move |this, w, cx| this.ask_bisect(h.clone(), w, cx)
            })
            .icon(IconName::Bug),
        );
    if selected_other {
        menu = menu
            .separator()
            .item(item(view, text::COMPARE_WITH_SELECTED, {
                let h = h.clone();
                move |this, _w, cx| this.compare_with_selected(h.clone(), cx)
            }));
    }
    menu = menu
        .separator()
        .item(copy_item(text::COPY_HASH, h.clone()))
        .item(copy_item(text::COPY_MESSAGE, subject.to_string()));

    // このコミットに付いているブランチ・タグの操作は小メニューにまとめる
    for label in labels {
        let title = match &label.kind {
            RefKind::Branch => format!("ブランチ {}", label.name),
            RefKind::Remote { .. } => format!("リモートブランチ {}", label.name),
            RefKind::Tag { .. } => format!("タグ {}", label.name),
        };
        let view = view.clone();
        let label = label.clone();
        let current = current.map(str::to_string);
        menu = menu
            .separator()
            .submenu(title, window, cx, move |m, _w, cx| {
                ref_menu_items(m, &view, &label, current.as_deref(), cx)
            });
    }
    menu
}

/// ブランチ・タグのメニュー項目。
pub fn ref_menu_items(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    label: &RefLabel,
    current: Option<&str>,
    cx: &App,
) -> PopupMenu {
    let l = label.clone();
    match &label.kind {
        RefKind::Branch => {
            let name = label.name.clone();
            let is_current = current == Some(name.as_str());
            if !is_current {
                menu = menu.item(item(view, text::CHECKOUT, {
                    let l = l.clone();
                    move |this, w, cx| this.ask_checkout(&l, w, cx)
                }));
                if let Some(v) = view.upgrade() {
                    let v = v.read(cx);
                    let n = name.clone();
                    if v.can_open_beside(&l) {
                        menu = menu.item(
                            item(view, text::OPEN_IN_WORKTREE, move |this, w, cx| {
                                this.ask_add_worktree(n.clone(), w, cx)
                            })
                            .icon(IconName::FolderTree),
                        );
                    } else if let Some(t) = v.worktree_of(&n).filter(|t| !t.missing) {
                        let path = t.path.clone();
                        menu = menu.item(
                            item(view, text::OPEN_WORKTREE_TAB, move |this, _, cx| {
                                this.open_in_tab(path.clone(), cx)
                            })
                            .icon(IconName::FolderGit2),
                        );
                    }
                }
                if let Some(cur) = current {
                    let cur = cur.to_string();
                    menu = menu
                        .item(item(view, text::merge_into_current(&name, &cur), {
                            let (n, c) = (name.clone(), cur.clone());
                            move |this, w, cx| this.ask_merge(n.clone(), c.clone(), w, cx)
                        }))
                        .item(item(view, text::rebase_current_onto(&cur, &name), {
                            let (n, c) = (name.clone(), cur.clone());
                            move |this, w, cx| this.ask_rebase(c.clone(), n.clone(), w, cx)
                        }));
                }
            }
            menu = menu
                .item(item(view, text::PUSH, {
                    let n = name.clone();
                    move |this, w, cx| this.ask_push(Some(n.clone()), w, cx)
                }))
                .item(item(view, text::OPEN_PR, {
                    let n = name.clone();
                    move |this, _w, cx| this.open_pull_request_page(n.clone(), cx)
                }));
            menu = filter_items(menu, view, label, cx).separator().item(item(
                view,
                text::RENAME_BRANCH,
                {
                    let n = name.clone();
                    move |this, w, cx| this.ask_rename_branch(n.clone(), w, cx)
                },
            ));
            if !is_current {
                menu = menu.item(
                    item(view, text::DELETE_BRANCH, {
                        let n = name.clone();
                        move |this, w, cx| this.ask_delete_branch(n.clone(), w, cx)
                    })
                    .danger(),
                );
            }
            menu = menu
                .separator()
                .item(copy_item(text::COPY_HASH, label.target.clone()));
        }
        RefKind::Remote { .. } => {
            menu = menu.item(item(view, text::CHECKOUT_REMOTE, {
                let l = l.clone();
                move |this, w, cx| this.ask_checkout_remote(&l, w, cx)
            }));
            if let Some(cur) = current {
                let cur = cur.to_string();
                let name = label.name.clone();
                menu = menu
                    .item(item(view, text::merge_into_current(&name, &cur), {
                        let (n, c) = (name.clone(), cur.clone());
                        move |this, w, cx| this.ask_merge(n.clone(), c.clone(), w, cx)
                    }))
                    .item(item(view, text::rebase_current_onto(&cur, &name), {
                        let (n, c) = (name.clone(), cur.clone());
                        move |this, w, cx| this.ask_rebase(c.clone(), n.clone(), w, cx)
                    }));
            }
            menu = filter_items(menu, view, label, cx).separator().item(
                item(view, text::DELETE_REMOTE_BRANCH, {
                    let l = l.clone();
                    move |this, w, cx| this.ask_delete_remote_branch(&l, w, cx)
                })
                .danger(),
            );
        }
        RefKind::Tag { .. } => {
            let name = label.name.clone();
            menu = menu
                .item(item(view, text::PUSH_TAG, {
                    let n = name.clone();
                    move |this, w, cx| this.push_tag(n.clone(), w, cx)
                }))
                .item(
                    item(view, text::DELETE_TAG, {
                        let n = name.clone();
                        move |this, w, cx| this.ask_delete_tag(n.clone(), w, cx)
                    })
                    .danger(),
                );
        }
    }
    menu
}

/// サイドバーの「リモート」の見出しのメニュー。
pub fn remotes_menu(menu: PopupMenu, view: &WeakEntity<RepoView>) -> PopupMenu {
    menu.item(
        item(view, text::ADD_REMOTE, |this, w, cx| {
            this.ask_add_remote(w, cx)
        })
        .icon(IconName::Plus),
    )
}

/// サイドバーの worktree のメニュー。
pub fn worktree_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    w: &Worktree,
    here: bool,
) -> PopupMenu {
    let [p1, p2, p3] = [(); 3].map(|_| w.path.clone());
    if !here && !w.missing && !w.bare {
        menu = menu.item(
            item(view, text::OPEN_IN_TAB, move |this, _, cx| {
                this.open_in_tab(p1.clone(), cx)
            })
            .icon(IconName::FolderGit2),
        );
    }
    if !w.missing {
        menu = menu.item(
            item(view, text::SHOW_IN_FILE_MANAGER, move |_, _, cx| {
                cx.open_with_system(&p2)
            })
            .icon(IconName::FolderOpen),
        );
    }
    menu = menu.item(copy_item(text::COPY_PATH, w.path.display().to_string()));
    // もとの作業フォルダは消せないので、出さない
    if w.main {
        return menu;
    }
    let title = if w.missing {
        text::FORGET_WORKTREE
    } else {
        text::REMOVE_WORKTREE
    };
    menu.separator().item(
        item(view, title, move |this, w, cx| {
            this.ask_remove_worktree(p3.clone(), w, cx)
        })
        .icon(IconName::X)
        .danger(),
    )
}

/// サイドバーのサブモジュールのメニュー。
pub fn submodule_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    s: &Submodule,
    moved: bool,
) -> PopupMenu {
    if moved || !s.fetched {
        let title = if s.fetched {
            text::ALIGN_SUBMODULE
        } else {
            text::GET_SUBMODULE
        };
        let path = s.path.clone();
        menu = menu.item(
            item(view, title, move |this, w, cx| {
                this.ask_align_submodule(path.clone(), w, cx)
            })
            .icon(IconName::RefreshCw),
        );
    }
    let [p1, p2] = [(); 2].map(|_| s.path.clone());
    if s.fetched {
        menu = menu.item(
            item(view, text::OPEN_IN_TAB, move |this, _, cx| {
                this.open_in_tab(this.repo.submodule_dir(&p1), cx)
            })
            .icon(IconName::FolderGit2),
        );
    }
    menu.item(
        item(view, text::SHOW_IN_FILE_MANAGER, move |this, _, cx| {
            cx.open_with_system(&this.repo.submodule_dir(&p2))
        })
        .icon(IconName::FolderOpen),
    )
}

/// サイドバーのリモート名のメニュー。
pub fn remote_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, name: &str) -> PopupMenu {
    let [n1, n2, n3, n4] = [(); 4].map(|_| name.to_string());
    menu.item(
        item(view, text::FETCH_REMOTE, move |this, w, cx| {
            this.fetch_remote(n1.clone(), w, cx)
        })
        .icon(IconName::CloudDownload),
    )
    .item(
        item(view, text::EDIT_REMOTE, move |this, w, cx| {
            this.ask_edit_remote(n2.clone(), w, cx)
        })
        .icon(IconName::Pencil),
    )
    .item(
        item(view, text::COPY_URL, move |this, w, cx| {
            this.copy_remote_url(&n3, w, cx)
        })
        .icon(IconName::Copy),
    )
    .separator()
    .item(
        item(view, text::REMOVE_REMOTE, move |this, w, cx| {
            this.ask_remove_remote(n4.clone(), w, cx)
        })
        .icon(IconName::X)
        .danger(),
    )
}

pub fn stash_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, stash: &StashEntry) -> PopupMenu {
    let s = stash.selector.clone();
    menu.item(item(view, text::STASH_APPLY, {
        let s = s.clone();
        move |this, w, cx| this.stash_apply(s.clone(), false, w, cx)
    }))
    .item(item(view, text::STASH_POP, {
        let s = s.clone();
        move |this, w, cx| this.stash_apply(s.clone(), true, w, cx)
    }))
    .separator()
    .item(
        item(view, text::STASH_DROP, {
            let s = s.clone();
            move |this, w, cx| this.ask_stash_drop(s.clone(), w, cx)
        })
        .danger(),
    )
}

/// 変更ファイルのメニュー。
/// コミット一覧の見出しのメニュー: 出す列を切り替える。
pub fn column_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    shown: ShownColumns,
) -> PopupMenu {
    for col in ListColumn::ALL {
        let label = match col {
            ListColumn::Labels => text::COL_LABELS,
            ListColumn::Graph => text::COL_GRAPH,
            ListColumn::Author => text::COL_AUTHOR,
            ListColumn::Date => text::COL_DATE,
            ListColumn::Hash => text::COL_HASH,
        };
        menu = menu.item(
            item(view, label, move |this, _, cx| this.toggle_column(col, cx))
                .checked(shown.is_shown(col)),
        );
    }
    menu.separator()
        .item(item(view, text::RESET_COLUMNS, |this, _, cx| {
            this.reset_columns(cx)
        }))
}

/// コンフリクトしているファイルの行のメニュー。
pub fn conflict_menu(menu: PopupMenu, view: &WeakEntity<RepoView>, path: &str) -> PopupMenu {
    let (p1, p2, p3, p4, p5) = (
        path.to_string(),
        path.to_string(),
        path.to_string(),
        path.to_string(),
        path.to_string(),
    );
    menu.item(item(view, text::USE_OURS, move |this, w, cx| {
        this.ask_resolve_with_side(p1.clone(), Side::Ours, w, cx)
    }))
    .item(item(view, text::USE_THEIRS, move |this, w, cx| {
        this.ask_resolve_with_side(p2.clone(), Side::Theirs, w, cx)
    }))
    .item(item(view, text::MARK_RESOLVED, move |this, w, cx| {
        this.ask_mark_resolved(p3.clone(), w, cx)
    }))
    .separator()
    .item(item(view, text::OPEN_IN_EDITOR, move |this, _, cx| {
        this.open_in_editor(p4.clone(), cx)
    }))
    .item(item(view, text::FILE_HISTORY, move |this, w, cx| {
        this.show_file_history(p5.clone(), w, cx)
    }))
    .separator()
    .item(copy_item(text::COPY_PATH, path.to_string()))
}

pub(super) fn file_menu(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    group: FileGroup,
    path: &str,
) -> PopupMenu {
    let (p, blamed) = (path.to_string(), path.to_string());
    menu.item(item(view, text::FILE_HISTORY, move |this, w, cx| {
        this.show_file_history(p.clone(), w, cx)
    }))
    .item(
        item(view, text::SHOW_BLAME, move |this, _, cx| {
            this.open_blame(group, &blamed, cx)
        })
        .icon(IconName::User),
    )
    .separator()
    .item(copy_item(text::COPY_PATH, path.to_string()))
}
