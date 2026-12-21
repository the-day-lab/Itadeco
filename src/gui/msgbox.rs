//! メッセージ・確認
//!
//! - お知らせ（OK だけ）：窓の中に egui のモーダルで出す。順番待ちの列に積み、毎フレーム先頭の1つを描く。
//!   呼んだ場所で止まらないので、描画の途中でも安全に出せる（標準のメッセージボックスを描画の途中で
//!   出すと、描き直し待ちが溜まり続けてボックスが表示されないまま止まることがあるため）。
//! - 確認（はい・いいえ等）：Windows 標準のメッセージボックス（rfd 経由で MessageBoxW）。
//!   答えが出るまで止まるので、C版と同じく確認の後の処理をそのまま続けて書ける。
//!   利用者の操作（クリック・キー・閉じる）を受けたフレームでだけ使う。

use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::collections::VecDeque;

use super::app::APP_NAME;
use egui::{Color32, Key, Stroke, pos2, vec2};

/// OK・キャンセルボタンの最小の大きさ（お知らせとダイアログで揃える）
pub const BUTTON_SIZE: egui::Vec2 = vec2(72.0, 22.0);

/// はい・いいえ・キャンセルの答え
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Yes,
    No,
    Cancel,
}

fn dialog(parent: Option<&eframe::Frame>, level: MessageLevel, text: &str, buttons: MessageButtons) -> MessageDialogResult {
    let mut d = MessageDialog::new().set_level(level).set_title(APP_NAME).set_description(text).set_buttons(buttons);
    if let Some(p) = parent {
        d = d.set_parent(p);
    }
    d.show()
}

/// 親画面の無いところ（性能計測・異常終了時）から出すエラー表示
pub fn error_no_parent(text: &str) {
    dialog(None, MessageLevel::Error, text, MessageButtons::Ok);
}

pub fn yes_no(parent: &eframe::Frame, text: &str) -> bool {
    dialog(Some(parent), MessageLevel::Info, text, MessageButtons::YesNo) == MessageDialogResult::Yes
}

pub fn yes_no_cancel(parent: &eframe::Frame, text: &str) -> Answer {
    match dialog(Some(parent), MessageLevel::Warning, text, MessageButtons::YesNoCancel) {
        MessageDialogResult::Yes => Answer::Yes,
        MessageDialogResult::No => Answer::No,
        _ => Answer::Cancel,
    }
}

/// お知らせの種類（MessageBox の MB_ICON* と同じ意味）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    Info,
    Warning,
    Error,
}

struct Notice {
    level: Level,
    title: String,
    text: String,
    /// 出したばかり（このフレームのキーは、出すきっかけになった操作のものなので使わない）
    fresh: bool,
}

/// お知らせの順番待ちの列
#[derive(Default)]
pub struct Notices(VecDeque<Notice>);

impl Notices {
    fn push(&mut self, level: Level, title: &str, text: &str) {
        self.0.push_back(Notice { level, title: title.to_string(), text: text.to_string(), fresh: true });
    }

    pub fn info(&mut self, text: &str) {
        self.push(Level::Info, APP_NAME, text);
    }

    /// 題名を指定した情報表示（バージョン情報）
    pub fn info_titled(&mut self, title: &str, text: &str) {
        self.push(Level::Info, title, text);
    }

    pub fn warn(&mut self, text: &str) {
        self.push(Level::Warning, APP_NAME, text);
    }

    pub fn error(&mut self, text: &str) {
        self.push(Level::Error, APP_NAME, text);
    }

    /// 表示中のお知らせがある（この間は他の操作を受け付けない）
    pub fn is_open(&self) -> bool {
        !self.0.is_empty()
    }

    /// 先頭のお知らせを描く。OK・Enter・Esc で閉じる
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(n) = self.0.front_mut() else { return };
        let fresh = std::mem::take(&mut n.fresh);
        let mut close = false;
        egui::Modal::new(egui::Id::unique("notice")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.label(egui::RichText::new(&n.title).strong());
            ui.add_space(10.0);
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
                paint_icon(ui.painter(), r, n.level);
                ui.add_space(8.0);
                ui.label(&n.text);
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= ui.add(egui::Button::new("OK").min_size(BUTTON_SIZE)).clicked();
                });
            });
        });
        if !fresh {
            close |= ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter) || i.consume_key(egui::Modifiers::NONE, Key::Escape));
        }
        if close {
            self.0.pop_front();
        }
    }
}

/// アイコン（情報＝青い丸に i、警告＝黄色い三角に !、エラー＝赤い丸に ×）
fn paint_icon(p: &egui::Painter, r: egui::Rect, level: Level) {
    let c = r.center();
    let font = egui::FontId::proportional(20.0);
    match level {
        Level::Info => {
            p.circle_filled(c, 14.0, Color32::from_rgb(0x1E, 0x6F, 0xD9));
            p.text(c, egui::Align2::CENTER_CENTER, "i", font, Color32::WHITE);
        }
        Level::Warning => {
            let pts = vec![pos2(c.x, c.y - 14.0), pos2(c.x + 15.0, c.y + 12.0), pos2(c.x - 15.0, c.y + 12.0)];
            p.add(egui::Shape::convex_polygon(pts, Color32::from_rgb(0xFF, 0xC8, 0x3D), Stroke::new(1.0, Color32::from_rgb(0xB0, 0x80, 0x00))));
            p.text(pos2(c.x, c.y + 2.0), egui::Align2::CENTER_CENTER, "!", font, Color32::BLACK);
        }
        Level::Error => {
            p.circle_filled(c, 14.0, Color32::from_rgb(0xD3, 0x2F, 0x2F));
            p.text(c, egui::Align2::CENTER_CENTER, "×", font, Color32::WHITE);
        }
    }
}
