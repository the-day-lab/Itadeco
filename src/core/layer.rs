//! レイヤー管理（板＝レイヤー0、ステッカー＝レイヤー1〜N）
//!
//! ステッカーの並び（Vec の添字 i）がそのままレイヤー番号 i+1 になるので、
//! 連番・重複なし（FR-35）は構造上崩れない。

use super::edit::{self, Crop, ImageEdit};
use super::image;
use super::raster::Img;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// これ未満の不透明度の画素はクリックを貫通させる
const HIT_ALPHA_MIN: u8 = 16;
/// 追加時の最大サイズ（板の短辺に対する比率）
const STICKER_INIT_RATIO: f32 = 0.5;
/// 代替画像の最大辺（壊れたファイルの巨大値対策）
const PH_MAX_SIZE: u32 = 16384;
/// サイズ不明時の代替画像（板・ステッカー）
pub const PH_BOARD: (u32, u32) = (1600, 400);
pub const PH_STICKER: (u32, u32) = (200, 200);

pub const SCALE_MIN: f32 = 0.01;
pub const SCALE_MAX: f32 = 20.0;
/// 板の全長として受け付ける上限（cm）
pub const LENGTH_MAX: f32 = 1000.0;

/// 角度を (-180, 180] に正規化する
pub fn norm_angle(a: f32) -> f32 {
    let mut a = a % 360.0;
    if a > 180.0 {
        a -= 360.0;
    }
    if a <= -180.0 {
        a += 360.0;
    }
    a
}

fn clamp_scale(s: f32) -> f32 {
    s.clamp(SCALE_MIN, SCALE_MAX)
}

/// パスのファイル名部分（表示用）
pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// レイヤー要素（板・ステッカー共通）
#[derive(Clone, Debug)]
pub struct LayerItem {
    /// 画像ファイルの絶対パス（代替画像のときも元のパスを持つ）
    pub path: PathBuf,
    /// 表示・書き出しに使う画像（元画像に加工を当てたもの。縮小段つき）。履歴・複製では同じ画像を共有する
    pub image: Arc<Img>,
    /// ファイルから読んだままの元画像（加工の元。代替画像のときは代替画像）
    pub source: Arc<Img>,
    /// 切り抜き・透明化の設定（元画像は書き換えない）
    pub edit: ImageEdit,
    /// 中心座標（板画像ピクセル基準）
    pub cx: f32,
    pub cy: f32,
    /// 拡大率（1.0 = 原寸）
    pub scale: f32,
    /// 回転角度（度、時計回り）
    pub angle: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub visible: bool,
    pub locked: bool,
    /// 不透明度 0〜100（FR-19。保存・読込のみ）
    pub opacity: u8,
    /// 画像が見つからず代替画像（×印）で表示中（FR-51）
    pub missing: bool,
}

impl LayerItem {
    pub fn new(path: PathBuf, image: Arc<Img>) -> LayerItem {
        LayerItem {
            path,
            source: image.clone(),
            image,
            edit: ImageEdit::default(),
            cx: 0.0,
            cy: 0.0,
            scale: 1.0,
            angle: 0.0,
            flip_h: false,
            flip_v: false,
            visible: true,
            locked: false,
            opacity: 100,
            missing: false,
        }
    }

    pub fn img_w(&self) -> u32 {
        self.image.w
    }
    pub fn img_h(&self) -> u32 {
        self.image.h
    }

    /// 拡大率をかけた幅・高さ（板の px）× k。k に cm/px を渡せば cm になる
    pub fn scaled_size(&self, k: f32) -> (f32, f32) {
        (self.img_w() as f32 * self.scale * k, self.img_h() as f32 * self.scale * k)
    }

    /// 画像を読み込み、失敗したら w×h（0 や巨大値なら def）の代替画像（×印）で置く（FR-51）
    pub fn load_or_placeholder(path: &Path, w: u32, h: u32, def: (u32, u32)) -> LayerItem {
        match image::load(path) {
            Ok(img) => LayerItem::new(path.to_path_buf(), img),
            Err(_) => {
                let (w, h) = if w == 0 || h == 0 || w > PH_MAX_SIZE || h > PH_MAX_SIZE { def } else { (w, h) };
                let mut it = LayerItem::new(path.to_path_buf(), image::placeholder(w, h));
                it.missing = true;
                it
            }
        }
    }

    /// 読込用：加工の設定を当てる（位置は保存された値のまま）。代替画像のときは設定だけ持つ
    /// （代替画像は加工後の大きさで作られているため、そのまま使う）
    pub fn init_edit(&mut self, e: ImageEdit) {
        if !self.missing {
            self.image = edit::apply(&self.source, &e);
        }
        self.edit = e;
    }

    /// 加工を変え、残る範囲の (変える前, 変えた後)（元画像の px）を返す。
    /// 中心座標は変えない（呼び出し側で見た目の位置を合わせる）
    fn replace_edit(&mut self, e: ImageEdit) -> Option<(Crop, Crop)> {
        if self.missing || e == self.edit {
            return None;
        }
        let (sw, sh) = (self.source.w, self.source.h);
        let rects = (self.edit.rect(sw, sh), e.rect(sw, sh));
        self.image = edit::apply(&self.source, &e);
        self.edit = e;
        Some(rects)
    }

    /// 加工を変える。板の上で見た目の位置が動かないよう、中心座標を合わせる（ステッカー用）
    fn set_edit_keep_place(&mut self, e: ImageEdit) {
        let Some((old, new)) = self.replace_edit(e) else { return };
        // 残る範囲の中心のずれ（元画像の px）
        let center = |c: Crop| (c.x as f32 + c.w as f32 / 2.0, c.y as f32 + c.h as f32 / 2.0);
        let (mut dx, mut dy) = (center(new).0 - center(old).0, center(new).1 - center(old).1);
        // 画像のローカル座標のずれ → 反転・拡縮・回転して板座標のずれへ
        if self.flip_h {
            dx = -dx;
        }
        if self.flip_v {
            dy = -dy;
        }
        let (dx, dy) = (dx * self.scale, dy * self.scale);
        let (s, c) = self.angle.to_radians().sin_cos();
        self.cx += dx * c - dy * s;
        self.cy += dx * s + dy * c;
    }

    /// 移動・拡縮・回転・反転・削除してよいか（表示中かつ未ロック）
    pub fn is_editable(&self) -> bool {
        self.visible && !self.locked
    }

    /// 四隅を板座標で求める（左上・右上・右下・左下）
    pub fn corners(&self) -> [(f32, f32); 4] {
        const SX: [f32; 4] = [-0.5, 0.5, 0.5, -0.5];
        const SY: [f32; 4] = [-0.5, -0.5, 0.5, 0.5];
        let (s, c) = self.angle.to_radians().sin_cos();
        std::array::from_fn(|i| {
            let lx = SX[i] * self.img_w() as f32 * self.scale;
            let ly = SY[i] * self.img_h() as f32 * self.scale;
            (self.cx + lx * c - ly * s, self.cy + lx * s + ly * c)
        })
    }

    /// 板座標の点が不透明部分に乗っているか
    fn hit(&self, bx: f32, by: f32) -> bool {
        if self.scale <= 0.0 {
            return false;
        }
        // 板座標 → 画像のローカル座標（回転・拡縮・反転を逆にたどる）
        let (s, c) = (-self.angle).to_radians().sin_cos();
        let (dx, dy) = (bx - self.cx, by - self.cy);
        let mut lx = (dx * c - dy * s) / self.scale;
        let mut ly = (dx * s + dy * c) / self.scale;
        if self.flip_h {
            lx = -lx;
        }
        if self.flip_v {
            ly = -ly;
        }
        lx += self.img_w() as f32 / 2.0;
        ly += self.img_h() as f32 / 2.0;
        if lx < 0.0 || ly < 0.0 || lx >= self.img_w() as f32 || ly >= self.img_h() as f32 {
            return false;
        }
        self.image.alpha_at(lx as i64, ly as i64) >= HIT_ALPHA_MIN
    }

    /// 保存・表示に影響する項目がすべて同じか（画像は同じものを指しているか）
    fn same_as(&self, o: &LayerItem) -> bool {
        Arc::ptr_eq(&self.image, &o.image)
            && self.path == o.path
            && self.cx == o.cx
            && self.cy == o.cy
            && self.scale == o.scale
            && self.angle == o.angle
            && self.flip_h == o.flip_h
            && self.flip_v == o.flip_v
            && self.visible == o.visible
            && self.locked == o.locked
            && self.opacity == o.opacity
            && self.edit == o.edit
    }
}

/// プロジェクト全体。clone は画像を共有するので軽い（履歴の記録に使う）
#[derive(Clone, Debug, Default)]
pub struct Project {
    /// レイヤー0（None = 未設定）
    pub board: Option<LayerItem>,
    /// ステッカー（添字 i がレイヤー番号 i+1）
    pub stickers: Vec<LayerItem>,
    /// 選択中のステッカー
    pub selected: Option<usize>,
    /// 板の全長 cm（0 = 未設定、FR-07）
    pub board_length_cm: f32,
    /// 未保存の変更がある
    pub modified: bool,
}

impl Project {
    /// 板と同じ扱いにする（常にレイヤー0・ロック・原寸の中央：FR-02,05）
    fn place_as_board(it: &mut LayerItem) {
        it.locked = true;
        it.cx = it.img_w() as f32 / 2.0;
        it.cy = it.img_h() as f32 / 2.0;
        it.scale = 1.0;
    }

    /// 板を設定する（既存ステッカーの配置と板の角度は維持：FR-03）。失敗時は現在の板を維持
    pub fn set_board(&mut self, path: &Path) -> Result<(), String> {
        let mut it = LayerItem::new(path.to_path_buf(), image::load(path)?);
        Self::place_as_board(&mut it);
        it.angle = self.board_angle();
        self.board = Some(it);
        self.modified = true;
        Ok(())
    }

    /// 読込用：板を復元する（画像が無ければ代替画像）
    pub fn restore_board(&mut self, path: &Path, w: u32, h: u32, angle: f32, length_cm: f32, e: ImageEdit) {
        let mut it = LayerItem::load_or_placeholder(path, w, h, PH_BOARD);
        it.init_edit(e);
        Self::place_as_board(&mut it);
        it.angle = norm_angle(angle);
        self.board = Some(it);
        self.board_length_cm = if length_cm > 0.0 { length_cm.min(LENGTH_MAX) } else { 0.0 };
        self.modified = true;
    }

    /// 読込用：配置情報 src のステッカーを最前面に復元する（範囲外の値は丸める：NFR-04）
    pub fn restore_sticker(&mut self, mut it: LayerItem) -> usize {
        it.scale = clamp_scale(it.scale);
        it.opacity = it.opacity.min(100);
        it.angle = norm_angle(it.angle);
        self.stickers.push(it);
        self.modified = true;
        self.stickers.len() - 1
    }

    /// ステッカーを最前面に追加して位置を返す（FR-10）。板が無いと座標の基準が無いので失敗
    pub fn add_sticker(&mut self, path: &Path, cx: f32, cy: f32) -> Result<usize, String> {
        let Some(board) = &self.board else {
            return Err("板が設定されていません".into());
        };
        let mut it = LayerItem::new(path.to_path_buf(), image::load(path)?);
        // 板に対して大きすぎる画像は縮小して配置（拡大はしない）
        let limit = board.img_w().min(board.img_h()) as f32 * STICKER_INIT_RATIO;
        let longest = it.img_w().max(it.img_h()) as f32;
        if longest > limit {
            it.scale = limit / longest;
        }
        it.cx = cx;
        it.cy = cy;
        self.stickers.push(it);
        self.modified = true;
        Ok(self.stickers.len() - 1)
    }

    pub fn selected_item(&self) -> Option<&LayerItem> {
        self.selected.and_then(|i| self.stickers.get(i))
    }

    /// idx が編集できるか（表示中かつ未ロック）
    pub fn is_editable(&self, idx: Option<usize>) -> bool {
        idx.and_then(|i| self.stickers.get(i)).is_some_and(LayerItem::is_editable)
    }

    pub fn select(&mut self, idx: Option<usize>) {
        self.selected = idx.filter(|&i| i < self.stickers.len());
    }

    pub fn delete_sticker(&mut self, idx: usize) {
        if idx >= self.stickers.len() {
            return;
        }
        self.stickers.remove(idx);
        self.selected = match self.selected {
            Some(s) if s == idx => None,
            Some(s) if s > idx => Some(s - 1),
            s => s,
        };
        self.modified = true;
    }

    /// 値を変えて、変わったら未保存にする
    /// （ドラッグで元の位置に戻した・同じ値を入れ直した等、値が同じなら未保存にしない）
    fn edit(&mut self, idx: usize, f: impl FnOnce(&mut LayerItem)) {
        if let Some(it) = self.stickers.get_mut(idx) {
            let before = it.clone();
            f(it);
            if !it.same_as(&before) {
                self.modified = true;
            }
        }
    }

    pub fn move_sticker(&mut self, idx: usize, cx: f32, cy: f32) {
        self.edit(idx, |it| {
            it.cx = cx;
            it.cy = cy;
        });
    }

    /// 範囲外は SCALE_MIN〜MAX に丸める
    pub fn scale_sticker(&mut self, idx: usize, scale: f32) {
        self.edit(idx, |it| it.scale = clamp_scale(scale));
    }

    pub fn rotate_sticker(&mut self, idx: usize, angle: f32) {
        self.edit(idx, |it| it.angle = norm_angle(angle));
    }

    /// 左右（horizontal）／上下の反転を切り替える（FR-18）
    pub fn flip_sticker(&mut self, idx: usize, horizontal: bool) {
        self.edit(idx, |it| {
            if horizontal {
                it.flip_h = !it.flip_h;
            } else {
                it.flip_v = !it.flip_v;
            }
        });
    }

    /// ステッカーの切り抜き・透明化を変える（板の上の見た目の位置は保つ）
    pub fn set_sticker_edit(&mut self, idx: usize, e: ImageEdit) {
        self.edit(idx, |it| it.set_edit_keep_place(e));
    }

    /// 板の切り抜き・透明化を変える。ステッカーは板の絵柄に対して同じ位置に残す
    /// （板座標は板画像の左上が原点なので、切り抜きで左上が動いた分だけステッカーをずらす）
    /// 切り抜く範囲が変わった（板の大きさ・原点が変わった）ら true
    pub fn set_board_edit(&mut self, e: ImageEdit) -> bool {
        let Some(b) = &mut self.board else { return false };
        let Some((old, new)) = b.replace_edit(e) else { return false };
        Self::place_as_board(b);
        let (dx, dy) = (new.x as f32 - old.x as f32, new.y as f32 - old.y as f32);
        for it in &mut self.stickers {
            it.cx -= dx;
            it.cy -= dy;
        }
        self.modified = true;
        old != new
    }

    pub fn set_locked(&mut self, idx: usize, locked: bool) {
        self.edit(idx, |it| it.locked = locked);
    }

    /// 表示／非表示を切り替える（FR-33）
    pub fn toggle_visible(&mut self, idx: usize) {
        self.edit(idx, |it| it.visible = !it.visible);
    }

    /// ロックを切り替える（FR-33）
    pub fn toggle_locked(&mut self, idx: usize) {
        self.edit(idx, |it| it.locked = !it.locked);
    }

    /// 非表示のステッカーをすべて表示し、その数を返す（FR-20）
    pub fn show_all(&mut self) -> usize {
        let mut n = 0;
        for it in self.stickers.iter_mut().filter(|it| !it.visible) {
            it.visible = true;
            n += 1;
        }
        if n > 0 {
            self.modified = true;
        }
        n
    }

    /// 板の角度（板が無ければ 0）
    pub fn board_angle(&self) -> f32 {
        self.board.as_ref().map_or(0.0, |b| b.angle)
    }

    /// 板の角度を設定する（-180〜180 に正規化：FR-04）
    pub fn set_board_angle(&mut self, angle: f32) {
        if let Some(b) = &mut self.board {
            b.angle = norm_angle(angle);
            self.modified = true;
        }
    }

    /// ステッカーを配列位置 new_idx（＝レイヤー番号 new_idx+1）へ移し、他は詰め直す（FR-31〜33,35）。
    /// 範囲外は両端に丸める。選択は「同じステッカー」に追従させる。移動後の位置を返す
    pub fn move_to(&mut self, idx: usize, new_idx: isize) -> usize {
        let n = self.stickers.len();
        if idx >= n {
            return idx;
        }
        let new_idx = new_idx.clamp(0, n as isize - 1) as usize;
        if new_idx == idx {
            return idx;
        }
        let it = self.stickers.remove(idx);
        self.stickers.insert(new_idx, it);
        self.selected = self.selected.map(|s| {
            if s == idx {
                new_idx
            } else if s > idx && s <= new_idx {
                s - 1
            } else if s < idx && s >= new_idx {
                s + 1
            } else {
                s
            }
        });
        self.modified = true;
        new_idx
    }

    /// idx を板座標で (dx, dy) ずらして直上に複製し、選択を複製先へ移す（FR-17）。
    /// 画像はファイルから読み直さず共有する（代替画像のステッカーも複製できるように）
    pub fn duplicate_sticker(&mut self, idx: usize, dx: f32, dy: f32) -> Option<usize> {
        let mut it = self.stickers.get(idx)?.clone();
        it.cx += dx;
        it.cy += dy;
        it.visible = true;
        it.locked = false;
        self.stickers.insert(idx + 1, it);
        self.selected = Some(idx + 1);
        self.modified = true;
        Some(idx + 1)
    }

    /// 板の全長（cm）を設定する。0 以下で未設定。0.1cm 単位に丸める（FR-07）
    pub fn set_board_length(&mut self, cm: f32) {
        let cm = if cm > 0.0 { ((cm * 10.0).round() / 10.0).min(LENGTH_MAX) } else { 0.0 };
        if cm != self.board_length_cm {
            self.board_length_cm = cm;
            self.modified = true;
        }
    }

    /// 板画像1ピクセルあたりの cm（板の長辺＝全長とみなす）。未設定・板なしなら None
    pub fn cm_per_px(&self) -> Option<f32> {
        let b = self.board.as_ref()?;
        let longest = b.img_w().max(b.img_h());
        (self.board_length_cm > 0.0 && longest > 0).then(|| self.board_length_cm / longest as f32)
    }

    /// 板座標 (bx, by) にある最前面のステッカー（透明部分は貫通：FR-12）
    pub fn hit_test(&self, bx: f32, by: f32) -> Option<usize> {
        (0..self.stickers.len()).rev().find(|&i| {
            let it = &self.stickers[i];
            it.visible && it.hit(bx, by)
        })
    }

    /// 内容（板・ステッカー列・全長）が other と同じか。選択と未保存フラグは比べない
    pub fn same_content(&self, other: &Project) -> bool {
        let board_eq = match (&self.board, &other.board) {
            (Some(a), Some(b)) => a.same_as(b),
            (None, None) => true,
            _ => false,
        };
        board_eq
            && self.board_length_cm == other.board_length_cm
            && self.stickers.len() == other.stickers.len()
            && self.stickers.iter().zip(&other.stickers).all(|(a, b)| a.same_as(b))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn solid(w: u32, h: u32) -> Arc<Img> {
        Arc::new(Img::new(w, h, vec![0xFF80_8080; (w * h) as usize]))
    }

    pub fn project_with(n: usize) -> Project {
        let mut p = Project::default();
        let mut b = LayerItem::new("board.png".into(), solid(400, 100));
        Project::place_as_board(&mut b);
        p.board = Some(b);
        for i in 0..n {
            let mut it = LayerItem::new(format!("s{i}.png").into(), solid(10, 10));
            it.cx = 20.0 * i as f32 + 10.0;
            it.cy = 50.0;
            p.stickers.push(it);
        }
        p
    }

    fn names(p: &Project) -> Vec<String> {
        p.stickers.iter().map(|s| s.path.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn norm_angle_range() {
        assert_eq!(norm_angle(190.0), -170.0);
        assert_eq!(norm_angle(-180.0), 180.0);
        assert_eq!(norm_angle(720.0), 0.0);
        assert_eq!(norm_angle(180.0), 180.0);
    }

    #[test]
    fn move_to_keeps_selection_on_same_sticker() {
        let mut p = project_with(4);
        p.select(Some(1));
        assert_eq!(p.move_to(3, 1), 1); // FR-33 の例：L4 を 2 に
        assert_eq!(names(&p), ["s0.png", "s3.png", "s1.png", "s2.png"]);
        assert_eq!(p.selected, Some(2)); // s1 を選んだまま
        assert_eq!(p.move_to(0, -5), 0); // 範囲外は丸めて変化なし
        assert_eq!(p.move_to(0, 99), 3);
        assert_eq!(names(&p)[3], "s0.png");
    }

    #[test]
    fn delete_and_duplicate() {
        let mut p = project_with(3);
        p.select(Some(2));
        p.delete_sticker(0);
        assert_eq!(p.selected, Some(1));
        p.delete_sticker(1);
        assert_eq!(p.selected, None);
        p.stickers[0].locked = true;
        p.stickers[0].visible = false;
        assert_eq!(p.duplicate_sticker(0, 5.0, 5.0), Some(1));
        let d = &p.stickers[1];
        assert!(d.visible && !d.locked);
        assert!(Arc::ptr_eq(&d.image, &p.stickers[0].image));
        assert_eq!(p.selected, Some(1));
    }

    #[test]
    fn hit_test_front_first_and_hidden_skipped() {
        let mut p = project_with(2);
        p.stickers[1].cx = 10.0; // 2枚を重ねる
        assert_eq!(p.hit_test(10.0, 50.0), Some(1));
        p.stickers[1].visible = false;
        assert_eq!(p.hit_test(10.0, 50.0), Some(0));
        assert_eq!(p.hit_test(200.0, 5.0), None);
    }

    #[test]
    fn board_length_and_cm_per_px() {
        let mut p = project_with(0);
        assert_eq!(p.cm_per_px(), None);
        p.set_board_length(154.04);
        assert_eq!(p.board_length_cm, 154.0);
        assert!((p.cm_per_px().unwrap() - 154.0 / 400.0).abs() < 1e-6);
        p.set_board_length(5000.0);
        assert_eq!(p.board_length_cm, LENGTH_MAX);
    }

    #[test]
    fn sticker_crop_keeps_visual_place() {
        use crate::core::edit::Crop;
        let mut p = project_with(1);
        p.stickers[0].angle = 90.0;
        p.stickers[0].scale = 2.0;
        let (cx, cy) = (p.stickers[0].cx, p.stickers[0].cy);
        // 右半分（x 5〜10）だけ残す → 中心は画像の右へ 2.5px、拡大率 2・90°回転で板の下へ 5px
        p.set_sticker_edit(0, ImageEdit { crop: Some(Crop { x: 5, y: 0, w: 5, h: 10 }), keys: vec![] });
        let it = &p.stickers[0];
        assert_eq!((it.img_w(), it.img_h()), (5, 10));
        assert!((it.cx - cx).abs() < 1e-4 && (it.cy - (cy + 5.0)).abs() < 1e-4, "{} {}", it.cx, it.cy);
        assert!(p.modified);
        // 加工を外すと元の大きさ・位置に戻り、元画像を共有する
        p.set_sticker_edit(0, ImageEdit::default());
        let it = &p.stickers[0];
        assert!((it.cx - cx).abs() < 1e-4 && (it.cy - cy).abs() < 1e-4);
        assert!(Arc::ptr_eq(&it.image, &it.source));
    }

    #[test]
    fn board_crop_shifts_stickers() {
        use crate::core::edit::Crop;
        let mut p = project_with(1);
        let (cx, cy) = (p.stickers[0].cx, p.stickers[0].cy);
        p.set_board_edit(ImageEdit { crop: Some(Crop { x: 4, y: 3, w: 100, h: 50 }), keys: vec![] });
        let b = p.board.as_ref().unwrap();
        assert_eq!((b.img_w(), b.img_h(), b.cx, b.cy), (100, 50, 50.0, 25.0));
        assert_eq!((p.stickers[0].cx, p.stickers[0].cy), (cx - 4.0, cy - 3.0));
    }

    #[test]
    fn same_content_ignores_selection() {
        let a = project_with(2);
        let mut b = a.clone();
        b.select(Some(1));
        assert!(a.same_content(&b));
        b.move_sticker(0, 1.0, 1.0);
        assert!(!a.same_content(&b));
    }
}
