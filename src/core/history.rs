//! 元に戻す／やり直し（FR-60）
//!
//! プロジェクト全体の状態を丸ごと記録する。画像は共有されるので、記録は配置情報の分だけ。
//! 操作の区切り（ドラッグを離した・矢印キーを離した等）で `commit` を呼ぶと、変化があれば1手として積む。

use super::layer::Project;
use std::collections::VecDeque;

/// 戻れる手数（要件は最低50手）
const HISTORY_MAX: usize = 100;

#[derive(Default)]
pub struct History {
    undo: VecDeque<Project>,
    redo: Vec<Project>,
    /// 最後に記録した状態
    cur: Project,
    /// 保存ファイルと一致する状態
    saved: Project,
}

impl History {
    /// 履歴を捨て、現在の状態を起点かつ「保存済み」にする（新規作成・読込の直後）
    pub fn reset(&mut self, prj: &mut Project) {
        self.undo.clear();
        self.redo.clear();
        self.cur = prj.clone();
        self.mark_saved(prj);
    }

    /// 現在の状態を「保存済み」にする（保存の直後）
    pub fn mark_saved(&mut self, prj: &mut Project) {
        prj.modified = false;
        self.saved = prj.clone();
    }

    /// 前回の記録から内容が変わっていれば1手として積む（選択の変化だけなら積まない）
    pub fn commit(&mut self, prj: &Project) {
        if self.cur.same_content(prj) {
            self.cur.selected = prj.selected;
            return;
        }
        let prev = std::mem::replace(&mut self.cur, prj.clone());
        self.push_undo(prev);
        self.redo.clear();
    }

    // 元に戻す側へ積む（上限を超えたら古いものから捨てる）
    fn push_undo(&mut self, p: Project) {
        if self.undo.len() == HISTORY_MAX {
            self.undo.pop_front();
        }
        self.undo.push_back(p);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, prj: &mut Project) -> bool {
        let Some(target) = self.undo.pop_back() else { return false };
        let now = std::mem::replace(&mut self.cur, target);
        self.redo.push(now);
        self.apply(prj);
        true
    }

    pub fn redo(&mut self, prj: &mut Project) -> bool {
        let Some(target) = self.redo.pop() else { return false };
        let now = std::mem::replace(&mut self.cur, target);
        self.push_undo(now);
        self.apply(prj);
        true
    }

    // 記録した状態を書き戻す。保存した状態まで戻れば未保存マーク（*）を消す
    fn apply(&self, prj: &mut Project) {
        *prj = self.cur.clone();
        prj.modified = !self.cur.same_content(&self.saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::layer::tests::project_with;

    #[test]
    fn undo_redo_and_saved_mark() {
        let mut p = project_with(1);
        let mut h = History::default();
        h.reset(&mut p);
        assert!(!h.can_undo());

        p.move_sticker(0, 5.0, 5.0);
        h.commit(&p);
        p.select(Some(0)); // 選択だけの変化は積まない
        h.commit(&p);
        assert!(h.can_undo());
        assert!(p.modified);

        assert!(h.undo(&mut p));
        assert_eq!(p.stickers[0].cx, 10.0);
        assert!(!p.modified); // 保存した状態に戻った
        assert!(!h.can_undo());

        assert!(h.redo(&mut p));
        assert_eq!(p.stickers[0].cx, 5.0);
        assert!(p.modified);

        // 新しい操作でやり直しは消える
        h.undo(&mut p);
        p.rotate_sticker(0, 30.0);
        h.commit(&p);
        assert!(!h.can_redo());
    }

    #[test]
    fn keeps_at_most_history_max() {
        let mut p = project_with(1);
        let mut h = History::default();
        h.reset(&mut p);
        for i in 0..HISTORY_MAX + 20 {
            p.move_sticker(0, i as f32, 0.0);
            h.commit(&p);
        }
        let mut n = 0;
        while h.undo(&mut p) {
            n += 1;
        }
        assert_eq!(n, HISTORY_MAX);
    }
}
