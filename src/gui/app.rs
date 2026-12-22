//! メインウィンドウ：メニュー・ツールバー・キャンバス・右パネル・ステータスバーと、ファイル操作
//!
//! 画面の作りと文言は C版（main.c・resource.rc）と同じ。メッセージ・ファイル選択は標準ダイアログで、
//! 呼んだ場所で答えが出るまで止まる（C版と同じ流れで書ける）。

use super::canvas::Canvas;
use super::dialogs::{Dialog, Outcome};
use super::image_edit::{self, ImageEditor};
use super::msgbox::{self, Answer, Notices};
use super::panel::{PANEL_W, Panel};
use super::recovery;
use egui::{Button, Key, KeyboardShortcut, Modifiers};
use itadeco::core::history::History;
use itadeco::core::image::EXTENSIONS;
use itadeco::core::layer::{Project, file_name};
use itadeco::core::project;
use itadeco::core::settings::{self, Settings};
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Itadeco";

/// メニュー・ツールバー・ショートカットから実行する操作
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    Export,
    OpenBoard,
    AddSticker,
    Exit,
    Undo,
    Redo,
    Duplicate,
    Delete,
    FlipH,
    FlipV,
    StickerSize,
    EditSticker,
    EditBoard,
    BoardRot,
    BoardLen,
    ZoomIn,
    ZoomOut,
    Fit,
    Actual,
    RotL,
    RotR,
    RotReset,
    Settings,
    Forward,
    Backward,
    Front,
    Back,
    LayerNumber,
    Visible,
    Lock,
    ShowAll,
    About,
}

/// ショートカット（C版のアクセラレータと同じ）。Ctrl+Shift の組を先に調べる
/// （egui は Ctrl だけの指定でも Shift 付きの押下に一致するため）
const SHORTCUTS: &[(Modifiers, Key, Cmd)] = {
    const C: Modifiers = Modifiers::COMMAND;
    const CS: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    &[
        (CS, Key::S, Cmd::SaveAs),
        (CS, Key::H, Cmd::FlipH),
        (CS, Key::V, Cmd::FlipV),
        (CS, Key::L, Cmd::Lock),
        (CS, Key::CloseBracket, Cmd::Front),
        (CS, Key::CloseCurlyBracket, Cmd::Front),
        (CS, Key::OpenBracket, Cmd::Back),
        (CS, Key::OpenCurlyBracket, Cmd::Back),
        (C, Key::N, Cmd::New),
        (C, Key::O, Cmd::Open),
        (C, Key::S, Cmd::Save),
        (C, Key::E, Cmd::Export),
        (C, Key::Num0, Cmd::Fit),
        (C, Key::Num1, Cmd::Actual),
        (C, Key::Plus, Cmd::ZoomIn),
        (C, Key::Equals, Cmd::ZoomIn),
        (C, Key::Semicolon, Cmd::ZoomIn),
        (C, Key::Minus, Cmd::ZoomOut),
        (C, Key::Z, Cmd::Undo),
        (C, Key::Y, Cmd::Redo),
        (C, Key::ArrowLeft, Cmd::RotL),
        (C, Key::ArrowRight, Cmd::RotR),
        (C, Key::R, Cmd::RotReset),
        (C, Key::CloseBracket, Cmd::Forward),
        (C, Key::OpenBracket, Cmd::Backward),
        (C, Key::L, Cmd::LayerNumber),
        (C, Key::D, Cmd::Duplicate),
        (C, Key::H, Cmd::Visible),
        (Modifiers::NONE, Key::Delete, Cmd::Delete),
    ]
};

/// 入力欄の編集中でも効くショートカット（ファイル操作だけ。C版と同じ）
fn works_while_editing(cmd: Cmd) -> bool {
    matches!(cmd, Cmd::New | Cmd::Open | Cmd::Save | Cmd::SaveAs | Cmd::Export)
}

fn shortcut_text(cmd: Cmd) -> &'static str {
    match cmd {
        Cmd::New => "Ctrl+N",
        Cmd::Open => "Ctrl+O",
        Cmd::Save => "Ctrl+S",
        Cmd::SaveAs => "Ctrl+Shift+S",
        Cmd::Export => "Ctrl+E",
        Cmd::Undo => "Ctrl+Z",
        Cmd::Redo => "Ctrl+Y",
        Cmd::Duplicate => "Ctrl+D",
        Cmd::Delete => "Del",
        Cmd::FlipH => "Ctrl+Shift+H",
        Cmd::FlipV => "Ctrl+Shift+V",
        Cmd::ZoomIn => "Ctrl++",
        Cmd::ZoomOut => "Ctrl+-",
        Cmd::Fit => "Ctrl+0",
        Cmd::Actual => "Ctrl+1",
        Cmd::RotL => "Ctrl+←",
        Cmd::RotR => "Ctrl+→",
        Cmd::RotReset => "Ctrl+R",
        Cmd::Forward => "Ctrl+]",
        Cmd::Backward => "Ctrl+[",
        Cmd::Front => "Ctrl+Shift+]",
        Cmd::Back => "Ctrl+Shift+[",
        Cmd::LayerNumber => "Ctrl+L",
        Cmd::Visible => "Ctrl+H",
        Cmd::Lock => "Ctrl+Shift+L",
        _ => "",
    }
}

fn is_project_file(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(project::EXT))
}

pub struct App {
    prj: Project,
    history: History,
    /// 現在のプロジェクトファイル（未保存なら None）
    path: Option<PathBuf>,
    settings: Settings,
    ini: Option<PathBuf>,
    canvas: Canvas,
    panel: Panel,
    dialog: Option<Dialog>,
    /// 画像の編集（切り抜き・透明化）
    editor: Option<ImageEditor>,
    /// 表示中のタイトル（変化時だけ書き換える）
    title: String,
    /// 未保存の確認が済み、閉じてよい
    closing: bool,
    /// 起動時に渡されたファイル（描画先の大きさが決まる最初のフレームで開く）
    startup: Option<Vec<PathBuf>>,
    notices: Notices,
}

impl App {
    pub fn new(files: Vec<PathBuf>) -> App {
        let ini = settings::ini_path();
        let settings = ini.as_deref().map(settings::load).unwrap_or_default();
        let mut app = App {
            prj: Project::default(),
            history: History::default(),
            path: None,
            settings,
            ini,
            canvas: Canvas::default(),
            panel: Panel::default(),
            dialog: None,
            editor: None,
            title: APP_NAME.to_string(),
            closing: false,
            startup: Some(files),
            notices: Notices::default(),
        };
        app.history.reset(&mut app.prj);
        app
    }

    // ---- タイトル・ステータス ----

    /// 名前の元になるファイル：プロジェクト。まだ保存していなければ板の画像
    fn name_source(&self) -> Option<&Path> {
        self.path.as_deref().or(self.prj.board.as_ref().map(|b| b.path.as_path()))
    }

    /// タイトル：プロジェクト名（未保存なら板の名前）。未保存の変更があれば先頭に *（FR-53）
    fn window_title(&self) -> String {
        match self.name_source() {
            Some(p) => format!("{}{} - {APP_NAME}", if self.prj.modified { "*" } else { "" }, file_name(p)),
            None => APP_NAME.to_string(),
        }
    }

    fn status_texts(&self) -> [String; 3] {
        let prj = &self.prj;
        let cmpp = prj.cm_per_px();
        // 選択中はステッカー名とレイヤー番号、未選択時は板名と板の角度（実寸設定済みなら全長も）
        let file = match (prj.selected_item(), &prj.board) {
            (Some(it), _) => format!(
                "選択: {} (L{}){}{}",
                file_name(&it.path),
                prj.selected.unwrap_or_default() + 1,
                if it.visible { "" } else { "［非表示］" },
                if it.locked { "［ロック］" } else { "" }
            ),
            (None, Some(b)) if cmpp.is_some() => {
                format!("板: {}（{:.1}°）  全長 {:.1}cm", file_name(&b.path), b.angle, prj.board_length_cm)
            }
            (None, Some(b)) => format!("板: {}（{:.1}°）", file_name(&b.path), b.angle),
            (None, None) => "板: （未設定）".to_string(),
        };
        // 選択中はステッカーの中心座標・角度・拡大率（実寸設定済みなら cm サイズも：FR-22）、未選択時はカーソル位置
        let pos = match prj.selected_item() {
            Some(it) => {
                let base = format!("X:{} Y:{}  角度:{:.1}°  倍率:{}%", it.cx as i32, it.cy as i32, it.angle, (it.scale * 100.0 + 0.5) as i32);
                match cmpp {
                    Some(k) => {
                        let (w, h) = it.scaled_size(k);
                        format!("{base}  {w:.1}×{h:.1}cm")
                    }
                    None => base,
                }
            }
            None => self.canvas.cursor_board_pos(prj).map_or_else(String::new, |(x, y)| format!("X:{} Y:{}", x as i32, y as i32)),
        };
        // 表示回転中はその角度も表示（保存されない値であることが分かるように）
        let v = &self.canvas.view;
        let zoom_pct = (v.zoom * 100.0 + 0.5) as i32;
        let zoom = if v.view_angle != 0.0 { format!("ズーム {zoom_pct}%  表示回転 {:.0}°", v.view_angle) } else { format!("ズーム {zoom_pct}%") };
        [file, pos, zoom]
    }

    // ---- ファイル操作 ----

    /// 板がなければ案内を出して false
    fn require_board(&mut self) -> bool {
        if self.prj.board.is_some() {
            return true;
        }
        self.notices.info("先に板画像を開いてください。");
        false
    }

    /// FR-01：板画像を読み込む（失敗時はエラー表示し、現在の板を維持：NFR-04）
    fn load_board(&mut self, path: &Path) {
        if self.prj.set_board(path).is_err() {
            self.notices.error(&format!("画像を読み込めませんでした。\n\n{}", path.display()));
            return;
        }
        self.canvas.fit(&self.prj);
    }

    /// ステッカーを順に追加し、読めなかったものをまとめて知らせる
    fn add_stickers(&mut self, paths: &[PathBuf]) {
        let mut fails = Vec::new();
        for (seq, p) in paths.iter().enumerate() {
            if !self.canvas.add_sticker(&mut self.prj, p, seq) {
                fails.push(p.clone());
            }
        }
        // 読込失敗したファイル名を一覧にして知らせる
        if !fails.is_empty() {
            let names: Vec<String> = fails.iter().map(|p| file_name(p)).collect();
            self.notices.error(&format!("次の画像を読み込めませんでした。\n{}", names.join("\n")));
        }
    }

    fn image_dialog(frame: &eframe::Frame, title: &str) -> rfd::FileDialog {
        rfd::FileDialog::new()
            .set_parent(frame)
            .set_title(title)
            .add_filter(format!("画像ファイル ({})", EXTENSIONS.map(|e| format!("*.{e}")).join(";")), &EXTENSIONS)
            .add_filter("すべてのファイル (*.*)", &["*"])
    }

    fn project_dialog(frame: &eframe::Frame, title: &str) -> rfd::FileDialog {
        rfd::FileDialog::new()
            .set_parent(frame)
            .set_title(title)
            .add_filter(format!("プロジェクトファイル (*.{})", project::EXT), &[project::EXT])
            .add_filter("すべてのファイル (*.*)", &["*"])
    }

    /// 既定のファイル名（プロジェクト名→板の名前→「無題」の拡張子を ext に差し替えたもの）
    fn default_name(&self, ext: &str) -> String {
        let stem = self.name_source().and_then(Path::file_stem).map_or_else(|| "無題".to_string(), |s| s.to_string_lossy().into_owned());
        format!("{stem}{ext}")
    }

    /// 保存ダイアログの初期フォルダ（プロジェクト→板のある場所）
    fn default_dir(&self) -> Option<PathBuf> {
        let src = self.name_source()?;
        src.parent().map(Path::to_path_buf)
    }

    /// FR-50：保存（save_as またはプロジェクト未保存なら保存先を尋ねる）。キャンセル・失敗時 false
    fn save_project(&mut self, frame: &eframe::Frame, save_as: bool) -> bool {
        if self.prj.board.is_none() {
            self.notices.info("保存する内容がありません。先に板画像を開いてください。");
            return false;
        }
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let mut d = Self::project_dialog(frame, "プロジェクトを保存").set_file_name(self.default_name(&format!(".{}", project::EXT)));
                if let Some(dir) = self.default_dir() {
                    d = d.set_directory(dir);
                }
                let Some(mut p) = d.save_file() else { return false };
                if p.extension().is_none() {
                    p.set_extension(project::EXT);
                }
                p
            }
        };
        if project::save(&self.prj, &path).is_err() {
            self.notices.error(&format!("保存できませんでした。\n\n{}", path.display()));
            return false;
        }
        self.path = Some(path);
        self.history.mark_saved(&mut self.prj);
        true
    }

    /// FR-53：未保存の変更があれば保存するか尋ねる。続行してよければ true（キャンセル時 false）
    fn confirm_discard(&mut self, frame: &eframe::Frame) -> bool {
        self.flush_edits(); // 入力途中の値も「未保存の変更」に含める
        if !self.prj.modified || self.prj.board.is_none() {
            return true;
        }
        match msgbox::yes_no_cancel(frame, "変更内容が保存されていません。\n保存しますか？") {
            Answer::Yes => self.save_project(frame, false),
            Answer::No => true,
            Answer::Cancel => false,
        }
    }

    /// 新規作成・読込の後：履歴と表示を初期状態にする
    fn reset_after_load(&mut self) {
        self.history.reset(&mut self.prj);
        self.canvas.reset_view();
        self.panel = Panel::default(); // 前のプロジェクトの入力途中の値・つかんでいる行を捨てる
    }

    /// FR-51：プロジェクトを開く（未保存確認は呼び出し側で行う）
    fn open_project_file(&mut self, path: &Path) {
        let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match project::load(&full) {
            Err(e) => {
                self.notices.error(&format!("プロジェクトを開けませんでした。\n\n{}\n\n{e}", full.display()));
            }
            Ok(loaded) => {
                self.prj = loaded.project;
                self.path = Some(full);
                self.reset_after_load();
                if !loaded.missing.is_empty() {
                    let names: Vec<String> = loaded.missing.iter().map(|p| file_name(p)).collect();
                    self.notices.warn(&format!(
                        "次の画像が見つからないため、代わりに×印で表示しています。\n画像を元の場所に戻してから開き直してください。\n\n{}",
                        names.join("\n")
                    ));
                }
            }
        }
    }

    /// FR-52：PNG 書き出し
    fn export_png(&mut self, frame: &eframe::Frame) {
        if !self.require_board() {
            return;
        }
        let mut d = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("PNG 形式で書き出し")
            .add_filter("PNG 画像 (*.png)", &["png"])
            .set_file_name(self.default_name(".png"));
        if let Some(dir) = self.default_dir() {
            d = d.set_directory(dir);
        }
        let Some(mut path) = d.save_file() else { return };
        if path.extension().is_none() {
            path.set_extension("png");
        }
        match project::export_png(&self.prj, &path) {
            Ok(()) => self.notices.info(&format!("PNG 画像を書き出しました。\n\n{}", path.display())),
            Err(_) => self.notices.error(&format!("PNG 画像を書き出せませんでした。\n\n{}", path.display())),
        }
    }

    /// ドロップ・起動引数：.itdc ならプロジェクトとして開く。それ以外は板未設定なら先頭を板として、
    /// 残り（板設定済みなら全部）をステッカーとして追加
    fn open_paths(&mut self, frame: &eframe::Frame, paths: &[PathBuf], confirm: bool) {
        let Some(first) = paths.first() else { return };
        if is_project_file(first) {
            if !confirm || self.confirm_discard(frame) {
                self.open_project_file(first);
            }
            return;
        }
        let mut rest = paths;
        if self.prj.board.is_none() {
            self.load_board(first);
            rest = &paths[1..];
        }
        if self.prj.board.is_some() {
            self.add_stickers(rest);
        }
    }

    // ---- 操作 ----

    fn move_selected_to(&mut self, idx: isize) {
        if let Some(sel) = self.prj.selected {
            self.prj.move_to(sel, idx);
        }
    }

    fn require_selection(&mut self) -> Option<usize> {
        if self.prj.selected.is_none() {
            self.notices.info("ステッカーを選択してください。");
        }
        self.prj.selected
    }

    /// ドラッグ中（キャンバス・一覧とも）。この間は履歴に積まず、行番号が変わる操作も受け付けない
    fn busy(&self) -> bool {
        self.canvas.is_busy() || self.panel.is_dragging()
    }

    /// 入力欄の未確定値を反映し、1手として記録する（元に戻すで消えないように）。ドラッグ中は終わってから積む
    fn flush_edits(&mut self) {
        self.panel.commit_pending(&mut self.prj);
        if !self.busy() {
            self.history.commit(&self.prj);
        }
    }

    fn exec(&mut self, ctx: &egui::Context, frame: &eframe::Frame, cmd: Cmd) {
        self.flush_edits();
        let busy = self.busy();
        let prj = &mut self.prj;
        match cmd {
            Cmd::New => {
                if self.confirm_discard(frame) {
                    self.prj = Project::default();
                    self.path = None;
                    self.reset_after_load();
                }
            }
            Cmd::Open => {
                if self.confirm_discard(frame)
                    && let Some(p) = Self::project_dialog(frame, "プロジェクトを開く").pick_file()
                {
                    self.open_project_file(&p);
                }
            }
            Cmd::Save => {
                self.save_project(frame, false);
            }
            Cmd::SaveAs => {
                self.save_project(frame, true);
            }
            Cmd::Export => self.export_png(frame),
            Cmd::OpenBoard => {
                if let Some(p) = Self::image_dialog(frame, "板画像を開く").pick_file() {
                    self.load_board(&p);
                }
            }
            Cmd::AddSticker => {
                if self.require_board()
                    && let Some(ps) = Self::image_dialog(frame, "ステッカーを追加").pick_files()
                {
                    self.add_stickers(&ps);
                }
            }
            Cmd::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Undo => {
                if !busy {
                    self.history.undo(prj);
                }
            }
            Cmd::Redo => {
                if !busy {
                    self.history.redo(prj);
                }
            }
            Cmd::Duplicate => self.canvas.duplicate_selected(prj),
            Cmd::Delete => self.canvas.delete_selected(prj),
            Cmd::FlipH => self.canvas.flip_selected(prj, true),
            Cmd::FlipV => self.canvas.flip_selected(prj, false),
            Cmd::StickerSize => self.on_sticker_size(frame),
            Cmd::EditSticker => self.on_edit_sticker(),
            Cmd::EditBoard => {
                if self.require_board() {
                    self.open_editor(image_edit::Target::Board);
                }
            }
            Cmd::BoardRot => {
                if self.require_board() {
                    self.dialog = Some(Dialog::board_rot(&self.prj));
                }
            }
            Cmd::BoardLen => {
                if self.require_board() {
                    self.dialog = Some(Dialog::board_len(&self.prj, false));
                }
            }
            Cmd::ZoomIn => self.canvas.zoom_step(prj, 1),
            Cmd::ZoomOut => self.canvas.zoom_step(prj, -1),
            Cmd::Fit => self.canvas.fit(prj),
            Cmd::Actual => self.canvas.actual_size(prj),
            Cmd::RotL => self.canvas.rotate_view(prj, -90.0),
            Cmd::RotR => self.canvas.rotate_view(prj, 90.0),
            Cmd::RotReset => self.canvas.reset_view_rotation(prj),
            Cmd::Settings => self.dialog = Some(Dialog::settings(&self.settings)),
            // 未選択時は何もしない。範囲外は両端に丸められる
            Cmd::Forward => self.move_selected_to(self.prj.selected.map_or(0, |s| s as isize + 1)),
            Cmd::Backward => self.move_selected_to(self.prj.selected.map_or(0, |s| s as isize - 1)),
            Cmd::Front => self.move_selected_to(self.prj.stickers.len() as isize - 1),
            Cmd::Back => self.move_selected_to(0),
            Cmd::LayerNumber => {
                if self.require_selection().is_some() {
                    self.dialog = Some(Dialog::layer_num(&self.prj));
                }
            }
            Cmd::Visible => {
                if let Some(s) = prj.selected {
                    prj.toggle_visible(s);
                }
            }
            Cmd::Lock => {
                if let Some(s) = prj.selected {
                    prj.toggle_locked(s);
                }
            }
            Cmd::ShowAll => {
                if prj.show_all() == 0 {
                    self.notices.info("非表示のステッカーはありません。");
                }
            }
            Cmd::About => self.notices.info_titled("バージョン情報", &format!("{APP_NAME}\n\nスノーボード／スキー板ステッカー配置シミュレーター")),
        }
    }

    /// FR-22：サイズを cm で指定
    fn on_sticker_size(&mut self, frame: &eframe::Frame) {
        let Some(sel) = self.require_selection() else { return };
        if !self.prj.is_editable(Some(sel)) {
            self.notices.info("ロック中または非表示のステッカーはサイズを変更できません。");
            return;
        }
        if self.prj.cm_per_px().is_none() {
            if msgbox::yes_no(frame, "cm で指定するには板の実寸（全長）の設定が必要です。\n今すぐ設定しますか？") {
                self.dialog = Some(Dialog::board_len(&self.prj, true));
            }
            return;
        }
        self.dialog = Some(Dialog::sticker_size(&self.prj));
    }

    /// 選択中のステッカーの画像を編集（切り抜き・透明化）
    fn on_edit_sticker(&mut self) {
        let Some(sel) = self.require_selection() else { return };
        if !self.prj.is_editable(Some(sel)) {
            self.notices.info("ロック中または非表示のステッカーは編集できません。");
            return;
        }
        self.open_editor(image_edit::Target::Sticker(sel));
    }

    /// 選択中のステッカーの画像を編集できるか（表示中・未ロックで、画像ファイルがある）
    fn can_edit_sticker_image(&self) -> bool {
        self.prj.is_editable(self.prj.selected) && self.prj.selected_item().is_some_and(|s| !s.missing)
    }

    /// 板の画像を編集できるか（板があり、画像ファイルがある）
    fn can_edit_board_image(&self) -> bool {
        self.prj.board.as_ref().is_some_and(|b| !b.missing)
    }

    /// ダイアログ（画像の編集を含む）を表示中か
    fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.editor.is_some()
    }

    fn open_editor(&mut self, target: image_edit::Target) {
        match ImageEditor::open(&self.prj, target) {
            Ok(e) => self.editor = Some(e),
            Err(msg) => self.notices.info(msg),
        }
    }

    // ---- 画面 ----

    fn menu_item(&self, ui: &mut egui::Ui, label: &str, cmd: Cmd, enabled: bool, out: &mut Option<Cmd>) {
        let b = Button::new(label).shortcut_text(shortcut_text(cmd));
        if ui.add_enabled(enabled, b).clicked() {
            *out = Some(cmd);
            ui.close();
        }
    }

    fn check_item(&self, ui: &mut egui::Ui, label: &str, cmd: Cmd, enabled: bool, checked: bool, out: &mut Option<Cmd>) {
        let mark = if checked { "✔ " } else { "    " };
        self.menu_item(ui, &format!("{mark}{label}"), cmd, enabled, out);
    }

    fn menu_bar(&self, ui: &mut egui::Ui, out: &mut Option<Cmd>) {
        let prj = &self.prj;
        let sel = prj.selected_item();
        let has_sel = sel.is_some();
        let editable = prj.is_editable(prj.selected);
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("ファイル(F)", |ui| {
                self.menu_item(ui, "新規作成(N)", Cmd::New, true, out);
                self.menu_item(ui, "プロジェクトを開く(O)...", Cmd::Open, true, out);
                self.menu_item(ui, "上書き保存(S)", Cmd::Save, true, out);
                self.menu_item(ui, "名前を付けて保存(A)...", Cmd::SaveAs, true, out);
                ui.separator();
                self.menu_item(ui, "板を開く(B)...", Cmd::OpenBoard, true, out);
                self.menu_item(ui, "ステッカーを追加(T)...", Cmd::AddSticker, true, out);
                ui.separator();
                self.menu_item(ui, "PNG 形式で書き出し(E)...", Cmd::Export, true, out);
                ui.separator();
                self.menu_item(ui, "終了(X)", Cmd::Exit, true, out);
            });
            ui.menu_button("編集(E)", |ui| {
                self.menu_item(ui, "元に戻す(U)", Cmd::Undo, self.history.can_undo(), out);
                self.menu_item(ui, "やり直し(Y)", Cmd::Redo, self.history.can_redo(), out);
                ui.separator();
                self.menu_item(ui, "複製(C)", Cmd::Duplicate, has_sel, out);
                self.menu_item(ui, "削除(D)", Cmd::Delete, editable, out);
                ui.separator();
                self.check_item(ui, "左右反転(H)", Cmd::FlipH, editable, sel.is_some_and(|s| s.flip_h), out);
                self.check_item(ui, "上下反転(V)", Cmd::FlipV, editable, sel.is_some_and(|s| s.flip_v), out);
                ui.separator();
                self.menu_item(ui, "サイズを cm で指定(Z)...", Cmd::StickerSize, editable, out);
                self.menu_item(ui, "ステッカーの画像を編集(G)...", Cmd::EditSticker, self.can_edit_sticker_image(), out);
                ui.separator();
                self.menu_item(ui, "板を回転(R)...", Cmd::BoardRot, true, out);
                self.menu_item(ui, "板の実寸を設定(L)...", Cmd::BoardLen, true, out);
                self.menu_item(ui, "板の画像を編集(I)...", Cmd::EditBoard, self.can_edit_board_image(), out);
            });
            ui.menu_button("表示(V)", |ui| {
                self.menu_item(ui, "拡大(I)", Cmd::ZoomIn, true, out);
                self.menu_item(ui, "縮小(O)", Cmd::ZoomOut, true, out);
                ui.separator();
                self.menu_item(ui, "全体表示(F)", Cmd::Fit, true, out);
                self.menu_item(ui, "等倍表示(A)", Cmd::Actual, true, out);
                ui.separator();
                self.menu_item(ui, "表示を左に90°回転(L)", Cmd::RotL, true, out);
                self.menu_item(ui, "表示を右に90°回転(R)", Cmd::RotR, true, out);
                self.menu_item(ui, "表示回転をリセット(T)", Cmd::RotReset, true, out);
                ui.separator();
                self.menu_item(ui, "設定(S)...", Cmd::Settings, true, out);
            });
            ui.menu_button("レイヤー(L)", |ui| {
                self.menu_item(ui, "1つ前面へ(F)", Cmd::Forward, true, out);
                self.menu_item(ui, "1つ背面へ(B)", Cmd::Backward, true, out);
                ui.separator();
                self.menu_item(ui, "最前面へ(T)", Cmd::Front, true, out);
                self.menu_item(ui, "最背面へ(M)", Cmd::Back, true, out);
                ui.separator();
                self.menu_item(ui, "レイヤー番号を指定(N)...", Cmd::LayerNumber, true, out);
                ui.separator();
                self.check_item(ui, "表示する(S)", Cmd::Visible, has_sel, sel.is_some_and(|s| s.visible), out);
                self.check_item(ui, "ロックする(K)", Cmd::Lock, has_sel, sel.is_some_and(|s| s.locked), out);
                self.menu_item(ui, "すべてのステッカーを表示(A)", Cmd::ShowAll, true, out);
            });
            ui.menu_button("ヘルプ(H)", |ui| {
                self.menu_item(ui, "バージョン情報(A)", Cmd::About, true, out);
            });
        });
    }

    /// 右クリックのメニュー（キャンバス・レイヤー一覧共通）。押した所のステッカーを選んだ状態で出る。
    /// ステッカーを選んでいればステッカーの操作、そうでなければ板と全体の操作
    fn context_menu(&self, ui: &mut egui::Ui, out: &mut Option<Cmd>) {
        let prj = &self.prj;
        if prj.board.is_none() {
            self.menu_item(ui, "板を開く(B)...", Cmd::OpenBoard, true, out);
            return;
        }
        match prj.selected_item() {
            Some(it) => {
                let editable = it.is_editable();
                self.menu_item(ui, "画像を編集(G)...", Cmd::EditSticker, self.can_edit_sticker_image(), out);
                self.menu_item(ui, "サイズを cm で指定(Z)...", Cmd::StickerSize, editable, out);
                ui.separator();
                self.menu_item(ui, "複製(C)", Cmd::Duplicate, true, out);
                self.menu_item(ui, "削除(D)", Cmd::Delete, editable, out);
                ui.separator();
                self.check_item(ui, "左右反転(H)", Cmd::FlipH, editable, it.flip_h, out);
                self.check_item(ui, "上下反転(V)", Cmd::FlipV, editable, it.flip_v, out);
                ui.separator();
                self.menu_item(ui, "1つ前面へ(F)", Cmd::Forward, true, out);
                self.menu_item(ui, "1つ背面へ(B)", Cmd::Backward, true, out);
                self.menu_item(ui, "最前面へ(T)", Cmd::Front, true, out);
                self.menu_item(ui, "最背面へ(M)", Cmd::Back, true, out);
                self.menu_item(ui, "レイヤー番号を指定(N)...", Cmd::LayerNumber, true, out);
                ui.separator();
                self.check_item(ui, "表示する(S)", Cmd::Visible, true, it.visible, out);
                self.check_item(ui, "ロックする(K)", Cmd::Lock, true, it.locked, out);
            }
            None => {
                self.menu_item(ui, "ステッカーを追加(T)...", Cmd::AddSticker, true, out);
                ui.separator();
                self.menu_item(ui, "板の画像を編集(I)...", Cmd::EditBoard, self.can_edit_board_image(), out);
                self.menu_item(ui, "板を回転(R)...", Cmd::BoardRot, true, out);
                self.menu_item(ui, "板の実寸を設定(L)...", Cmd::BoardLen, true, out);
                ui.separator();
                self.menu_item(ui, "全体表示(F)", Cmd::Fit, true, out);
                self.menu_item(ui, "等倍表示(A)", Cmd::Actual, true, out);
                self.menu_item(ui, "表示回転をリセット(V)", Cmd::RotReset, self.canvas.view.view_angle != 0.0, out);
                ui.separator();
                self.menu_item(ui, "すべてのステッカーを表示(S)", Cmd::ShowAll, prj.stickers.iter().any(|s| !s.visible), out);
            }
        }
    }

    fn toolbar(&self, ui: &mut egui::Ui, out: &mut Option<Cmd>) {
        let has_sel = self.prj.selected.is_some();
        let items: [Option<(&str, Cmd, bool)>; 15] = [
            Some(("板を開く", Cmd::OpenBoard, true)),
            Some(("ステッカー追加", Cmd::AddSticker, true)),
            Some(("保存", Cmd::Save, true)),
            None,
            Some(("元に戻す", Cmd::Undo, self.history.can_undo())),
            Some(("やり直し", Cmd::Redo, self.history.can_redo())),
            None,
            Some(("↑前面", Cmd::Forward, has_sel)),
            Some(("↓背面", Cmd::Backward, has_sel)),
            Some(("最前面", Cmd::Front, has_sel)),
            Some(("最背面", Cmd::Back, has_sel)),
            None,
            Some(("画像を編集", Cmd::EditSticker, self.can_edit_sticker_image())),
            None,
            Some(("全体表示", Cmd::Fit, true)),
        ];
        ui.horizontal(|ui| {
            for it in items {
                match it {
                    Some((label, cmd, enabled)) => {
                        if ui.add_enabled(enabled, Button::new(label).frame_when_inactive(false)).clicked() {
                            *out = Some(cmd);
                        }
                    }
                    None => {
                        ui.separator();
                    }
                }
            }
        });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let [file, pos, zoom] = self.status_texts();
        let w = ui.available_width();
        // 位置欄は cm サイズ表示（FR-22）が入る幅を確保（C版と同じ区切り）
        let part1 = (w - 640.0).max(100.0);
        let part2 = (w - 220.0).max(part1 + 1.0) - part1;
        ui.horizontal(|ui| {
            for (text, width) in [(file, part1), (pos, part2), (zoom, (w - part1 - part2).max(1.0))] {
                ui.allocate_ui(egui::vec2(width, 20.0), |ui| {
                    ui.set_min_width(width - 8.0);
                    ui.add(egui::Label::new(text).truncate());
                });
                ui.separator();
            }
        });
    }

    /// ショートカットを調べる（入力欄の編集中はファイル操作だけ）
    fn shortcut(&self, ctx: &egui::Context) -> Option<Cmd> {
        let editing = ctx.text_edit_focused();
        ctx.input_mut(|i| {
            SHORTCUTS
                .iter()
                .find(|&&(m, k, cmd)| (!editing || works_while_editing(cmd)) && i.consume_shortcut(&KeyboardShortcut::new(m, k)))
                .map(|&(_, _, c)| c)
        })
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let frame: &eframe::Frame = frame;

        // FR-53：閉じる前に未保存の確認（キャンセルなら閉じない）
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.modal_open() && !self.notices.is_open() && self.confirm_discard(frame) {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        let mut cmd = None;
        // ダイアログ・お知らせの表示中は、ほかの操作を受け付けない
        let dialog_open = self.modal_open() || self.notices.is_open();
        // メニューを開いている間のキー（Esc 等）はメニューのもの。キャンバスには渡さない
        let menu_open = ctx.any_popup_open();
        if !dialog_open && !self.panel.is_dragging() {
            cmd = self.shortcut(&ctx);
        }
        egui::Panel::top("menu").show(ui, |ui| {
            ui.add_enabled_ui(!dialog_open, |ui| self.menu_bar(ui, &mut cmd));
        });
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_enabled_ui(!dialog_open, |ui| self.toolbar(ui, &mut cmd));
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        let list = egui::Panel::right("panel")
            .resizable(false)
            .exact_size(PANEL_W)
            .show(ui, |ui| ui.add_enabled_ui(!dialog_open, |ui| self.panel.show(ui, &mut self.prj)).inner)
            .inner;
        let keys = !dialog_open && !menu_open && !ctx.text_edit_focused();
        let canvas = egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.canvas.show(ui, &mut self.prj, &self.settings, keys)).inner;
        // 右クリックのメニュー（ダイアログ表示中・ドラッグ中は出さない）
        if !dialog_open && !self.busy() {
            for resp in std::iter::once(canvas).chain(list) {
                resp.context_menu(|ui| self.context_menu(ui, &mut cmd));
            }
        }

        // 起動時に渡されたファイル（描画先の大きさが決まってから開く）
        if let Some(files) = self.startup.take() {
            self.open_paths(frame, &files, false);
        }
        // ドロップされたファイル
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && !dialog_open {
            self.open_paths(frame, &dropped, true);
        }
        if let Some(c) = cmd {
            self.exec(&ctx, frame, c);
        }
        if let Some(d) = &mut self.dialog {
            let active = !self.notices.is_open();
            match d.show(&ctx, active, &mut self.notices, &mut self.prj, &mut self.settings, self.ini.as_deref()) {
                Outcome::Open => {}
                Outcome::Closed => self.dialog = None,
                Outcome::Next(n) => self.dialog = Some(n),
            }
        }

        if let Some(e) = &mut self.editor {
            let active = !self.notices.is_open();
            match e.show(&ctx, active, &mut self.prj) {
                image_edit::Outcome::Open => {}
                image_edit::Outcome::Closed => self.editor = None,
                image_edit::Outcome::Applied { board_cropped } => {
                    self.editor = None;
                    if board_cropped {
                        self.canvas.fit(&self.prj);
                        if self.prj.cm_per_px().is_some() {
                            self.notices.info("板を切り抜いたため、cm 換算は切り抜き後の画像の長辺を全長として計算します。\n必要なら「板の実寸を設定」で全長を確かめてください。");
                        }
                    }
                }
            }
        }

        self.notices.show(&ctx);

        // 操作が一区切りついたら履歴に積む（ドラッグ中・ダイアログ表示中は積まない）
        if !self.busy() && !self.modal_open() {
            self.history.commit(&self.prj);
        }
        recovery::update(&self.prj, self.path.as_deref());
        let title = self.window_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}
