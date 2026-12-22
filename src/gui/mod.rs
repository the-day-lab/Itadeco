//! 画面（egui）。core の Project・View・Renderer を使って C版と同じ操作を提供する

pub mod app;
mod canvas;
mod dialogs;
pub mod icon;
mod image_edit;
pub mod msgbox;
mod panel;
pub mod recovery;
pub mod win32;

use rayon::prelude::*;

/// 乗算済み BGRA（0xAARRGGBB）の画素 w×h をテクスチャにする（あれば中身を差し替える）。
/// 画素の変換は全コアで分担する（NFR-01）
fn upload_bgra(ctx: &egui::Context, tex: &mut Option<egui::TextureHandle>, name: &str, px: &[u32], size: [usize; 2], opt: egui::TextureOptions) {
    let pixels = px.par_iter().map(|&c| egui::Color32::from_rgba_premultiplied((c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8)).collect();
    let image = egui::ColorImage::new(size, pixels);
    match tex {
        Some(t) => t.set(image, opt),
        None => *tex = Some(ctx.load_texture(name, image, opt)),
    }
}
