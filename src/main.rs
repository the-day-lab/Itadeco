//! Itadeco（スノーボード／スキー板ステッカー配置シミュレーター）の起動処理
//!   通常起動：Itadeco.exe [プロジェクト.itdc（旧 .bsd も可） | 板画像 [ステッカー画像...]]
//!   性能計測：Itadeco.exe --bench プロジェクト.itdc 結果.txt [--size 幅x高さ]

#![windows_subsystem = "windows"]

mod bench;
mod gui;

use std::path::PathBuf;
use std::sync::Arc;

/// Windows の日本語 UI フォント（Yu Gothic UI → Meiryo UI → MS UI Gothic の順に探す）。
/// Hayanami から流用：名前が一致しない書体へは代えない（同じファイルの Yu Gothic は行間が広く、
/// ボタンの文字が上に寄って見えるため）
fn load_japanese_font() -> Option<egui::FontData> {
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    let candidates =
        [("YuGothM.ttc", "Yu Gothic UI"), ("YuGothR.ttc", "Yu Gothic UI Semilight"), ("meiryo.ttc", "Meiryo UI"), ("msgothic.ttc", "MS UI Gothic")];
    for (file, family) in candidates {
        let Ok(bytes) = std::fs::read(dir.join(file)) else {
            continue;
        };
        let count = ttf_parser::fonts_in_collection(&bytes).unwrap_or(1);
        let index = (0..count).find(|&i| {
            ttf_parser::Face::parse(&bytes, i)
                .is_ok_and(|f| f.names().into_iter().any(|n| n.name_id == ttf_parser::name_id::FAMILY && n.to_string().is_some_and(|s| s == family)))
        });
        let Some(index) = index else {
            continue;
        };
        let mut fd = egui::FontData::from_owned(bytes);
        fd.index = index;
        return Some(fd);
    }
    None
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(fd) = load_japanese_font() {
        fonts.font_data.insert("jp".to_string(), Arc::new(fd));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(fam).or_default().insert(0, "jp".to_string());
        }
    }
    ctx.set_fonts(fonts);
}

/// Windows の標準画面に近い見た目（灰色の台紙・白地のボタン・9pt 相当の文字）。Hayanami から流用
fn setup_style(ctx: &egui::Context) {
    use egui::{Color32, FontId, Stroke, TextStyle};
    ctx.set_theme(egui::Theme::Light);
    ctx.style_mut_of(egui::Theme::Light, |style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(10.0)),
            (TextStyle::Body, FontId::proportional(12.0)),
            (TextStyle::Button, FontId::proportional(12.0)),
            (TextStyle::Heading, FontId::proportional(16.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.spacing.interact_size.y = 20.0;
        let face = Color32::from_gray(0xF0);
        style.visuals.panel_fill = face;
        style.visuals.window_fill = face;
        let w = &mut style.visuals.widgets;
        let text = Color32::from_gray(0x1A);
        w.noninteractive.fg_stroke.color = text;
        w.inactive.fg_stroke.color = text;
        w.inactive.bg_fill = Color32::WHITE;
        w.inactive.weak_bg_fill = Color32::from_gray(0xFD);
        w.inactive.bg_stroke = Stroke::new(1.0, Color32::from_gray(0xAD));
        w.hovered.fg_stroke.color = Color32::BLACK;
        w.hovered.bg_fill = Color32::from_rgb(0xE5, 0xF1, 0xFB);
        w.hovered.weak_bg_fill = Color32::from_rgb(0xE5, 0xF1, 0xFB);
        w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x00, 0x78, 0xD7));
        w.active.fg_stroke.color = Color32::BLACK;
        w.active.bg_fill = Color32::from_rgb(0xCC, 0xE4, 0xF7);
        w.active.weak_bg_fill = Color32::from_rgb(0xCC, 0xE4, 0xF7);
        w.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x00, 0x54, 0x99));
        w.open.weak_bg_fill = Color32::from_rgb(0xCC, 0xE4, 0xF7);
        w.open.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x00, 0x54, 0x99));
        style.visuals.selection.bg_fill = Color32::from_rgb(0xCC, 0xE8, 0xFF);
        style.visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0x00, 0x54, 0x99));
    });
    // Ctrl+＋／－／0 は画面全体の拡大ではなく、キャンバスのズームに使う
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    if args.get(1).map(String::as_str) == Some("--bench") {
        std::process::exit(match bench::run(&args) {
            Ok(()) => 0,
            Err(e) => {
                gui::msgbox::error_no_parent(&format!("性能計測を実行できませんでした。\n\n{e}"));
                1
            }
        });
    }
    gui::recovery::install_panic_hook();

    // 描画は DX12 に固定する（Vulkan が中途半端に入った環境（Windows Sandbox など）では
    // wgpu が Vulkan を選んで起動直後に落ちるため。GPU がなくても DX12 は WARP で動く：NFR-11）
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: まだ他のスレッドを作っていない起動直後に設定する
        unsafe { std::env::set_var("WGPU_BACKEND", "dx12") };
    }
    // 画面への出力は DirectComposition を使う（既定の方式はサイズ変更中に古い画面が引き伸ばされるため）
    if std::env::var_os("WGPU_DX12_PRESENTATION_SYSTEM").is_none() {
        // SAFETY: 上と同じ（他のスレッドを作る前）
        unsafe { std::env::set_var("WGPU_DX12_PRESENTATION_SYSTEM", "Visual") };
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(gui::app::APP_NAME)
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([800.0, 520.0])
        .with_drag_and_drop(true);
    // 題名バー・タスクバーのアイコン（指定しないと egui の既定アイコンになる）
    viewport = gui::icon::with_app_icon(viewport);
    // 初期サイズは作業領域の 90% に収め、中央に置く（タスクバーに隠れないように。C版と同じ）
    if let Some(([x, y], [w, h])) = gui::win32::work_area() {
        const FRAME_H: f32 = 32.0; // 題名バーと枠の高さ（位置・大きさは枠を含めて考える）
        let (ww, wh) = (1280f32.min(w * 0.9), 800f32.min(h * 0.9 - FRAME_H));
        viewport = viewport.with_inner_size([ww, wh]).with_position([x + (w - ww) / 2.0, y + (h - wh - FRAME_H) / 2.0]);
    }
    // 描画の先行は 1 コマまで（サイズ変更中のガクつき防止。egui issue #903）
    let wgpu_options = eframe::WgpuConfiguration { surface: eframe::SurfaceConfig::LOW_LATENCY, ..Default::default() };
    let options = eframe::NativeOptions { viewport, wgpu_options, ..Default::default() };
    let files: Vec<PathBuf> = args.iter().skip(1).map(PathBuf::from).collect();
    eframe::run_native(
        gui::app::APP_NAME,
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
            setup_style(&cc.egui_ctx);
            Ok(Box::new(gui::app::App::new(files)))
        }),
    )
}
