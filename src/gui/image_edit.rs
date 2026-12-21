//! 画像の編集ダイアログ（切り抜き・指定色の透明化）。板・ステッカー共通
//!
//! 元画像の全体を表示し、切り抜きはドラッグで範囲を、透明化は消したい色をクリックして指定する。
//! プレビューは縮小段（長辺 PREVIEW_MAX 以下）で作り、OK で原寸に当てる。元の画像ファイルは変更しない。

use super::msgbox::BUTTON_SIZE;
use egui::{Color32, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureOptions, epaint, pos2, vec2};
use itadeco::core::edit::{self, ColorKey, Crop, ImageEdit, TOLERANCE_DEF, TOLERANCE_MAX};
use itadeco::core::layer::{LayerItem, Project};
use itadeco::core::raster::Img;
use rayon::prelude::*;
use std::sync::Arc;

/// プレビューに使う縮小段の長辺の上限（これ以下になる段を使う）
const PREVIEW_MAX: usize = 1024;
/// 市松模様（透明部分の目印）の1マス
const CHECKER: f32 = 6.0;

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
    texture: Option<egui::TextureHandle>,
    /// テクスチャを作った時の透明化の設定（変わったら作り直す）
    texture_keys: Option<Vec<ColorKey>>,
    /// 切り抜きのドラッグを始めた位置（元画像の px）
    drag_from: Option<(u32, u32)>,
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
            texture: None,
            texture_keys: None,
            drag_from: None,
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

    // 透明化だけ当てた縮小段をテクスチャにする（切り抜きは枠で示すので当てない）
    fn update_texture(&mut self, ctx: &egui::Context) {
        if self.texture.is_some() && self.texture_keys.as_ref() == Some(&self.edit.keys) {
            return;
        }
        let lv = &self.src.levels[self.level];
        let scaled = ImageEdit { crop: None, keys: self.edit.keys.clone() }.scaled(self.level);
        let (px, w, h) = edit::apply_px(&lv.px, lv.w as u32, lv.h as u32, &scaled);
        let pixels = px.par_iter().map(|&c| Color32::from_rgba_premultiplied((c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8)).collect();
        let image = egui::ColorImage::new([w as usize, h as usize], pixels);
        match &mut self.texture {
            Some(t) => t.set(image, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("image_edit", image, TextureOptions::LINEAR)),
        }
        self.texture_keys = Some(self.edit.keys.clone());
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
        // どの透明化が消しているかはプレビューの縮小段で調べる（原寸で全部やり直すと重い）
        let lv = &self.src.levels[self.level];
        let (lx, ly) = (x >> self.level, y >> self.level);
        let scaled = ImageEdit { crop: None, keys: self.edit.keys.clone() }.scaled(self.level);
        if let Some(i) = scaled.keys.iter().rposition(|k| edit::key_hits(&lv.px, lv.w as u32, lv.h as u32, k, lx, ly)) {
            self.edit.keys.remove(i);
            return;
        }
        let lv0 = &self.src.levels[0];
        let [r, g, b, a] = edit::unpremultiply(lv0.px[y as usize * lv0.w + x as usize]);
        // もともと透明な所をクリックしたときは何もしない
        if a > 0 {
            self.edit.keys.push(ColorKey { rgb: [r, g, b], seed: (x, y), tolerance: self.tolerance, contiguous: self.contiguous });
        }
    }

    /// 毎フレーム描く。OK で prj へ反映する
    pub fn show(&mut self, ctx: &egui::Context, active: bool, prj: &mut Project) -> Outcome {
        self.update_texture(ctx);
        let (mut ok, mut cancel) = (false, false);
        let screen = ctx.content_rect();
        // プレビュー枠は窓の大きさに合わせる
        let area = vec2((screen.width() * 0.7).clamp(240.0, 900.0), (screen.height() * 0.55).clamp(160.0, 640.0));
        egui::Modal::new(egui::Id::unique("image_edit")).show(ctx, |ui| {
            ui.add_enabled_ui(active, |ui| self.contents(ui, area, &mut ok, &mut cancel));
        });
        // 操作で透明化が変わったら、次のフレームでプレビューを作り直して描く
        // （入力が無いと次のフレームが来ず、古いプレビューのままになるため）
        if self.texture_keys.as_ref() != Some(&self.edit.keys) {
            ctx.request_repaint();
        }
        if !active {
            return Outcome::Open;
        }
        let (enter, esc) = ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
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
            Target::Board => {
                let (w, h) = (self.src.w, self.src.h);
                let cropped = self.edit.rect(w, h) != self.orig.rect(w, h);
                prj.set_board_edit(self.edit.clone());
                cropped
            }
            Target::Sticker(i) => {
                prj.set_sticker_edit(i, self.edit.clone());
                false
            }
        };
        Outcome::Applied { board_cropped }
    }

    fn contents(&mut self, ui: &mut egui::Ui, area: egui::Vec2, ok: &mut bool, cancel: &mut bool) {
        ui.heading(self.title());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.tool, Tool::Crop, "切り抜き");
            ui.radio_value(&mut self.tool, Tool::Key, "色を透明にする");
        });
        ui.label(match self.tool {
            Tool::Crop => "残したい範囲をドラッグで囲んでください。",
            Tool::Key => "消したい所をクリックすると透明になります（何か所でも可）。透明にした所をもう一度クリックすると元に戻ります。",
        });
        ui.add_space(4.0);
        self.preview(ui, area);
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
                        if ui.add(egui::Slider::new(&mut self.tolerance, 0..=TOLERANCE_MAX).suffix(" %")).changed() {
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
    fn preview(&mut self, ui: &mut egui::Ui, area: egui::Vec2) {
        let (w, h) = (self.src.w as f32, self.src.h as f32);
        let q = self.quarter;
        // 向きを変えた後の幅・高さ
        let (vw, vh) = if q % 2 == 1 { (h, w) } else { (w, h) };
        let k = (area.x / vw).min(area.y / vh);
        let (resp, painter) = ui.allocate_painter(vec2(vw * k, vh * k), Sense::click_and_drag());
        let rect = resp.rect;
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
        checker(&painter, rect);
        if let Some(t) = &self.texture {
            // 四隅に、向きに合わせた元画像の位置（UV）を当てて描く
            let mut mesh = epaint::Mesh::with_texture(t.id());
            for c in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()] {
                let (x, y) = from_view((c.x - rect.min.x) / k, (c.y - rect.min.y) / k);
                mesh.vertices.push(epaint::Vertex { pos: c, uv: pos2(x / w, y / h), color: Color32::WHITE });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
        // 画面の位置 → 元画像の px（画像の外は端に寄せる）
        let to_px = |p: Pos2| -> (u32, u32) {
            let (x, y) = from_view((p.x - rect.min.x) / k, (p.y - rect.min.y) / k);
            (x.clamp(0.0, w - 1.0) as u32, y.clamp(0.0, h - 1.0) as u32)
        };
        let to_screen = |x: u32, y: u32| {
            let (u, v) = to_view(x as f32, y as f32);
            pos2(rect.min.x + u * k, rect.min.y + v * k)
        };
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        match self.tool {
            Tool::Crop => {
                if resp.drag_started()
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    self.drag_from = Some(to_px(p));
                }
                if let (Some((x0, y0)), Some(p)) = (self.drag_from, resp.interact_pointer_pos())
                    && resp.dragged()
                {
                    let (x1, y1) = to_px(p);
                    let c = Crop { x: x0.min(x1), y: y0.min(y1), w: x0.abs_diff(x1) + 1, h: y0.abs_diff(y1) + 1 };
                    // 小さすぎる範囲（クリック程度）は切り抜きにしない
                    let tiny = (c.w as f32 * k) < 4.0 || (c.h as f32 * k) < 4.0;
                    self.edit.crop = (!tiny && !c.is_whole(self.src.w, self.src.h)).then_some(c);
                }
                if resp.drag_stopped() {
                    self.drag_from = None;
                }
            }
            Tool::Key => {
                if resp.clicked()
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    let (x, y) = to_px(p);
                    self.toggle_key(x, y);
                }
            }
        }
        // 切り抜く範囲の外側を暗くし、範囲を枠で示す
        if let Some(c) = self.edit.crop.and_then(|c| c.clamp(self.src.w, self.src.h)) {
            let inner = Rect::from_two_pos(to_screen(c.x, c.y), to_screen(c.x + c.w, c.y + c.h));
            let dim = Color32::from_black_alpha(150);
            for r in [
                Rect::from_min_max(rect.min, pos2(rect.max.x, inner.min.y)),
                Rect::from_min_max(pos2(rect.min.x, inner.max.y), rect.max),
                Rect::from_min_max(pos2(rect.min.x, inner.min.y), pos2(inner.min.x, inner.max.y)),
                Rect::from_min_max(pos2(inner.max.x, inner.min.y), pos2(rect.max.x, inner.max.y)),
            ] {
                painter.rect_filled(r, 0.0, dim);
            }
            painter.rect_stroke(inner, 0.0, Stroke::new(1.5, Color32::from_rgb(255, 200, 0)), StrokeKind::Outside);
        }
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::GRAY), StrokeKind::Outside);
    }
}

/// 透明部分が分かるよう、市松模様を敷く
fn checker(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, Color32::from_gray(255));
    let (nx, ny) = ((rect.width() / CHECKER).ceil() as i32, (rect.height() / CHECKER).ceil() as i32);
    for y in 0..ny {
        for x in (y % 2..nx).step_by(2) {
            let min = pos2(rect.min.x + x as f32 * CHECKER, rect.min.y + y as f32 * CHECKER);
            let r = Rect::from_min_size(min, vec2(CHECKER, CHECKER)).intersect(rect);
            painter.rect_filled(r, 0.0, Color32::from_gray(204));
        }
    }
}
