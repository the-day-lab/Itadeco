//! キャンバス：板・ステッカーの表示、ズーム・パン・表示回転、ステッカーの選択・移動・拡縮・回転
//!
//! 座標は描画先の画素（物理ピクセル）で扱う。egui の座標（ポイント）とは pixels_per_point 倍の関係。
//! 絵は core の Renderer で描いてテクスチャにし、選択枠とハンドルだけ egui の描画命令で重ねる。

use super::win32;
use egui::{Color32, CursorIcon, Key, Pos2, Rect, Sense, Shape, Stroke, TextureOptions, pos2, vec2};
use itadeco::core::layer::Project;
use itadeco::core::render::Renderer;
use itadeco::core::settings::Settings;
use itadeco::core::view::View;
use rayon::prelude::*;
use std::time::{Duration, Instant};

/// メニュー／ショートカットでの1段階の倍率
const ZOOM_STEP: f32 = 1.25;
/// 複数追加・複製時のずらし量（96DPI 時の画面 px）
const CASCADE_PX: f32 = 24.0;
/// ハンドルの半径（96DPI 時の画面 px）
const HANDLE_PX: f32 = 5.0;
/// 操作が止まってから高画質で描き直すまでの時間
const PREVIEW: Duration = Duration::from_millis(150);
/// チルトホイール1段の左右移動量（画面 px。C版の WHEEL_DELTA / 2）
const TILT_PX: f32 = 60.0;
const GUIDE: &str = "板画像をここにドロップ、または［ファイル］→［板を開く］";

/// ドラッグ中の動作
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Drag {
    None,
    Pan,
    Move,
    Scale,
    Rotate,
    ViewRot,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Scale,
    Rotate,
}

pub struct Canvas {
    pub view: View,
    renderer: Renderer,
    texture: Option<egui::TextureHandle>,
    /// 最後にテクスチャへ描いた内容（同じなら描き直さない）
    drawn: Option<(Project, View, bool)>,
    drag: Drag,
    /// ドラッグに使ったボタン（離したら終わる）
    drag_button: egui::PointerButton,
    /// パン中の直前マウス位置（画面 px）
    pan_last: (f32, f32),
    /// ドラッグ開始時のマウス位置（板座標）
    drag_b: (f32, f32),
    /// 移動開始時のステッカー中心
    drag_c: (f32, f32),
    /// 拡縮開始時の拡大率
    drag_scale: f32,
    /// 回転開始時の角度（ステッカー or 表示）
    drag_angle: f32,
    /// 開始時のマウス方向（度）
    drag_start_ang: f32,
    /// 開始時の中心からの距離（画面 px）
    drag_start_dist: f32,
    /// 回転・拡縮の中心（画面 px）
    pivot: (f32, f32),
    /// 簡易描画を終える時刻（ズーム・表示回転の操作中：NFR-01）
    preview_until: Option<Instant>,
    /// 矢印キーを押し続けている（離すまでを1手にする）
    nudging: bool,
    /// カーソル位置（画面 px。キャンバス外なら None）
    mouse: Option<(f32, f32)>,
    /// Shift+ホイール回転の端数（1段に満たない分を貯めておく。タッチパッド等の細かい入力用）
    rot_notch: f32,
    /// チルトホイールの横移動の端数（整数 px だけ動かし、残りは次へ持ち越す）
    tilt_rem: f32,
    /// 物理ピクセル / ポイント
    ppp: f32,
    /// 次に大きさが分かったとき全体表示にする
    fit_pending: bool,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas {
            view: View::new(1, 1),
            renderer: Renderer::default(),
            texture: None,
            drawn: None,
            drag: Drag::None,
            drag_button: egui::PointerButton::Primary,
            pan_last: (0.0, 0.0),
            drag_b: (0.0, 0.0),
            drag_c: (0.0, 0.0),
            drag_scale: 1.0,
            drag_angle: 0.0,
            drag_start_ang: 0.0,
            drag_start_dist: 1.0,
            pivot: (0.0, 0.0),
            preview_until: None,
            nudging: false,
            rot_notch: 0.0,
            tilt_rem: 0.0,
            mouse: None,
            ppp: 1.0,
            fit_pending: false,
        }
    }
}

fn snap_angle(a: f32, s: &Settings) -> f32 {
    let step = s.rotate_step as f32;
    (a / step).round() * step
}

impl Canvas {
    /// ドラッグ中・矢印キーで移動中（この間は履歴に積まない）
    pub fn is_busy(&self) -> bool {
        self.drag != Drag::None || self.nudging
    }

    fn handle_px(&self) -> f32 {
        HANDLE_PX * self.ppp
    }

    fn cascade_px(&self) -> f32 {
        CASCADE_PX * self.ppp
    }

    /// 連続して全体が変わる操作の間は簡易描画にし、止まったら高画質で描き直す
    fn start_preview(&mut self) {
        self.preview_until = Some(Instant::now() + PREVIEW);
    }

    fn stop_drag(&mut self) {
        self.drag = Drag::None;
    }

    /// 新規作成・読込の後：表示回転を戻して全体表示
    pub fn reset_view(&mut self) {
        self.stop_drag();
        self.view.view_angle = 0.0;
        self.view.zoom = 1.0;
        self.fit_pending = true;
    }

    /// 全体表示（FR-42）。描画先の大きさが未定なら、分かったときに行う
    pub fn fit(&mut self, prj: &Project) {
        if self.view.w > 1 && self.view.h > 1 {
            self.view.fit(prj, self.ppp);
            self.fit_pending = false;
        } else {
            self.fit_pending = true;
        }
    }

    pub fn zoom_step(&mut self, prj: &Project, dir: i32) {
        if prj.board.is_some() {
            let z = if dir > 0 { self.view.zoom * ZOOM_STEP } else { self.view.zoom / ZOOM_STEP };
            self.view.zoom_at_center(prj, z);
        }
    }

    pub fn actual_size(&mut self, prj: &Project) {
        if prj.board.is_some() {
            self.view.zoom_at_center(prj, 1.0);
        }
    }

    pub fn rotate_view(&mut self, prj: &Project, delta: f32) {
        if prj.board.is_some() {
            self.view.set_view_angle(self.view.view_angle + delta);
        }
    }

    pub fn reset_view_rotation(&mut self, prj: &Project) {
        if prj.board.is_some() {
            self.view.set_view_angle(0.0);
        }
    }

    /// FR-10：表示中央に追加して選択する（複数同時追加時は seq 番目ほど右下へずらす）
    pub fn add_sticker(&mut self, prj: &mut Project, path: &std::path::Path, seq: usize) -> bool {
        let (cx, cy) = self.view.center();
        let d = seq as f32 * self.cascade_px();
        let (bx, by) = self.view.screen_to_board(prj, cx + d, cy + d);
        match prj.add_sticker(path, bx, by) {
            Ok(idx) => {
                prj.select(Some(idx));
                true
            }
            Err(_) => false,
        }
    }

    /// 選択中で編集できるステッカー。ドラッグ中・未選択は None、ロック中・非表示は警告音を鳴らして None（FR-21）
    fn editable_selection(&self, prj: &Project) -> Option<usize> {
        let sel = prj.selected.filter(|_| self.drag == Drag::None)?;
        if !prj.is_editable(Some(sel)) {
            win32::beep_warning();
            return None;
        }
        Some(sel)
    }

    pub fn delete_selected(&mut self, prj: &mut Project) {
        if let Some(sel) = self.editable_selection(prj) {
            prj.delete_sticker(sel);
        }
    }

    /// FR-17：画面上で右下へずらした位置に複製（表示回転・ズームに関係なく見た目が一定）
    pub fn duplicate_selected(&mut self, prj: &mut Project) {
        let Some(sel) = prj.selected else { return };
        if self.drag != Drag::None {
            return;
        }
        let d = self.cascade_px();
        let (dx, dy) = self.view.screen_delta_to_board(prj, d, d);
        if prj.duplicate_sticker(sel, dx, dy).is_none() {
            win32::beep_warning();
        }
    }

    pub fn flip_selected(&mut self, prj: &mut Project, horizontal: bool) {
        if let Some(sel) = self.editable_selection(prj) {
            prj.flip_sticker(sel, horizontal);
        }
    }

    /// カーソル位置（板座標）。板の外なら None
    pub fn cursor_board_pos(&self, prj: &Project) -> Option<(f32, f32)> {
        let b = prj.board.as_ref()?;
        let (mx, my) = self.mouse?;
        let (bx, by) = self.view.screen_to_board(prj, mx, my);
        (bx >= 0.0 && by >= 0.0 && bx < b.img_w() as f32 && by < b.img_h() as f32).then_some((bx, by))
    }

    fn mouse_angle(&self, x: f32, y: f32) -> f32 {
        (y - self.pivot.1).atan2(x - self.pivot.0).to_degrees()
    }

    fn hit_handle(&self, prj: &Project, x: f32, y: f32) -> Option<Handle> {
        // ロック中・非表示のステッカーはハンドル操作不可（FR-20,21）
        if !prj.is_editable(prj.selected) {
            return None;
        }
        let h = self.view.handles(prj, self.handle_px())?;
        let r = self.handle_px() + 2.0; // 少し広めに当たり判定
        let near = |(px, py): (f32, f32)| (x - px).powi(2) + (y - py).powi(2) <= r * r;
        if near(h.rotate) {
            Some(Handle::Rotate)
        } else if h.corners.iter().any(|&c| near(c)) {
            Some(Handle::Scale)
        } else {
            None
        }
    }

    fn begin_drag(&mut self, mode: Drag, button: egui::PointerButton) {
        self.drag = mode;
        self.drag_button = button;
    }

    fn start_pan(&mut self, prj: &Project, x: f32, y: f32, button: egui::PointerButton) {
        if prj.board.is_some() {
            self.pan_last = (x, y);
            self.begin_drag(Drag::Pan, button);
        }
    }

    /// 拡縮・回転は選択中ステッカーの中心を基準にする
    fn start_transform(&mut self, prj: &Project, mode: Drag, x: f32, y: f32) {
        let Some(it) = prj.selected_item() else { return };
        self.pivot = self.view.board_to_screen(prj, it.cx, it.cy);
        self.drag_start_dist = ((x - self.pivot.0).powi(2) + (y - self.pivot.1).powi(2)).sqrt().max(1.0);
        self.drag_start_ang = self.mouse_angle(x, y);
        self.drag_scale = it.scale;
        self.drag_angle = it.angle;
        self.begin_drag(mode, egui::PointerButton::Primary);
    }

    /// FR-45：表示回転は板画像の中心を軸にする
    fn start_view_rotate(&mut self, x: f32, y: f32, button: egui::PointerButton) {
        self.pivot = (self.view.off_x, self.view.off_y);
        self.drag_start_ang = self.mouse_angle(x, y);
        self.drag_angle = self.view.view_angle;
        self.begin_drag(Drag::ViewRot, button);
    }

    fn on_left_down(&mut self, prj: &mut Project, x: f32, y: f32, space: bool, r_key: bool) {
        if prj.board.is_none() {
            return;
        }
        let button = egui::PointerButton::Primary;
        if r_key {
            self.start_view_rotate(x, y, button);
            return;
        }
        let mut hit = None;
        if !space {
            // 選択中ステッカーのハンドルを最優先
            if let Some(h) = self.hit_handle(prj, x, y) {
                self.start_transform(prj, if h == Handle::Rotate { Drag::Rotate } else { Drag::Scale }, x, y);
                return;
            }
            // FR-12：ステッカー上なら選択して移動、それ以外はパン
            let (bx, by) = self.view.screen_to_board(prj, x, y);
            hit = prj.hit_test(bx, by);
        }
        match hit {
            Some(i) => {
                // ロック中は選択だけ行い、ドラッグはパンにする（FR-21）
                prj.select(Some(i));
                if prj.is_editable(Some(i)) {
                    self.drag_c = (prj.stickers[i].cx, prj.stickers[i].cy);
                    self.drag_b = self.view.screen_to_board(prj, x, y);
                    self.begin_drag(Drag::Move, button);
                } else {
                    self.start_pan(prj, x, y, button);
                }
            }
            None => {
                if !space {
                    prj.select(None); // 空白クリックで選択解除
                }
                self.start_pan(prj, x, y, button);
            }
        }
    }

    fn on_mouse_move(&mut self, prj: &mut Project, s: &Settings, x: f32, y: f32, shift: bool) {
        let sel = prj.selected;
        match self.drag {
            Drag::Pan => {
                // 移動量は物理ピクセル単位に丸める（端数が変わると作り置きの絵が使えず全部描き直しになる）
                let (dx, dy) = ((x - self.pan_last.0).round(), (y - self.pan_last.1).round());
                self.view.off_x += dx;
                self.view.off_y += dy;
                self.pan_last.0 += dx;
                self.pan_last.1 += dy;
            }
            Drag::Move => {
                // FR-13：ドラッグ量を板座標に換算して移動（表示回転中も見た目どおりに動く）
                let (bx, by) = self.view.screen_to_board(prj, x, y);
                if let Some(i) = sel {
                    prj.move_sticker(i, self.drag_c.0 + (bx - self.drag_b.0), self.drag_c.1 + (by - self.drag_b.1));
                }
            }
            Drag::Scale => {
                // FR-14：中心からの距離の比で縦横比を保って拡縮
                let d = ((x - self.pivot.0).powi(2) + (y - self.pivot.1).powi(2)).sqrt();
                if let Some(i) = sel {
                    prj.scale_sticker(i, self.drag_scale * d / self.drag_start_dist);
                }
            }
            Drag::Rotate => {
                // FR-15：マウス方向の変化量だけ回転（Shift で刻み）
                let a = self.drag_angle + (self.mouse_angle(x, y) - self.drag_start_ang);
                if let Some(i) = sel {
                    prj.rotate_sticker(i, if shift { snap_angle(a, s) } else { a });
                }
            }
            Drag::ViewRot => {
                let a = self.drag_angle + (self.mouse_angle(x, y) - self.drag_start_ang);
                self.view.set_view_angle(if shift { snap_angle(a, s) } else { a });
                self.start_preview();
            }
            Drag::None => {}
        }
    }

    /// ホイール1回分。notch は奥へ回すと正（1段 = 1.0）
    fn on_wheel(&mut self, prj: &mut Project, s: &Settings, notch: f32, m: egui::Modifiers, (x, y): (f32, f32)) {
        let (shift, ctrl) = (m.shift, m.ctrl);
        if self.drag != Drag::None && shift {
            return;
        }
        let notch = if shift {
            // 回転は1段ずつ。1段に満たない入力は貯めて、1段分になったら回す
            self.rot_notch += notch;
            let n = self.rot_notch.trunc();
            self.rot_notch -= n;
            if n == 0.0 {
                return;
            }
            n
        } else {
            notch
        };
        if shift && prj.is_editable(prj.selected) {
            // FR-15：Shift+ホイールで刻み、Ctrl+Shift+ホイールで1°回転（奥へ回すと時計回り）
            let i = prj.selected.unwrap_or_default();
            let cur = prj.stickers[i].angle;
            let a = if ctrl { cur + notch } else { snap_angle(cur, s) + notch * s.rotate_step as f32 };
            prj.rotate_sticker(i, a);
            return;
        }
        if shift && prj.selected.is_none() {
            // 未選択時は同じ操作で全体の表示を回転（FR-45）
            self.start_preview();
            let v = self.view.view_angle;
            let a = if ctrl { v + notch } else { snap_angle(v, s) + notch * s.rotate_step as f32 };
            self.view.set_view_angle(a);
            return;
        }
        if shift {
            return; // 選択中だが編集できない：C版と同じく何もしない
        }
        // FR-40：ホイール回転でカーソル位置中心にズーム
        self.start_preview();
        let z = self.view.zoom * (1.0 + s.zoom_percent as f32 / 100.0).powf(notch);
        self.view.zoom_at(prj, z, x, y);
    }

    /// FR-13：矢印キーで画面上 1px、Shift+矢印で 10px 移動
    fn on_arrow(&mut self, prj: &mut Project, dx: f32, dy: f32) {
        let Some(sel) = prj.selected.filter(|&i| prj.is_editable(Some(i))) else { return };
        if self.drag != Drag::None {
            return;
        }
        let (bx, by) = self.view.screen_delta_to_board(prj, dx, dy);
        self.nudging = true;
        let it = &prj.stickers[sel];
        prj.move_sticker(sel, it.cx + bx, it.cy + by);
    }

    fn cursor_for(&self, prj: &Project, space: bool, r_key: bool) -> CursorIcon {
        match self.drag {
            Drag::Pan => return CursorIcon::Grabbing,
            Drag::Move => return CursorIcon::Move,
            Drag::Scale => return CursorIcon::ResizeNwSe,
            Drag::Rotate | Drag::ViewRot => return CursorIcon::Crosshair,
            Drag::None => {}
        }
        if r_key {
            return CursorIcon::Crosshair;
        }
        if space {
            return CursorIcon::Grab;
        }
        if let (Some((x, y)), true) = (self.mouse, prj.board.is_some()) {
            match self.hit_handle(prj, x, y) {
                Some(Handle::Scale) => return CursorIcon::ResizeNwSe,
                Some(Handle::Rotate) => return CursorIcon::Crosshair,
                None => {}
            }
            let (bx, by) = self.view.screen_to_board(prj, x, y);
            if prj.is_editable(prj.hit_test(bx, by)) {
                return CursorIcon::Move;
            }
        }
        CursorIcon::Default
    }

    /// キャンバスを描き、マウス・キー操作を処理する。keys はキー操作を受けてよいか
    /// （入力欄の編集中・ダイアログ表示中は受けない）。右クリックのメニューを付けるための応答を返す
    pub fn show(&mut self, ui: &mut egui::Ui, prj: &mut Project, s: &Settings, keys: bool) -> egui::Response {
        let ctx = ui.ctx().clone();
        self.ppp = ctx.pixels_per_point();
        let full = ui.available_rect_before_wrap();
        // 物理ピクセルの境目に揃えて、テクスチャを 1:1 で表示する
        let min = pos2((full.min.x * self.ppp).ceil(), (full.min.y * self.ppp).ceil());
        let max = pos2((full.max.x * self.ppp).floor(), (full.max.y * self.ppp).floor());
        let (w, h) = ((max.x - min.x).max(1.0) as i32, (max.y - min.y).max(1.0) as i32);
        let origin = pos2(min.x / self.ppp, min.y / self.ppp);
        let rect = Rect::from_min_size(origin, vec2(w as f32, h as f32) / self.ppp);
        let resp = ui.allocate_rect(full, Sense::click_and_drag());
        self.view.w = w;
        self.view.h = h;
        if self.fit_pending {
            self.fit(prj);
        }

        let to_px = |p: Pos2| ((p.x - rect.min.x) * self.ppp, (p.y - rect.min.y) * self.ppp);
        let (pointer, mods, space, r_key) =
            ctx.input(|i| (i.pointer.latest_pos(), i.modifiers, keys && i.key_down(Key::Space), keys && i.key_down(Key::R) && !i.modifiers.ctrl));
        let hovered = resp.hovered() || (self.drag != Drag::None);
        self.mouse = pointer.filter(|p| resp.hovered() && rect.contains(*p)).map(to_px);

        // ---- マウス ----
        if let Some(p) = pointer.filter(|_| hovered) {
            let (x, y) = to_px(p);
            let (pressed, released, scrolls) = ctx.input(|i| {
                let pressed: Vec<egui::PointerButton> = [egui::PointerButton::Primary, egui::PointerButton::Middle, egui::PointerButton::Secondary]
                    .into_iter()
                    .filter(|&b| i.pointer.button_pressed(b))
                    .collect();
                let released = self.drag != Drag::None && i.pointer.button_released(self.drag_button);
                let scrolls: Vec<(egui::Vec2, egui::MouseWheelUnit, egui::Modifiers)> = i
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, modifiers, .. } => Some((*delta, *unit, *modifiers)),
                        _ => None,
                    })
                    .collect();
                (pressed, released, scrolls)
            });
            if released {
                self.stop_drag();
            }
            if self.drag == Drag::None && resp.hovered() {
                for b in pressed {
                    match b {
                        egui::PointerButton::Primary => self.on_left_down(prj, x, y, space, r_key),
                        egui::PointerButton::Middle => self.start_pan(prj, x, y, b),
                        // 右ボタン：押した所のステッカーを選び（右クリックのメニューの対象）、
                        // そのままドラッグすれば全体の表示を回転（FR-45、Shift で刻み）
                        _ if prj.board.is_some() => {
                            let (bx, by) = self.view.screen_to_board(prj, x, y);
                            prj.select(prj.hit_test(bx, by));
                            self.start_view_rotate(x, y, b);
                        }
                        _ => {}
                    }
                    if self.drag != Drag::None {
                        break;
                    }
                }
            } else {
                self.on_mouse_move(prj, s, x, y, mods.shift);
            }
            if resp.hovered() && prj.board.is_some() {
                for (delta, unit, m) in scrolls {
                    // 1段 = 1.0 に揃える（ポイント単位で来たときは 1段 = 50pt とみなす）
                    let k = match unit {
                        egui::MouseWheelUnit::Line => 1.0,
                        egui::MouseWheelUnit::Page => 3.0,
                        egui::MouseWheelUnit::Point => 1.0 / 50.0,
                    };
                    if delta.x != 0.0 {
                        // チルトホイールは左右スクロール
                        // 整数 px だけ動かす（端数が変わると作り置きの絵を作り直すため）。残りは持ち越す
                        self.tilt_rem += delta.x * k * TILT_PX;
                        let d = self.tilt_rem.round();
                        self.tilt_rem -= d;
                        self.view.off_x += d;
                    }
                    if delta.y != 0.0 {
                        self.on_wheel(prj, s, delta.y * k, m, (x, y));
                    }
                }
            }
        } else if self.drag != Drag::None && !ctx.input(|i| i.pointer.button_down(self.drag_button)) {
            self.stop_drag();
        }

        // ---- キー（Space・R・矢印・Esc） ----
        if keys {
            let (arrows, esc) = ctx.input(|i| {
                let step = if i.modifiers.shift { 10.0 } else { 1.0 };
                let mut d = (0.0, 0.0);
                if !i.modifiers.ctrl && !i.modifiers.alt {
                    for (k, dx, dy) in [(Key::ArrowLeft, -1.0, 0.0), (Key::ArrowRight, 1.0, 0.0), (Key::ArrowUp, 0.0, -1.0), (Key::ArrowDown, 0.0, 1.0)] {
                        let n = i.events.iter().filter(|e| matches!(e, egui::Event::Key { key, pressed: true, .. } if *key == k)).count() as f32;
                        d.0 += dx * step * n;
                        d.1 += dy * step * n;
                    }
                }
                (d, i.key_pressed(Key::Escape))
            });
            if arrows != (0.0, 0.0) {
                self.on_arrow(prj, arrows.0, arrows.1);
            }
            if esc && prj.selected.is_some() {
                prj.select(None);
            }
        }
        // 矢印キーを離したら移動を確定する（履歴に積む）
        if self.nudging {
            let held = ctx.input(|i| [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown].iter().any(|&k| i.key_down(k)));
            if !held || !keys {
                self.nudging = false;
            }
        }
        // 右クリック（ドラッグしなかった）なら、押してから離すまでのわずかな表示回転を取り消す
        if resp.secondary_clicked() && prj.board.is_some() && self.view.view_angle != self.drag_angle {
            self.view.set_view_angle(self.drag_angle);
        }
        if resp.hovered() || self.drag != Drag::None {
            ctx.set_cursor_icon(self.cursor_for(prj, space, r_key));
        }

        // ---- 描画 ----
        let preview = match self.preview_until {
            Some(t) if Instant::now() < t => {
                ctx.request_repaint_after(t - Instant::now());
                true
            }
            _ => {
                self.preview_until = None;
                false
            }
        };
        self.paint(ui, prj, rect, preview);
        resp
    }

    fn paint(&mut self, ui: &egui::Ui, prj: &Project, rect: Rect, preview: bool) {
        let painter = ui.painter_at(rect);
        let unchanged = self.drawn.as_ref().is_some_and(|(p, v, pv)| *pv == preview && *v == self.view && p.same_content(prj));
        if !unchanged {
            let px = self.renderer.render(prj, &self.view, preview);
            // 乗算済み BGRA（0xAARRGGBB）→ egui の Color32（乗算済み RGBA）
            // 画面全体の変換なので全コアで分担する（NFR-01）
            let pixels = px.par_iter().map(|&c| Color32::from_rgba_premultiplied((c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8)).collect();
            let size = [self.view.w as usize, self.view.h as usize];
            let image = egui::ColorImage::new(size, pixels);
            match &mut self.texture {
                Some(t) => t.set(image, TextureOptions::NEAREST),
                None => self.texture = Some(ui.ctx().load_texture("canvas", image, TextureOptions::NEAREST)),
            }
            self.drawn = Some((prj.clone(), self.view.clone(), preview));
        }
        if let Some(t) = &self.texture {
            painter.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        if prj.board.is_none() {
            // 板未設定時の案内
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, GUIDE, egui::FontId::proportional(12.0), Color32::from_gray(220));
            return;
        }
        self.paint_selection(&painter, prj, rect);
    }

    /// 選択枠（白の実線＋黒の破線）と拡縮・回転ハンドル
    fn paint_selection(&self, painter: &egui::Painter, prj: &Project, rect: Rect) {
        let Some(h) = self.view.handles(prj, self.handle_px()) else { return };
        let to_pt = |(x, y): (f32, f32)| pos2(rect.min.x + x / self.ppp, rect.min.y + y / self.ppp);
        let editable = prj.is_editable(prj.selected);
        let line = 1.0 / self.ppp; // 1 物理ピクセル
        let white = Stroke::new(line, Color32::WHITE);
        let black = Stroke::new(line, Color32::BLACK);
        let mut frame: Vec<Pos2> = h.corners.iter().map(|&c| to_pt(c)).collect();
        frame.push(frame[0]);
        let stem = [to_pt(h.top), to_pt(h.rotate)];

        // ロック中・非表示は枠だけ描き、ハンドルを出さない（操作できないことが見て分かるように）
        painter.add(Shape::line(frame.clone(), white));
        if editable {
            painter.line_segment(stem, white);
        }
        let (dash, gap) = (3.0 * line, 1.0 * line);
        painter.extend(Shape::dashed_line(&frame, black, dash, gap));
        if editable {
            painter.extend(Shape::dashed_line(&stem, black, dash, gap));
            // 四隅＝拡縮ハンドル（四角）、上＝回転ハンドル（丸）
            let r = HANDLE_PX;
            for &c in &h.corners {
                let rc = Rect::from_center_size(to_pt(c), vec2(r * 2.0, r * 2.0));
                painter.rect_filled(rc, 0.0, Color32::WHITE);
                painter.rect_stroke(rc, 0.0, black, egui::StrokeKind::Middle);
            }
            painter.circle(to_pt(h.rotate), r, Color32::WHITE, black);
        }
    }
}
