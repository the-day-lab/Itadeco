//! 画像の編集ダイアログ（切り抜き・指定色の透明化）。板・ステッカー共通
//!
//! 元画像の全体を表示し、切り抜きはドラッグで範囲を、透明化は消したい色をクリックして指定する。
//! プレビューは縮小段（長辺 PREVIEW_MAX 以下）で作り、OK で原寸に当てる。元の画像ファイルは変更しない。

use super::msgbox::BUTTON_SIZE;
use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureOptions, epaint, pos2, vec2};
use itadeco::core::edit::{self, ColorKey, Crop, ImageEdit, TOLERANCE_DEF, TOLERANCE_MAX};
use itadeco::core::layer::{LayerItem, Project};
use itadeco::core::raster::{Img, unpremultiply_px};
use std::sync::Arc;

/// プレビューに使う縮小段の長辺の上限（これ以下になる段を使う）
const PREVIEW_MAX: usize = 1024;
/// 市松模様（透明部分の目印）の1マス
const CHECKER: f32 = 6.0;
/// 切り抜き枠のつまみの大きさ・辺をつかめる距離（画面 px）
const HANDLE: f32 = 8.0;
const GRAB: f32 = 7.0;
/// 切り抜き枠の最小の大きさ（画面 px）
const MIN_FRAME: f32 = 12.0;
/// プレビューの周りの余白（画像の端にある枠のつまみもつかめるように）
const MARGIN: f32 = HANDLE;

/// 切り抜き枠のドラッグ（座標は向きを変えた表示の px）
#[derive(Clone, Copy)]
enum CropDrag {
    /// 枠の外から新しく囲む（始点）
    New(Pos2),
    /// 辺・角を動かす（左・上・右・下のどれを動かすか、始めた時の枠と位置）
    Edges { side: [bool; 4], start: Rect, from: Pos2 },
    /// 枠ごと動かす（始めた時の切り抜き範囲。大きさは変えずに位置だけずらす）
    Move { start: Crop, from: Pos2 },
}

impl CropDrag {
    /// ドラッグ中の操作に当たるマウスの位置（カーソルの形用）
    fn hit(self) -> Hit {
        match self {
            CropDrag::New(_) => Hit::Outside,
            CropDrag::Edges { side, .. } => Hit::Edges(side),
            CropDrag::Move { .. } => Hit::Inside,
        }
    }
}

/// プレビューのテクスチャと、それを作った時の透明化の設定
struct Preview {
    texture: egui::TextureHandle,
    keys: Vec<ColorKey>,
    /// 原寸で透明化して作ったか（false：スライダー操作中の速い仮の表示）
    exact: bool,
}

/// 編集する画像
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Board,
    Sticker(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Crop,
    Key,
}

/// OK・キャンセルの結果
pub enum Outcome {
    Open,
    Closed,
    /// OK で反映した（板の切り抜きを変えた場合は true：表示を合わせ直す）
    Applied {
        board_cropped: bool,
    },
}

pub struct ImageEditor {
    target: Target,
    src: Arc<Img>,
    /// 編集中の設定・開いたときの設定
    edit: ImageEdit,
    orig: ImageEdit,
    tool: Tool,
    /// 透明化の許容範囲・つながり（すべての透明化に共通で当てる）
    tolerance: u8,
    contiguous: bool,
    /// プレビューに使う縮小段
    level: usize,
    preview: Option<Preview>,
    /// 許容範囲のスライダーをドラッグ中か
    sliding: bool,
    /// 切り抜き枠のドラッグ中の操作
    drag: Option<CropDrag>,
    /// 表示の向き（時計回りに 90°×quarter）。キャンバスでの見た目に近い向きで出す
    quarter: u8,
    /// 表示の左右・上下反転（ステッカーの反転。元画像の向きで反転してから回す）
    flip: (bool, bool),
}

/// 角度（度）に近い 90° 単位の向き（0〜3）
fn quarter_of(angle: f32) -> u8 {
    (angle / 90.0).round().rem_euclid(4.0) as u8
}

impl ImageEditor {
    /// 開けないとき（板が無い・画像が見つからない）は理由を返す
    pub fn open(prj: &Project, target: Target) -> Result<ImageEditor, &'static str> {
        let it: &LayerItem = match target {
            Target::Board => prj.board.as_ref().ok_or("先に板画像を開いてください。")?,
            Target::Sticker(i) => prj.stickers.get(i).ok_or("ステッカーを選択してください。")?,
        };
        if it.missing {
            return Err("画像ファイルが見つからないため、編集できません。");
        }
        let src = it.source.clone();
        let level = src.levels.iter().position(|l| l.w.max(l.h) <= PREVIEW_MAX).unwrap_or(src.levels.len() - 1);
        let key = it.edit.keys.last().copied();
        // 板の回転・ステッカーの回転を合わせた見た目の向き（表示回転は含めない）
        let angle = match target {
            Target::Board => prj.board_angle(),
            Target::Sticker(_) => prj.board_angle() + it.angle,
        };
        Ok(ImageEditor {
            target,
            src,
            edit: it.edit.clone(),
            orig: it.edit.clone(),
            tool: if !it.edit.keys.is_empty() && it.edit.crop.is_none() { Tool::Key } else { Tool::Crop },
            tolerance: key.map_or(TOLERANCE_DEF, |k| k.tolerance),
            contiguous: key.is_none_or(|k| k.contiguous),
            level,
            preview: None,
            sliding: false,
            drag: None,
            quarter: quarter_of(angle),
            flip: match target {
                Target::Board => (false, false),
                Target::Sticker(_) => (it.flip_h, it.flip_v),
            },
        })
    }

    fn title(&self) -> &'static str {
        match self.target {
            Target::Board => "板の画像を編集",
            Target::Sticker(_) => "ステッカーの画像を編集",
        }
    }

    // 透明化だけ当てた画像をテクスチャにする（切り抜きは枠で示すので当てない）
    fn update_texture(&mut self, ctx: &egui::Context) {
        // スライダー操作中は仮の表示のままでよい
        if self.preview.as_ref().is_some_and(|p| p.keys == self.edit.keys && (p.exact || self.sliding)) {
            return;
        }
        // 原寸で透明化してから縮める（OK 後の結果と同じに見えるように）。
        // スライダー操作中は毎回原寸でやると重いので、縮小段で透明化した仮の表示にし、離したら作り直す
        let exact = !self.sliding;
        let lv = edit::keyed_level(&self.src, &self.edit.keys, self.level, exact);
        let mut texture = self.preview.take().map(|p| p.texture);
        super::upload_bgra(ctx, &mut texture, "image_edit", &lv.px, [lv.w, lv.h], TextureOptions::LINEAR);
        self.preview = texture.map(|texture| Preview { texture, keys: self.edit.keys.clone(), exact });
    }

    /// 透明化の設定を、画面の値（許容範囲・つながり）で更新する（すべての所に共通）
    fn sync_key(&mut self) {
        for k in &mut self.edit.keys {
            k.tolerance = self.tolerance;
            k.contiguous = self.contiguous;
        }
    }

    /// 元画像の (x, y) をクリックした：透明になっている所ならその透明化を取り消し、
    /// そうでなければその色を透明にする所として加える
    fn toggle_key(&mut self, x: u32, y: u32) {
        // どの透明化が消しているかは原寸で調べる（OK 後の結果と合わせる）
        let lv0 = &self.src.levels[0];
        if let Some(i) = edit::key_at(&lv0.px, lv0.w as u32, lv0.h as u32, &self.edit.keys, x, y) {
            self.edit.keys.remove(i);
            return;
        }
        let [r, g, b, a] = unpremultiply_px(lv0.px[y as usize * lv0.w + x as usize]);
        // もともと透明な所をクリックしたときは何もしない
        if a > 0 {
            self.edit.keys.push(ColorKey { rgb: [r, g, b], seed: (x, y), tolerance: self.tolerance, contiguous: self.contiguous });
        }
    }

    /// 毎フレーム描く。OK で prj へ反映する
    pub fn show(&mut self, ctx: &egui::Context, active: bool, prj: &mut Project) -> Outcome {
        self.update_texture(ctx);
        // 数値を入力中の Enter は入力の確定なので、OK にしない（描く前に調べる。Enter で入力欄から外れるため）
        let typing = ctx.text_edit_focused();
        let (mut ok, mut cancel) = (false, false);
        let screen = ctx.content_rect();
        // プレビュー枠は窓の大きさに合わせる
        let area = vec2((screen.width() * 0.7).clamp(240.0, 900.0), (screen.height() * 0.55).clamp(160.0, 640.0));
        egui::Modal::new(egui::Id::unique("image_edit")).show(ctx, |ui| {
            ui.add_enabled_ui(active, |ui| self.contents(ui, area, &mut ok, &mut cancel));
        });
        // 操作で透明化が変わったら、この場でテクスチャを作り直す（差し替えはこのフレームの描画に間に合う）
        self.update_texture(ctx);
        if !active {
            return Outcome::Open;
        }
        let (enter, esc) = ctx.input(|i| (i.key_pressed(Key::Enter) && !typing, i.key_pressed(Key::Escape)));
        if cancel || esc {
            return Outcome::Closed;
        }
        if !(ok || enter) {
            return Outcome::Open;
        }
        if self.edit == self.orig {
            return Outcome::Closed;
        }
        let board_cropped = match self.target {
            Target::Board => prj.set_board_edit(self.edit.clone()),
            Target::Sticker(i) => {
                prj.set_sticker_edit(i, self.edit.clone());
                false
            }
        };
        Outcome::Applied { board_cropped }
    }

    fn contents(&mut self, ui: &mut egui::Ui, area: egui::Vec2, ok: &mut bool, cancel: &mut bool) {
        ui.heading(self.title());
        // スライダーは透明化の道具でだけ出す（下で毎フレーム調べ直す）
        self.sliding = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.tool, Tool::Crop, "切り抜き");
            ui.radio_value(&mut self.tool, Tool::Key, "色を透明にする");
        });
        ui.label(match self.tool {
            Tool::Crop => "残したい範囲をドラッグで囲んでください。枠の角・辺をドラッグすると大きさ、枠の中をドラッグすると位置を直せます。",
            Tool::Key => "消したい所をクリックすると透明になります（何か所でも可）。透明にした所をもう一度クリックすると元に戻ります。",
        });
        ui.add_space(4.0);
        self.image_view(ui, area);
        ui.add_space(6.0);
        let (w, h) = (self.src.w, self.src.h);
        // 道具を切り替えても窓の高さが変わらないよう、設定欄の高さをそろえる
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 72.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_height(72.0);
            match self.tool {
                Tool::Crop => {
                    ui.horizontal(|ui| {
                        let r = self.edit.rect(w, h);
                        ui.label(if self.edit.crop.is_some() {
                            format!("範囲: 左 {} 上 {}  幅 {} × 高さ {} px（元画像 {w} × {h} px）", r.x, r.y, r.w, r.h)
                        } else {
                            format!("切り抜きなし（元画像 {w} × {h} px）")
                        });
                        if ui.add_enabled(self.edit.crop.is_some(), egui::Button::new("切り抜きを解除")).clicked() {
                            self.edit.crop = None;
                        }
                    });
                }
                Tool::Key => {
                    ui.horizontal(|ui| {
                        let n = self.edit.keys.len();
                        if n == 0 {
                            ui.label("透明にした所: なし");
                        } else {
                            ui.label(format!("透明にした所: {n} か所"));
                            // 色見本（多いときは新しいものから）
                            for k in self.edit.keys.iter().rev().take(12) {
                                let (rect, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                                ui.painter().rect_filled(rect, 2.0, Color32::from_rgb(k.rgb[0], k.rgb[1], k.rgb[2]));
                                ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::GRAY), StrokeKind::Inside);
                                resp.on_hover_text(format!("#{:02X}{:02X}{:02X}", k.rgb[0], k.rgb[1], k.rgb[2]));
                            }
                        }
                        if ui.add_enabled(n > 0, egui::Button::new("最後の1つを取り消す")).clicked() {
                            self.edit.keys.pop();
                        }
                        if ui.add_enabled(n > 0, egui::Button::new("すべて解除")).clicked() {
                            self.edit.keys.clear();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("近い色まで消す範囲:");
                        let r = ui.add(egui::Slider::new(&mut self.tolerance, 0..=TOLERANCE_MAX).suffix(" %"));
                        self.sliding = r.dragged();
                        if r.changed() {
                            self.sync_key();
                        }
                    });
                    if ui.checkbox(&mut self.contiguous, "クリックした所とつながった部分だけ消す（ステッカー内の同じ色は残す）").changed()
                    {
                        self.sync_key();
                    }
                }
            }
        });
        ui.add_space(4.0);
        ui.weak("元の画像ファイルは変更されません。設定はプロジェクト（.itdc）に保存されます。");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("すべて元に戻す").clicked() {
                self.edit = ImageEdit::default();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                *cancel |= ui.add(egui::Button::new("キャンセル").min_size(BUTTON_SIZE)).clicked();
                *ok |= ui.add(egui::Button::new("OK").min_size(BUTTON_SIZE)).clicked();
            });
        });
    }

    // 画像を表示し、ドラッグ（切り抜き）・クリック（色の指定）を受け付ける
    fn image_view(&mut self, ui: &mut egui::Ui, area: egui::Vec2) {
        let (w, h) = (self.src.w as f32, self.src.h as f32);
        let q = self.quarter;
        // 向きを変えた後の幅・高さ
        let (vw, vh) = if q % 2 == 1 { (h, w) } else { (w, h) };
        let k = ((area.x - 2.0 * MARGIN) / vw).min((area.y - 2.0 * MARGIN) / vh);
        let (resp, painter) = ui.allocate_painter(vec2(vw * k, vh * k) + vec2(MARGIN, MARGIN) * 2.0, Sense::click_and_drag());
        // 画像を描く所（周りの余白は枠のつまみ用）
        let rect = resp.rect.shrink(MARGIN);
        // 元画像の座標 ⇔ 向きを変えた表示の座標（どちらも px。反転してから時計回りに 90°×q）
        let (fh, fv) = self.flip;
        let flip = move |x: f32, y: f32| (if fh { w - x } else { x }, if fv { h - y } else { y });
        let to_view = move |x: f32, y: f32| {
            let (x, y) = flip(x, y);
            match q {
                1 => (h - y, x),
                2 => (w - x, h - y),
                3 => (y, w - x),
                _ => (x, y),
            }
        };
        let from_view = move |u: f32, v: f32| {
            let (x, y) = match q {
                1 => (v, h - u),
                2 => (w - u, h - v),
                3 => (w - v, u),
                _ => (u, v),
            };
            flip(x, y)
        };
        // 画面の位置 ⇔ 表示の px
        let to_vpx = |p: Pos2| pos2((p.x - rect.min.x) / k, (p.y - rect.min.y) / k);
        let to_screen = |r: Rect| Rect::from_min_max(rect.min + r.min.to_vec2() * k, rect.min + r.max.to_vec2() * k);
        checker(&painter, rect);
        if let Some(pv) = &self.preview {
            // 四隅に、向きに合わせた元画像の位置（UV）を当てて描く
            let mut mesh = epaint::Mesh::with_texture(pv.texture.id());
            for c in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()] {
                let v = to_vpx(c);
                let (x, y) = from_view(v.x, v.y);
                mesh.vertices.push(epaint::Vertex { pos: c, uv: pos2(x / w, y / h), color: Color32::WHITE });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
        // 今の切り抜き範囲（表示の px。切り抜きなしは画像全体）
        let whole = Rect::from_min_max(Pos2::ZERO, pos2(vw, vh));
        let c = self.edit.rect(self.src.w, self.src.h);
        let (u0, v0) = to_view(c.x as f32, c.y as f32);
        let (u1, v1) = to_view((c.x + c.w) as f32, (c.y + c.h) as f32);
        let frame = Rect::from_two_pos(pos2(u0, v0), pos2(u1, v1));
        match self.tool {
            Tool::Crop => {
                let hover = if self.drag.is_none() { resp.hover_pos().map(|p| self.crop_hit(frame, to_vpx(p), k)) } else { None };
                // ドラッグの判定は少し動いてから始まるので、つかんだ所はボタンを押した位置で調べる
                if resp.drag_started()
                    && let Some(p) = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos())
                {
                    let p = to_vpx(p);
                    self.drag = Some(match self.crop_hit(frame, p, k) {
                        Hit::Edges(side) => CropDrag::Edges { side, start: frame, from: p },
                        Hit::Inside => CropDrag::Move { start: c, from: p },
                        Hit::Outside => CropDrag::New(whole.clamp(p)),
                    });
                }
                if let (Some(d), Some(p)) = (self.drag, resp.interact_pointer_pos())
                    && resp.dragged()
                {
                    let p = to_vpx(p);
                    // 枠の最小の大きさ（表示の px）
                    let m = (MIN_FRAME / k).max(1.0);
                    self.edit.crop = match d {
                        CropDrag::New(from) => {
                            let r = Rect::from_two_pos(from, whole.clamp(p));
                            // 小さすぎる範囲（クリック程度）は切り抜きにしない
                            if r.width() * k < 4.0 || r.height() * k < 4.0 { None } else { self.crop_of(r, &from_view) }
                        }
                        CropDrag::Edges { side, start, from } => {
                            let d = p - from;
                            let mut r = start;
                            if side[0] {
                                r.min.x = (start.min.x + d.x).min(start.max.x - m).max(0.0);
                            }
                            if side[1] {
                                r.min.y = (start.min.y + d.y).min(start.max.y - m).max(0.0);
                            }
                            if side[2] {
                                r.max.x = (start.max.x + d.x).max(start.min.x + m).min(vw);
                            }
                            if side[3] {
                                r.max.y = (start.max.y + d.y).max(start.min.y + m).min(vh);
                            }
                            self.crop_of(r, &from_view)
                        }
                        CropDrag::Move { start, from } => {
                            // マウスのずれを元画像の px のずれにし、大きさは変えずに位置だけずらす（画像からはみ出さない）
                            let (o, e) = (from_view(0.0, 0.0), from_view(p.x - from.x, p.y - from.y));
                            let shift = |v: u32, d: f32, room: u32| (v as f32 + d).round().clamp(0.0, room as f32) as u32;
                            let x = shift(start.x, e.0 - o.0, self.src.w - start.w);
                            let y = shift(start.y, e.1 - o.1, self.src.h - start.h);
                            Some(Crop { x, y, ..start })
                        }
                    };
                }
                if resp.drag_stopped() {
                    self.drag = None;
                }
                // カーソルの形で、どこをつかむと何が動くかを示す
                if let Some(s) = self.drag.map(CropDrag::hit).or(hover) {
                    ui.ctx().set_cursor_icon(s.cursor(self.drag.is_some()));
                }
            }
            Tool::Key => {
                if resp.hover_pos().is_some_and(|p| rect.contains(p)) {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                if resp.clicked()
                    && let Some(p) = resp.interact_pointer_pos()
                    && rect.contains(p)
                {
                    let v = to_vpx(p);
                    let (x, y) = from_view(v.x, v.y);
                    self.toggle_key(x.clamp(0.0, w - 1.0) as u32, y.clamp(0.0, h - 1.0) as u32);
                }
            }
        }
        // 切り抜く範囲の外側を暗くし、範囲を枠で示す
        let inner = to_screen(frame);
        if self.edit.crop.is_some() {
            let dim = Color32::from_black_alpha(150);
            for r in [
                Rect::from_min_max(rect.min, pos2(rect.max.x, inner.min.y)),
                Rect::from_min_max(pos2(rect.min.x, inner.max.y), rect.max),
                Rect::from_min_max(pos2(rect.min.x, inner.min.y), pos2(inner.min.x, inner.max.y)),
                Rect::from_min_max(pos2(inner.max.x, inner.min.y), pos2(rect.max.x, inner.max.y)),
            ] {
                painter.rect_filled(r, 0.0, dim);
            }
        }
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::GRAY), StrokeKind::Outside);
        let gold = Color32::from_rgb(255, 200, 0);
        if self.tool == Tool::Crop {
            // 切り抜きの道具では、切り抜きなしでも画像全体の枠とつまみを出す（端をつまんで縮められる）
            painter.rect_stroke(inner, 0.0, Stroke::new(1.5, gold), StrokeKind::Middle);
            let (x0, x1, y0, y1, cx, cy) = (inner.min.x, inner.max.x, inner.min.y, inner.max.y, inner.center().x, inner.center().y);
            for c in [(x0, y0), (cx, y0), (x1, y0), (x1, cy), (x1, y1), (cx, y1), (x0, y1), (x0, cy)] {
                let r = Rect::from_center_size(pos2(c.0, c.1), vec2(HANDLE, HANDLE));
                painter.rect_filled(r, 1.0, Color32::WHITE);
                painter.rect_stroke(r, 1.0, Stroke::new(1.0, Color32::from_gray(60)), StrokeKind::Inside);
            }
        } else if self.edit.crop.is_some() {
            painter.rect_stroke(inner, 0.0, Stroke::new(1.5, gold), StrokeKind::Outside);
        }
    }

    /// 表示の位置 p（表示の px）が切り抜き枠 r のどこに当たるか
    fn crop_hit(&self, r: Rect, p: Pos2, k: f32) -> Hit {
        let tol = GRAB / k;
        let near_y = p.y > r.min.y - tol && p.y < r.max.y + tol;
        let near_x = p.x > r.min.x - tol && p.x < r.max.x + tol;
        let (dl, dr, dt, db) = ((p.x - r.min.x).abs(), (p.x - r.max.x).abs(), (p.y - r.min.y).abs(), (p.y - r.max.y).abs());
        // 枠が小さくて両方の辺に近いときは、近い方の辺だけ動かす
        let l = near_y && dl <= tol && dl <= dr;
        let rt = near_y && dr <= tol && !l;
        let t = near_x && dt <= tol && dt <= db;
        let b = near_x && db <= tol && !t;
        if l || t || rt || b {
            Hit::Edges([l, t, rt, b])
        } else if r.contains(p) && self.edit.crop.is_some() {
            Hit::Inside
        } else {
            Hit::Outside
        }
    }

    /// 表示の px の枠 → 元画像の切り抜き範囲（画像全体なら切り抜きなし）
    fn crop_of(&self, r: Rect, from_view: &impl Fn(f32, f32) -> (f32, f32)) -> Option<Crop> {
        let (sw, sh) = (self.src.w as f32, self.src.h as f32);
        let (x0, y0) = from_view(r.min.x, r.min.y);
        let (x1, y1) = from_view(r.max.x, r.max.y);
        let (xa, xb) = (x0.min(x1).round().max(0.0), x0.max(x1).round().min(sw));
        let (ya, yb) = (y0.min(y1).round().max(0.0), y0.max(y1).round().min(sh));
        if xb - xa < 1.0 || yb - ya < 1.0 {
            return None;
        }
        let c = Crop { x: xa as u32, y: ya as u32, w: (xb - xa) as u32, h: (yb - ya) as u32 };
        (!c.is_whole(self.src.w, self.src.h)).then_some(c)
    }
}

/// 切り抜き枠に対するマウスの位置
#[derive(Clone, Copy)]
enum Hit {
    /// 辺・角の上（左・上・右・下のどれに当たるか）
    Edges([bool; 4]),
    /// 枠の中（枠ごと動かす）
    Inside,
    /// 枠の外（新しく囲む）
    Outside,
}

impl Hit {
    fn cursor(self, dragging: bool) -> egui::CursorIcon {
        use egui::CursorIcon as C;
        match self {
            Hit::Edges([true, true, _, _] | [_, _, true, true]) => C::ResizeNwSe,
            Hit::Edges([true, _, _, true] | [_, true, true, _]) => C::ResizeNeSw,
            Hit::Edges([true, _, _, _] | [_, _, true, _]) => C::ResizeHorizontal,
            Hit::Edges(_) => C::ResizeVertical,
            Hit::Inside if dragging => C::Grabbing,
            Hit::Inside => C::Grab,
            Hit::Outside => C::Crosshair,
        }
    }
}

/// 透明部分が分かるよう、市松模様を敷く（マスごとに図形を作ると数千個になるので、1つのメッシュにまとめる）
fn checker(painter: &egui::Painter, rect: Rect) {
    let mut mesh = epaint::Mesh::default();
    mesh.add_colored_rect(rect, Color32::from_gray(255));
    let (nx, ny) = ((rect.width() / CHECKER).ceil() as i32, (rect.height() / CHECKER).ceil() as i32);
    for y in 0..ny {
        for x in (y % 2..nx).step_by(2) {
            let min = pos2(rect.min.x + x as f32 * CHECKER, rect.min.y + y as f32 * CHECKER);
            mesh.add_colored_rect(Rect::from_min_size(min, vec2(CHECKER, CHECKER)).intersect(rect), Color32::from_gray(204));
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}
