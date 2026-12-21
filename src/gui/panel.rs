//! 右側パネル：レイヤー一覧（上が手前。目・鍵アイコン、ドラッグで並べ替え）とプロパティ欄

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, TextEdit, pos2, vec2};
use itadeco::core::layer::{LayerItem, Project, file_name};
use itadeco::core::project::leading_number;

pub const PANEL_W: f32 = 250.0;
const ROW_H: f32 = 26.0;
const ICON_W: f32 = 24.0;
const FIELD_STEP: f32 = 26.0;

/// プロパティ欄の項目
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    X,
    Y,
    W,
    H,
    Scale,
    Angle,
    Layer,
}

const FIELDS: [Field; 7] = [Field::X, Field::Y, Field::W, Field::H, Field::Scale, Field::Angle, Field::Layer];

impl Field {
    fn name(self) -> &'static str {
        match self {
            Field::X => "X",
            Field::Y => "Y",
            Field::W => "幅",
            Field::H => "高さ",
            Field::Scale => "倍率",
            Field::Angle => "回転",
            Field::Layer => "レイヤー",
        }
    }
}

#[derive(Default)]
pub struct Panel {
    text: [String; FIELDS.len()],
    /// 利用者が書き換えて未確定
    dirty: [bool; FIELDS.len()],
    last_sel: Option<usize>,
    /// 一覧でつかんでいる行／放すと移る行（行は上から数える。0 = 最前面のステッカー）
    drag_row: Option<usize>,
    drop_row: Option<usize>,
    /// 選択行が見えるようにスクロールした時点の (選択, 件数)
    scrolled: Option<(Option<usize>, usize)>,
}

/// 幅・高さの単位換算：実寸設定済みなら cm、未設定なら板の px
fn unit_of(prj: &Project) -> f32 {
    prj.cm_per_px().unwrap_or(1.0)
}

/// 一覧の行 → ステッカー位置（上が手前）。板の行は None
fn index_of_row(prj: &Project, row: usize) -> Option<usize> {
    prj.stickers.len().checked_sub(row + 1)
}

/// 入力欄の値を数値として読む（C版の wcstod と同じく、先頭の数値部分だけを使う）
pub fn parse_num(s: &str) -> Option<f32> {
    leading_number(s).map(|v| v as f32).filter(|v| v.is_finite())
}

impl Panel {
    fn shown_value(prj: &Project, it: &LayerItem, f: Field) -> String {
        let unit = unit_of(prj);
        let layer = prj.selected.map_or(0, |i| i + 1);
        match f {
            Field::X => format!("{:.0}", it.cx),
            Field::Y => format!("{:.0}", it.cy),
            Field::W => format!("{:.1}", it.scaled_size(unit).0),
            Field::H => format!("{:.1}", it.scaled_size(unit).1),
            Field::Scale => format!("{:.1}", it.scale * 100.0),
            Field::Angle => format!("{:.1}", it.angle),
            Field::Layer => layer.to_string(),
        }
    }

    /// 入力欄の値を、欄に表示しているステッカー（last_sel）へ反映する（書き換えられていなければ何もしない）
    fn apply(&mut self, prj: &mut Project, k: usize) {
        if !std::mem::take(&mut self.dirty[k]) {
            return;
        }
        let Some(sel) = self.last_sel.filter(|&i| i < prj.stickers.len()) else { return };
        let f = FIELDS[k];
        let Some(v) = parse_num(&self.text[k]) else { return };
        if f != Field::Layer && !prj.is_editable(Some(sel)) {
            return;
        }
        let unit = unit_of(prj);
        let it = &prj.stickers[sel];
        let (cx, cy, iw, ih) = (it.cx, it.cy, it.img_w() as f32, it.img_h() as f32);
        match f {
            Field::X => prj.move_sticker(sel, v, cy),
            Field::Y => prj.move_sticker(sel, cx, v),
            Field::W if v > 0.0 => prj.scale_sticker(sel, v / unit / iw),
            Field::H if v > 0.0 => prj.scale_sticker(sel, v / unit / ih),
            Field::Scale if v > 0.0 => prj.scale_sticker(sel, v / 100.0),
            Field::Angle => prj.rotate_sticker(sel, v),
            Field::Layer => {
                // 範囲外は両端に丸められる
                let to = if v <= 1.0 { 0 } else { v as isize - 1 };
                self.last_sel = Some(prj.move_to(sel, to));
            }
            _ => {}
        }
    }

    /// 入力途中の値をすべて反映する（メニュー操作・保存確認の前）
    pub fn commit_pending(&mut self, prj: &mut Project) {
        for k in 0..FIELDS.len() {
            self.apply(prj, k);
        }
    }

    /// 一覧の行をつかんで並べ替え中（この間はショートカットを受け付けない。行番号がずれるため）
    pub fn is_dragging(&self) -> bool {
        self.drag_row.is_some()
    }

    /// 一覧とプロパティ欄を描く。一覧の応答（右クリックのメニューを付ける）を返す
    pub fn show(&mut self, ui: &mut egui::Ui, prj: &mut Project) -> Option<egui::Response> {
        ui.add_space(8.0);
        ui.label("レイヤー一覧（上が手前）");
        let props_h = 22.0 + FIELD_STEP * FIELDS.len() as f32 + 16.0;
        let list_h = (ui.available_height() - props_h - 8.0).max(ROW_H * 3.0);
        let frame = egui::Frame::new().fill(Color32::WHITE).stroke(Stroke::new(1.0, Color32::from_gray(0x82)));
        let resp = frame
            .show(ui, |ui| {
                ui.set_min_size(vec2(ui.available_width(), list_h));
                ui.set_max_height(list_h);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.list(ui, prj)).inner
            })
            .inner;
        ui.add_space(8.0);
        ui.label("プロパティ（Enter で確定）");
        self.fields(ui, prj);
        resp
    }

    // ---- 一覧 ----
    fn list(&mut self, ui: &mut egui::Ui, prj: &mut Project) -> Option<egui::Response> {
        if prj.board.is_none() {
            return None;
        }
        let rows = prj.stickers.len() + 1;
        let width = ui.available_width();
        // 行どうしの間隔を 0 にする（間隔があると、押した位置 ÷ 行の高さ で求める行がずれる）
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut rects = Vec::with_capacity(rows);
        for _ in 0..rows {
            let (r, _) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::hover());
            rects.push(r);
        }
        // 選択行が見えるようにする（選択か件数が変わったときだけ）
        let key = (prj.selected, prj.stickers.len());
        if self.scrolled != Some(key) {
            self.scrolled = Some(key);
            if let Some(sel) = prj.selected {
                ui.scroll_to_rect(rects[prj.stickers.len() - 1 - sel], None);
            }
        }
        let area = Rect::from_min_max(rects[0].min, rects[rows - 1].max);
        let resp = ui.interact(ui.clip_rect().intersect(area.expand2(vec2(0.0, 1000.0))), ui.scope_id().with("list"), Sense::click_and_drag());
        let row_at = |y: f32| ((y - area.min.y) / ROW_H).floor();

        // 右ボタンを押した行を選ぶ（右クリックのメニューの対象。板の行・空き部分は選択解除）
        if let Some(p) = resp.interact_pointer_pos().filter(|_| ui.input(|i| i.pointer.secondary_pressed()) && resp.is_pointer_button_down_on()) {
            let row = row_at(p.y);
            prj.select((row >= 0.0).then(|| index_of_row(prj, row as usize)).flatten());
        }
        // 押した時点で選択・切り替えを行う（C版と同じ。ドラッグはそのまま並べ替えになる）
        let (pressed, released) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
        if let Some(p) = resp.interact_pointer_pos().filter(|_| pressed && resp.is_pointer_button_down_on()) {
            let row = row_at(p.y);
            let x = p.x - area.min.x;
            match (row >= 0.0).then(|| index_of_row(prj, row as usize)).flatten() {
                None => prj.select(None), // 板の行・空き部分は選択解除
                Some(idx) if x < ICON_W => prj.toggle_visible(idx),
                Some(idx) if x < ICON_W * 2.0 => prj.toggle_locked(idx),
                Some(idx) => {
                    prj.select(Some(idx));
                    self.drag_row = Some(row as usize);
                }
            }
        }
        if let (Some(drag), true) = (self.drag_row, resp.dragged())
            && let Some(p) = resp.interact_pointer_pos()
        {
            // 板より下へは移せない（FR-02）
            let row = row_at(p.y).clamp(0.0, rows.saturating_sub(2) as f32) as usize;
            if self.drop_row.is_some() || row != drag {
                self.drop_row = Some(row);
            }
            // 上下にはみ出したら一覧をスクロールする
            let clip = ui.clip_rect();
            if p.y < clip.min.y || p.y > clip.max.y {
                ui.scroll_to_rect(Rect::from_min_size(pos2(area.min.x, area.min.y + row as f32 * ROW_H), vec2(1.0, ROW_H)), None);
            }
        }
        if released {
            if let (Some(from), Some(to)) = (self.drag_row, self.drop_row)
                && from != to
                && let (Some(f), Some(t)) = (index_of_row(prj, from), index_of_row(prj, to))
            {
                prj.move_to(f, t as isize);
            }
            self.drag_row = None;
            self.drop_row = None;
        }

        let painter = ui.painter();
        let visuals = ui.visuals().clone();
        for (row, rc) in rects.iter().enumerate() {
            if !ui.is_rect_visible(*rc) {
                continue;
            }
            let idx = index_of_row(prj, row);
            let it = idx.map_or_else(|| prj.board.as_ref().unwrap_or_else(|| unreachable!()), |i| &prj.stickers[i]);
            let sel = idx.is_some() && idx == prj.selected;
            let fg = if sel {
                Color32::WHITE
            } else if it.visible {
                Color32::BLACK
            } else {
                Color32::from_gray(0x6D)
            };
            if sel {
                painter.rect_filled(*rc, 0.0, Color32::from_rgb(0x00, 0x78, 0xD7));
            }
            let cy = rc.center().y;
            if idx.is_some() {
                draw_eye(painter, pos2(rc.min.x + ICON_W / 2.0, cy), it.visible, fg);
            }
            draw_lock(painter, pos2(rc.min.x + ICON_W * 1.5, cy), it.locked, fg);
            let label = format!("L{}  {}{}", idx.map_or(0, |i| i + 1), file_name(&it.path), if it.missing { "（画像なし）" } else { "" });
            let text_rect = Rect::from_min_max(pos2(rc.min.x + ICON_W * 2.0 + 4.0, rc.min.y), rc.max);
            let galley = painter.layout(label, egui::FontId::proportional(12.0), fg, f32::INFINITY);
            painter.with_clip_rect(text_rect.intersect(painter.clip_rect())).galley(pos2(text_rect.min.x, cy - galley.size().y / 2.0), galley, fg);
            // 並べ替え先を線で示す
            if let (Some(drop), Some(drag)) = (self.drop_row, self.drag_row)
                && drop == row
                && drop != drag
            {
                let y = if drop < drag { rc.min.y } else { rc.max.y - 3.0 };
                painter.rect_filled(Rect::from_min_size(pos2(rc.min.x, y), vec2(rc.width(), 3.0)), 0.0, visuals.hyperlink_color);
            }
        }
        Some(resp)
    }

    // ---- プロパティ欄 ----
    fn fields(&mut self, ui: &mut egui::Ui, prj: &mut Project) {
        if prj.selected != self.last_sel {
            // 入力途中の値は、それまで選んでいたステッカーに反映してから切り替える（フォーカス移動で確定）
            self.commit_pending(prj);
            self.last_sel = prj.selected;
        }
        let editable = prj.is_editable(prj.selected);
        let unit_cm = prj.cm_per_px().is_some();
        for (k, &f) in FIELDS.iter().enumerate() {
            // 入力途中の値は上書きしない
            if !self.dirty[k] {
                self.text[k] = prj.selected_item().map_or_else(String::new, |it| Self::shown_value(prj, it, f));
            }
            let enable = prj.selected.is_some() && (editable || f == Field::Layer);
            let unit = match f {
                Field::W | Field::H => {
                    if unit_cm {
                        "cm"
                    } else {
                        "px"
                    }
                }
                Field::Scale => "%",
                Field::Angle => "°",
                _ => "",
            };
            ui.horizontal(|ui| {
                ui.set_height(FIELD_STEP - 4.0);
                let (lr, _) = ui.allocate_exact_size(vec2(64.0, 20.0), Sense::hover());
                ui.painter().text(
                    pos2(lr.min.x, lr.center().y),
                    egui::Align2::LEFT_CENTER,
                    f.name(),
                    egui::FontId::proportional(12.0),
                    ui.visuals().text_color(),
                );
                let w = ui.available_width() - 30.0;
                let edit = TextEdit::singleline(&mut self.text[k]).desired_width(w).align(egui::Align2::RIGHT_CENTER);
                let r = ui.add_enabled(enable, edit);
                if r.changed() {
                    self.dirty[k] = true;
                }
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.dirty[k] = false; // Esc は入力を取り消して元の値に戻す
                    } else {
                        self.apply(prj, k); // Enter・フォーカス移動で確定
                    }
                }
                ui.label(unit);
            });
        }
    }
}

/// 目のアイコン（非表示なら斜線）
fn draw_eye(p: &egui::Painter, c: egui::Pos2, open: bool, color: Color32) {
    let s = Stroke::new(1.0, color);
    let pts: Vec<egui::Pos2> = (0..=24)
        .map(|i| {
            let t = i as f32 / 24.0 * std::f32::consts::TAU;
            pos2(c.x + 8.0 * t.cos(), c.y + 5.0 * t.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, s));
    if open {
        p.circle_filled(c + vec2(0.5, 0.5), 2.5, color);
    } else {
        p.line_segment([pos2(c.x - 8.0, c.y + 6.0), pos2(c.x + 8.0, c.y - 6.0)], s);
    }
}

/// 鍵のアイコン（ロック中は塗りつぶし、解除中は枠だけで掛け金が開く）
fn draw_lock(p: &egui::Painter, c: egui::Pos2, locked: bool, color: Color32) {
    let s = Stroke::new(1.0, color);
    let open = if locked { 0.0 } else { 3.0 };
    p.add(egui::Shape::line(vec![pos2(c.x - 3.0, c.y), pos2(c.x - 3.0, c.y - 6.0 - open), pos2(c.x + 3.0, c.y - 6.0 - open), pos2(c.x + 3.0, c.y - open)], s));
    let body = Rect::from_min_max(pos2(c.x - 5.0, c.y - 1.0), pos2(c.x + 6.0, c.y + 7.0));
    if locked {
        p.rect_filled(body, 0.0, color);
    }
    p.rect_stroke(body, 0.0, s, StrokeKind::Inside);
}
