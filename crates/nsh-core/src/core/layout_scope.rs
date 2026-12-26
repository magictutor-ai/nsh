//! Layout animations of one node's change (`Command::LayoutAnimation` sent
//! to a node rather than the root, Rust's `ElementRef::animate_layout`): a
//! region that grows or shrinks (`nsh/base`'s reveals) animates the frames
//! that its change moves, and the rest of the commit (a list that updates,
//! live data) changes at once, as it would without the animation.
//!
//! The platforms animate the frames that follow a `MountItem::LayoutAnimation`
//! in the batch, until the next one (`MountItem::LayoutAnimation`'s docs),
//! so the scope is mounted data without a platform knowing about it: before
//! the batch is handed out, the frames are split into runs, each led by the
//! layout animation it takes (an empty one where it takes none).
//!
//! The frames a node's change moves: the node's own and those of its
//! subtree; those of the children of its ancestors (its siblings and theirs,
//! which a change of its size pushes along); and those of the children of a
//! view moved that way that changed size too (a `flex-1` sibling's content).
//! Frames are relative to the parent, so a view that only moved does not
//! move its children. A view that gained or lost a child in that commit
//! does not carry the change into its content: its children moved because
//! of that (a list that updates under a header that collapses), not
//! because of the scoped node. Insertions and removals are not scoped: a scoped
//! animation animates frames only (its `update`). A commit that also
//! animates its whole layout (a layout animation at the root) animates
//! every frame with that one.
//!
//! A view that follows another one (`follow.rs`) moving to another element
//! scopes its own frame alone (and its subtree's): what changes around it
//! in that commit is not its doing.

use super::{Core, Key, NO_KEY};
use crate::{LayoutAnimation, LayoutTransition, MountItem, NodeId, text::TextEngine};

/// A node whose change animates the frames it moves, with `animation`.
struct Scope {
    key: Key,
    /// Its ancestors, nearest first; none when it animates its own frame
    /// alone.
    ancestors: Vec<Key>,
    animation: LayoutAnimation,
}

impl<M: TextEngine> Core<M> {
    // MagicTutor fork: 局部布局作用域支持完整的 LayoutAnimation（create/update/delete），让 DockArea 等容器在不波及全窗口的前提下原生驱动子节点入场与退场动画；退场条件：上游 ElementRef::animate_layout 原生支持局部 create/delete 作用域。
    /// Node `id`'s change animates its subtree's insertions, removals, and the
    /// frames it moves in the next commit with `animation`.
    pub(super) fn scope_layout_animation(&mut self, id: NodeId, animation: LayoutAnimation) {
        self.scoped_layout.push((id, animation, false));
    }

    /// Node `id`'s own frame (and its subtree's) animates in the next
    /// commit with `transition`, and nothing it moves.
    pub(super) fn scope_frame_animation(&mut self, id: NodeId, transition: LayoutTransition) {
        self.scoped_layout.push((
            id,
            LayoutAnimation {
                update: Some(transition),
                ..LayoutAnimation::default()
            },
            true,
        ));
    }

    /// The frame of `key` changes in this commit, and its size with it when
    /// `resized`: noted while a scoped layout animation waits.
    #[inline]
    pub(super) fn note_resized(&mut self, key: Key, resized: bool) {
        if resized && !self.scoped_layout.is_empty() {
            self.resized.push(key);
        }
    }

    /// Node `key` lost a child in this commit.
    #[inline]
    pub(super) fn note_restructured(&mut self, key: Key) {
        self.restructured.push(key);
    }

    // MagicTutor fork: 无条件记录同帧被移除节点的原父节点（无论 Command::LayoutAnimation 在同提交中先于还是晚于 RemoveChild 到达均生效）；退场条件：上游原生支持局部 delete 作用域。
    #[inline]
    pub(super) fn note_removed(&mut self, id: NodeId, parent: Key) {
        self.removed_parents.push((id, parent));
    }

    /// Leads each run of frames, insertions, and removals in the batch with the
    /// layout animation it takes: a scope's for what its node covers, an empty
    /// one for the others. Nothing while no scope waits, or when the batch
    /// animates all of its layout already.
    pub(super) fn split_scoped_frames(&mut self) {
        if self.scoped_layout.is_empty() {
            self.restructured.clear();
            self.removed_parents.clear();
            return;
        }
        let requested = std::mem::take(&mut self.scoped_layout);
        let mut resized = std::mem::take(&mut self.resized);
        let mut restructured = std::mem::take(&mut self.restructured);
        let mut removed_parents = std::mem::take(&mut self.removed_parents);
        if self
            .mount
            .iter()
            .any(|m| matches!(m, MountItem::LayoutAnimation(_)))
        {
            resized.clear();
            self.resized = resized;
            restructured.clear();
            self.restructured = restructured;
            removed_parents.clear();
            self.removed_parents = removed_parents;
            return;
        }
        let scopes: Vec<Scope> = requested
            .into_iter()
            .filter_map(|(id, animation, own)| {
                let key = self.key(id).ok()?;
                let mut ancestors = Vec::new();
                let mut k = self.nodes[key as usize].parent;
                while !own && k != NO_KEY {
                    ancestors.push(k);
                    k = self.nodes[k as usize].parent;
                }
                Some(Scope {
                    key,
                    ancestors,
                    animation,
                })
            })
            .collect();
        let has_create = scopes.iter().any(|s| s.animation.create.is_some());
        let has_delete = scopes.iter().any(|s| s.animation.delete.is_some());
        let mut created_ids: Vec<NodeId> = Vec::new();
        // A view whose children changed does not carry a size change into
        // them: those that gained or lost a child are dropped from `resized`.
        for item in &self.mount {
            match item {
                MountItem::Insert { parent, .. } => {
                    if let Ok(key) = self.key(*parent) {
                        restructured.push(key);
                    }
                }
                MountItem::Create { id, .. } if has_create => {
                    created_ids.push(*id);
                }
                _ => {}
            }
        }
        if has_create {
            created_ids.sort_unstable();
        }
        restructured.sort_unstable();
        restructured.dedup();
        resized.retain(|k| restructured.binary_search(k).is_err());
        resized.sort_unstable();
        resized.dedup();
        if !scopes.is_empty() {
            let items = std::mem::take(&mut self.mount);
            let mut out = Vec::with_capacity(items.len() + 2);
            // What the platform animates the next item with.
            let mut current = LayoutAnimation::default();
            for item in items {
                let wanted = match &item {
                    MountItem::Frame { id, .. } => Some(
                        self.key(*id)
                            .ok()
                            .and_then(|key| {
                                scopes
                                    .iter()
                                    .find(|s| {
                                        s.animation.update.is_some()
                                            && self.moves(s, key, &resized)
                                    })
                                    .map(|s| LayoutAnimation {
                                        update: s.animation.update,
                                        ..LayoutAnimation::default()
                                    })
                            })
                            .unwrap_or_default(),
                    ),
                    // 仅对挂载到已有父节点的入场子树根触发 create 动画，避免新子树内层节点逐级叠乘透明度/缩放。
                    MountItem::Insert { parent, .. } if has_create => Some(
                        if created_ids.binary_search(parent).is_err() {
                            self.key(*parent)
                                .ok()
                                .and_then(|parent_key| {
                                    scopes
                                        .iter()
                                        .find(|s| {
                                            s.animation.create.is_some()
                                                && self.in_subtree(s.key, parent_key)
                                        })
                                        .map(|s| LayoutAnimation {
                                            create: s.animation.create,
                                            ..LayoutAnimation::default()
                                        })
                                })
                                .unwrap_or_default()
                        } else {
                            LayoutAnimation::default()
                        },
                    ),
                    MountItem::Remove { id } | MountItem::Delete { id } if has_delete => Some(
                        removed_parents
                            .iter()
                            .rev()
                            .find(|(removed_id, _)| removed_id == id)
                            .and_then(|&(_, parent_key)| {
                                scopes
                                    .iter()
                                    .find(|s| {
                                        s.animation.delete.is_some()
                                            && self.in_subtree(s.key, parent_key)
                                    })
                                    .map(|s| LayoutAnimation {
                                        delete: s.animation.delete,
                                        ..LayoutAnimation::default()
                                    })
                            })
                            .unwrap_or_default(),
                    ),
                    _ => None,
                };
                if let Some(wanted) = wanted
                    && wanted != current
                {
                    out.push(MountItem::LayoutAnimation(wanted));
                    current = wanted;
                }
                out.push(item);
            }
            // Close any open scoped run so a later commit merged into the same
            // engine frame (such as list cell binds) does not inherit it.
            if current != LayoutAnimation::default() {
                out.push(MountItem::LayoutAnimation(LayoutAnimation::default()));
            }
            self.mount = out;
        }
        resized.clear();
        self.resized = resized;
        restructured.clear();
        self.restructured = restructured;
        removed_parents.clear();
        self.removed_parents = removed_parents;
    }

    fn in_subtree(&self, root: Key, mut key: Key) -> bool {
        loop {
            if key == root {
                return true;
            }
            let Some(node) = self.nodes.get(key as usize) else {
                return false;
            };
            if node.parent == NO_KEY {
                return false;
            }
            key = node.parent;
        }
    }

    /// Whether `scope`'s change moves the frame of `key`: `key` is in its
    /// subtree, or reached from one of its ancestors' children through
    /// views that changed size and kept their children.
    fn moves(&self, scope: &Scope, key: Key, resized: &[Key]) -> bool {
        let mut k = key;
        // Every view between `key` and `k` changed size.
        let mut carried = true;
        loop {
            if k == scope.key {
                return true;
            }
            let parent = self.nodes[k as usize].parent;
            if parent == NO_KEY {
                return false;
            }
            if carried && scope.ancestors.contains(&parent) {
                return true;
            }
            carried = carried && resized.binary_search(&parent).is_ok();
            k = parent;
        }
    }
}
