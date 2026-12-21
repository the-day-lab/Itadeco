//! ダイアログ（板を回転・板の実寸・サイズを cm で指定・レイヤー番号・設定）
//!
//! 窓の中に出す egui のモーダル。Enter で OK、Esc でキャンセル。入力の誤りは標準のメッセージボックスで知らせる。

use super::msgbox::{BUTTON_SIZE, Notices};
use super::panel::parse_num;
use egui::text::{CCursor, CCursorRange};
use egui::{Key, TextEdit};
use itadeco::core::layer::{LENGTH_MAX, Project};
use itadeco::core::settings::{self, ROTATE_DEF, ROTATE_RANGE, Settings, ZOOM_DEF, ZOOM_RANGE};
use std::path::Path;

pub enum Kind {
    /// 板を回転（FR-04）：入力中は即時プレビュー、キャンセルで元の角度に戻す
    BoardRot { angle: String, orig: f32, orig_modified: bool },
    /// 板の実寸（FR-07）。then_size はサイズ指定から来たとき（設定できたらサイズ指定へ進む）
    BoardLen { length: String, then_size: bool },
    /// サイズを cm で指定（FR-22）：縦横比固定。片方を入力するともう片方が追従する
    StickerSize { w: String, h: String, by_h: bool },
    /// レイヤー番号の直接指定（FR-33）
    LayerNum { num: String },
    /// 操作の設定
    Settings { zoom: String, rotate: String },
}

pub struct Dialog {
    kind: Kind,
    /// 開いた直後（最初の入力欄にフォーカスし、全選択する）
    first: bool,
}

/// 0.1 単位に丸めて読む（数値でなければ None）
fn read_tenth(s: &str) -> Option<f32> {
    parse_num(s).map(|v| (v * 10.0).round() / 10.0)
}

/// 空欄（空白のみ含む）か
fn is_blank(s: &str) -> bool {
    s.chars().all(|c| c == ' ' || c == '\t' || c == '　')
}

/// 符号なし整数として読む（C版 GetDlgItemInt と同じく数字以外を含めば失敗）
fn read_uint(s: &str) -> Option<i32> {
    let t = s.trim();
    (!t.is_empty() && t.chars().all(|c| c.is_ascii_digit())).then(|| t.parse().ok()).flatten()
}

fn tenth(v: f32) -> String {
    format!("{v:.1}")
}

/// 何が起きたか
pub enum Outcome {
    Open,
    Closed,
    /// 閉じて次のダイアログを開く
    Next(Dialog),
}

impl Dialog {
    fn new(kind: Kind) -> Dialog {
        Dialog { kind, first: true }
    }

    pub fn board_rot(prj: &Project) -> Dialog {
        let orig = prj.board_angle();
        Self::new(Kind::BoardRot { angle: tenth(orig), orig, orig_modified: prj.modified })
    }

    pub fn board_len(prj: &Project, then_size: bool) -> Dialog {
        let length = if prj.board_length_cm > 0.0 { tenth(prj.board_length_cm) } else { String::new() };
        Self::new(Kind::BoardLen { length, then_size })
    }

    pub fn sticker_size(prj: &Project) -> Dialog {
        let (Some(it), Some(cmpp)) = (prj.selected_item(), prj.cm_per_px()) else {
            return Self::new(Kind::StickerSize { w: String::new(), h: String::new(), by_h: false });
        };
        let (w, h) = it.scaled_size(cmpp);
        Self::new(Kind::StickerSize { w: tenth(w), h: tenth(h), by_h: false })
    }

    pub fn layer_num(prj: &Project) -> Dialog {
        Self::new(Kind::LayerNum { num: prj.selected.map_or(1, |i| i + 1).to_string() })
    }

    pub fn settings(s: &Settings) -> Dialog {
        Self::new(Kind::Settings { zoom: s.zoom_percent.to_string(), rotate: s.rotate_step.to_string() })
    }

    fn title(&self) -> &'static str {
        match self.kind {
            Kind::BoardRot { .. } => "板を回転",
            Kind::BoardLen { .. } => "板の実寸を設定",
            Kind::StickerSize { .. } => "サイズを cm で指定",
            Kind::LayerNum { .. } => "レイヤー番号を指定",
            Kind::Settings { .. } => "設定",
        }
    }

    /// 入力欄を1つ置く。開いた直後の最初の欄はフォーカスして全選択する
    fn field(ui: &mut egui::Ui, text: &mut String, width: f32, focus: &mut bool) -> egui::Response {
        let r = ui.add(TextEdit::singleline(text).desired_width(width));
        if std::mem::take(focus) {
            r.request_focus();
            if let Some(mut st) = TextEdit::load_state(ui.ctx(), r.id) {
                let n = text.chars().count();
                st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(n))));
                st.store(ui.ctx(), r.id);
            }
        }
        r
    }

    /// 毎フレーム描く。OK で値を反映して閉じる
    /// active が false の間（上にお知らせが出ている）は描くだけで操作を受け付けない
    pub fn show(&mut self, ctx: &egui::Context, active: bool, notices: &mut Notices, prj: &mut Project, s: &mut Settings, ini: Option<&Path>) -> Outcome {
        let mut ok = false;
        let mut cancel = false;
        let title = self.title();
        let first = &mut self.first;
        egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
            ui.set_min_width(300.0);
            ui.add_enabled_ui(active, |ui| contents(ui, &mut self.kind, title, first, prj, &mut ok, &mut cancel));
        });
        if !active {
            return Outcome::Open;
        }
        let (enter, esc) = ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        ok |= enter;
        cancel |= esc;
        if cancel {
            if let Kind::BoardRot { orig, orig_modified, .. } = self.kind {
                prj.set_board_angle(orig);
                prj.modified = orig_modified;
            }
            return Outcome::Closed;
        }
        if ok {
            return self.apply(notices, prj, s, ini);
        }
        Outcome::Open
    }

    /// OK：値を確かめて反映する。誤りがあれば知らせて開いたままにする
    fn apply(&mut self, notices: &mut Notices, prj: &mut Project, s: &mut Settings, ini: Option<&Path>) -> Outcome {
        match &self.kind {
            Kind::BoardRot { angle, .. } => {
                let Some(a) = read_tenth(angle) else {
                    notices.warn("角度を数値で入力してください。");
                    return Outcome::Open;
                };
                prj.set_board_angle(a);
            }
            Kind::BoardLen { length, then_size } => {
                // 空欄は未設定に戻す
                let len = if is_blank(length) { Some(0.0) } else { read_tenth(length) };
                let Some(len) = len.filter(|&v| (0.0..=LENGTH_MAX).contains(&v)) else {
                    notices.warn(&format!("全長は 0.1〜{LENGTH_MAX:.0} の数値（cm）で入力してください。"));
                    return Outcome::Open;
                };
                prj.set_board_length(len);
                if *then_size && prj.cm_per_px().is_some() {
                    return Outcome::Next(Dialog::sticker_size(prj));
                }
            }
            Kind::StickerSize { w, h, by_h } => {
                // 最後に入力した欄の値から求める（もう一方の欄は 0.1cm に丸めた表示なので使わない）
                let (text, name) = if *by_h { (h, "高さ") } else { (w, "幅") };
                let Some(v) = read_tenth(text).filter(|&v| v > 0.0) else {
                    notices.warn(&format!("{name}を 0.1 以上の数値（cm）で入力してください。"));
                    return Outcome::Open;
                };
                if let (Some(sel), Some(cmpp)) = (prj.selected, prj.cm_per_px()) {
                    // 板座標での長さ ÷ 原寸 ＝ 拡大率（範囲外は Project 側で丸める）
                    let it = &prj.stickers[sel];
                    let px = (if *by_h { it.img_h() } else { it.img_w() }) as f32;
                    prj.scale_sticker(sel, v / cmpp / px);
                }
            }
            Kind::LayerNum { num } => {
                let n = prj.stickers.len();
                let Some(v) = read_uint(num).filter(|&v| v >= 1 && v as usize <= n) else {
                    notices.warn(&format!("1〜{n} の番号を入力してください。"));
                    return Outcome::Open;
                };
                if let Some(sel) = prj.selected {
                    prj.move_to(sel, v as isize - 1);
                }
            }
            Kind::Settings { zoom, rotate } => {
                let in_range = |v: Option<i32>, (lo, hi): (i32, i32)| v.filter(|v| (lo..=hi).contains(v));
                let (Some(z), Some(r)) = (in_range(read_uint(zoom), ZOOM_RANGE), in_range(read_uint(rotate), ROTATE_RANGE)) else {
                    notices.warn("表示されている範囲の整数を入力してください。");
                    return Outcome::Open;
                };
                *s = Settings { zoom_percent: z, rotate_step: r };
                if ini.is_none_or(|p| settings::save(p, *s).is_err()) {
                    notices.warn("設定をファイルに保存できませんでした。今回の起動中だけ反映します。");
                }
            }
        }
        Outcome::Closed
    }
}

/// ダイアログの中身（入力欄とボタン）
fn contents(ui: &mut egui::Ui, kind: &mut Kind, title: &str, first: &mut bool, prj: &mut Project, ok: &mut bool, cancel: &mut bool) {
    ui.heading(title);
    ui.add_space(8.0);
    match kind {
        Kind::BoardRot { angle, .. } => {
            ui.horizontal(|ui| {
                ui.label("角度（度・時計回り）:");
                // 入力に合わせて即時プレビュー
                if Dialog::field(ui, angle, 60.0, first).changed()
                    && let Some(a) = read_tenth(angle)
                {
                    prj.set_board_angle(a);
                }
                ui.label("°");
            });
            ui.horizontal(|ui| {
                for (label, d) in [("左に90°", -90.0), ("右に90°", 90.0)] {
                    if ui.button(label).clicked() {
                        let a = prj.board_angle() + d;
                        prj.set_board_angle(a);
                        *angle = tenth(prj.board_angle());
                    }
                }
            });
        }
        Kind::BoardLen { length, .. } => {
            ui.horizontal(|ui| {
                ui.label("板の全長:");
                Dialog::field(ui, length, 60.0, first);
                ui.label("cm（0.1cm 単位、空欄で未設定）");
            });
            ui.add_space(4.0);
            ui.label(length_info(prj, length));
        }
        Kind::StickerSize { w, h, by_h } => {
            let (iw, ih) = prj.selected_item().map_or((1.0, 1.0), |it| (it.img_w() as f32, it.img_h() as f32));
            ui.horizontal(|ui| {
                ui.label("幅:  ");
                if Dialog::field(ui, w, 60.0, first).changed() {
                    *by_h = false;
                    if let Some(v) = read_tenth(w).filter(|&v| v > 0.0) {
                        *h = tenth(v * ih / iw);
                    }
                }
                ui.label("cm");
            });
            ui.horizontal(|ui| {
                ui.label("高さ:");
                if Dialog::field(ui, h, 60.0, &mut false).changed() {
                    *by_h = true;
                    if let Some(v) = read_tenth(h).filter(|&v| v > 0.0) {
                        *w = tenth(v * iw / ih);
                    }
                }
                ui.label("cm（縦横比は固定）");
            });
        }
        Kind::LayerNum { num } => {
            ui.horizontal(|ui| {
                ui.label("レイヤー番号:");
                Dialog::field(ui, num, 50.0, first);
                ui.label(format!("（1〜{}）", prj.stickers.len()));
            });
        }
        Kind::Settings { zoom, rotate } => {
            egui::Grid::new("settings").show(ui, |ui| {
                ui.label("ホイール1段の拡大率:");
                Dialog::field(ui, zoom, 50.0, first);
                ui.label(format!("%（{}〜{}）", ZOOM_RANGE.0, ZOOM_RANGE.1));
                ui.end_row();
                ui.label("回転の刻み:");
                Dialog::field(ui, rotate, 50.0, &mut false);
                ui.label(format!("度（{}〜{}）", ROTATE_RANGE.0, ROTATE_RANGE.1));
                ui.end_row();
            });
        }
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if let Kind::Settings { zoom, rotate } = kind
            && ui.button("初期値に戻す").clicked()
        {
            *zoom = ZOOM_DEF.to_string();
            *rotate = ROTATE_DEF.to_string();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            *cancel |= ui.add(egui::Button::new("キャンセル").min_size(BUTTON_SIZE)).clicked();
            *ok |= ui.add(egui::Button::new("OK").min_size(BUTTON_SIZE)).clicked();
        });
    });
}

/// 入力中の全長から換算した板幅を表示（メーカー公称値と見比べる検算用）
fn length_info(prj: &Project, text: &str) -> String {
    let Some(b) = &prj.board else { return String::new() };
    let (w, h) = (b.img_w(), b.img_h());
    let (longest, shortest) = (w.max(h), w.min(h));
    match read_tenth(text).filter(|&v| v > 0.0 && v <= LENGTH_MAX && longest > 0) {
        Some(len) => {
            format!("画像 {w}×{h} px → 板幅 約 {:.1} cm\nメーカー公称の板幅と近ければ正しく設定できています。", len * shortest as f32 / longest as f32)
        }
        None => format!("画像 {w}×{h} px\n全長を入力すると、換算した板幅を表示します。"),
    }
}
