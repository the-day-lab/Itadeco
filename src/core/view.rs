//! 表示座標系：画面 = off + zoom × 回転(板角度＋表示角度) ×（板座標 − 板中心）
//!
//! 画面座標は描画先の画素（物理ピクセル）。表示回転（FR-45）は保存しない。

use super::layer::{Project, norm_angle};

pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 8.0;
/// 全体表示時の余白（画面 px、96DPI 基準）
const FIT_MARGIN: f32 = 16.0;
/// 回転ハンドルの上辺からの距離（ハンドル半径の倍数）
const ROT_HANDLE_GAP: f32 = 5.0;

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// 描画先の大きさ（画面 px）
    pub w: i32,
    pub h: i32,
    pub zoom: f32,
    /// 板中心が描かれる画面位置
    pub off_x: f32,
    pub off_y: f32,
    /// 表示回転（度）
    pub view_angle: f32,
}

/// 選択中ステッカーの四隅（画面座標）・上辺の中点・回転ハンドルの位置
pub struct Handles {
    pub corners: [(f32, f32); 4],
    pub top: (f32, f32),
    pub rotate: (f32, f32),
}

impl View {
    pub fn new(w: i32, h: i32) -> View {
        View { w, h, zoom: 1.0, off_x: w as f32 / 2.0, off_y: h as f32 / 2.0, view_angle: 0.0 }
    }

    /// 画面上の回転量＝板の角度＋表示回転
    pub fn total_angle(&self, prj: &Project) -> f32 {
        prj.board_angle() + self.view_angle
    }

    fn board_center(prj: &Project) -> (f32, f32) {
        prj.board.as_ref().map_or((0.0, 0.0), |b| (b.cx, b.cy))
    }

    pub fn board_to_screen(&self, prj: &Project, bx: f32, by: f32) -> (f32, f32) {
        let (cx, cy) = Self::board_center(prj);
        let (s, c) = self.total_angle(prj).to_radians().sin_cos();
        let dx = (bx - cx) * self.zoom;
        let dy = (by - cy) * self.zoom;
        (self.off_x + dx * c - dy * s, self.off_y + dx * s + dy * c)
    }

    pub fn screen_to_board(&self, prj: &Project, sx: f32, sy: f32) -> (f32, f32) {
        let (cx, cy) = Self::board_center(prj);
        let (s, c) = (-self.total_angle(prj)).to_radians().sin_cos();
        let dx = (sx - self.off_x) / self.zoom;
        let dy = (sy - self.off_y) / self.zoom;
        (cx + dx * c - dy * s, cy + dx * s + dy * c)
    }

    /// 画面上の (dx, dy) 移動を板座標の移動量へ換算する
    pub fn screen_delta_to_board(&self, prj: &Project, dx: f32, dy: f32) -> (f32, f32) {
        let (s, c) = (-self.total_angle(prj)).to_radians().sin_cos();
        ((dx * c - dy * s) / self.zoom, (dx * s + dy * c) / self.zoom)
    }

    pub fn center(&self) -> (f32, f32) {
        (self.w as f32 / 2.0, self.h as f32 / 2.0)
    }

    /// 板座標 (bx, by) が画面 (px, py) に来るように表示位置を合わせる
    fn anchor(&mut self, prj: &Project, bx: f32, by: f32, px: f32, py: f32) {
        let (sx, sy) = self.board_to_screen(prj, bx, by);
        self.off_x += px - sx;
        self.off_y += py - sy;
    }

    /// 画面上の点 (sx, sy) を固定したままズーム倍率を変える（FR-40）
    pub fn zoom_at(&mut self, prj: &Project, zoom: f32, sx: f32, sy: f32) {
        let (bx, by) = self.screen_to_board(prj, sx, sy);
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.anchor(prj, bx, by, sx, sy);
    }

    /// 画面中央を固定してズーム倍率を変える
    pub fn zoom_at_center(&mut self, prj: &Project, zoom: f32) {
        let (cx, cy) = self.center();
        self.zoom_at(prj, zoom, cx, cy);
    }

    /// 表示回転を変える。板中心の画面位置は変えないので、板の中心を軸に回る（FR-45）
    pub fn set_view_angle(&mut self, a: f32) {
        self.view_angle = norm_angle(a);
    }

    /// 回転後の板全体が収まる倍率にして中央へ配置（FR-42）。dpi_scale は余白の拡大率
    pub fn fit(&mut self, prj: &Project, dpi_scale: f32) {
        let Some(bd) = &prj.board else { return };
        let margin = FIT_MARGIN * dpi_scale;
        let aw = (self.w as f32 - margin * 2.0).max(1.0);
        let ah = (self.h as f32 - margin * 2.0).max(1.0);
        let (s, c) = self.total_angle(prj).to_radians().sin_cos();
        let (s, c) = (s.abs(), c.abs());
        let w = bd.img_w() as f32 * c + bd.img_h() as f32 * s;
        let h = bd.img_w() as f32 * s + bd.img_h() as f32 * c;
        self.zoom = (aw / w).min(ah / h).clamp(ZOOM_MIN, ZOOM_MAX);
        let (cx, cy) = self.center();
        self.off_x = cx;
        self.off_y = cy;
    }

    /// 選択中ステッカーのハンドル位置。handle_px はハンドルの半径（画面 px）
    pub fn handles(&self, prj: &Project, handle_px: f32) -> Option<Handles> {
        let it = prj.selected_item()?;
        let corners = it.corners().map(|(x, y)| self.board_to_screen(prj, x, y));
        let (cx, cy) = self.board_to_screen(prj, it.cx, it.cy);
        // 上辺の中点から、中心と反対方向へ伸ばした位置に回転ハンドル
        let top = ((corners[0].0 + corners[1].0) / 2.0, (corners[0].1 + corners[1].1) / 2.0);
        let (mut dx, mut dy) = (top.0 - cx, top.1 - cy);
        let mut len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            (dx, dy, len) = (0.0, -1.0, 1.0);
        }
        let gap = handle_px * ROT_HANDLE_GAP;
        Some(Handles { corners, top, rotate: (top.0 + dx / len * gap, top.1 + dy / len * gap) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::layer::tests::project_with;

    #[test]
    fn screen_board_roundtrip_with_rotation() {
        let mut p = project_with(0);
        p.set_board_angle(30.0);
        let mut v = View::new(800, 600);
        v.zoom = 2.5;
        v.view_angle = 15.0;
        let (sx, sy) = v.board_to_screen(&p, 123.0, 45.0);
        let (bx, by) = v.screen_to_board(&p, sx, sy);
        assert!((bx - 123.0).abs() < 1e-3 && (by - 45.0).abs() < 1e-3);
    }

    #[test]
    fn fit_and_zoom_at_keep_point() {
        let p = project_with(0); // 板 400×100
        let mut v = View::new(432, 532);
        v.fit(&p, 1.0);
        assert!((v.zoom - 1.0).abs() < 1e-6); // (432-32)/400
        let before = v.screen_to_board(&p, 100.0, 80.0);
        v.zoom_at(&p, 3.0, 100.0, 80.0);
        let after = v.screen_to_board(&p, 100.0, 80.0);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        v.zoom_at(&p, 100.0, 0.0, 0.0);
        assert_eq!(v.zoom, ZOOM_MAX);
    }
}
