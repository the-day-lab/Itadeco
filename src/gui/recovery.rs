//! 異常終了時の作業の保護（NFR-04）
//!
//! 毎フレーム、未保存の変更があれば編集中のプロジェクトを控えておき、panic したら
//! 復旧用の .itdc に保存して場所を知らせる（リリース版は panic=abort だが、終了前にフックが動く）。

use itadeco::core::layer::Project;
use itadeco::core::project;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct Snapshot {
    project: Project,
    /// 保存先のプロジェクトファイル（未保存なら None）
    path: Option<PathBuf>,
}

static LATEST: Mutex<Option<Snapshot>> = Mutex::new(None);

/// 未保存の変更があれば控える（無ければ控えを捨てる）
pub fn update(prj: &Project, path: Option<&Path>) {
    let Ok(mut g) = LATEST.lock() else { return };
    *g = (prj.modified && prj.board.is_some()).then(|| Snapshot { project: prj.clone(), path: path.map(Path::to_path_buf) });
}

/// 復旧ファイルの保存先：プロジェクトと同じフォルダ（未保存なら exe のフォルダ）の「名前_復旧.itdc」
fn recovery_path(s: &Snapshot) -> Option<PathBuf> {
    let base = match &s.path {
        Some(p) => p.clone(),
        None => std::env::current_exe().ok()?.with_file_name("無題"),
    };
    let stem = base.file_stem()?.to_string_lossy().into_owned();
    Some(base.with_file_name(format!("{stem}_復旧.{}", project::EXT)))
}

pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        // 描画中に panic した場合でも控えは読める（try_lock で待たない）
        let saved = LATEST.try_lock().ok().and_then(|g| {
            let s = g.as_ref()?;
            let path = recovery_path(s)?;
            project::save(&s.project, &path).ok().map(|()| path)
        });
        let text = match saved {
            Some(p) => format!("内部エラーが発生したため終了します。\n\n編集中の内容を次のファイルに保存しました。\n{}\n\n{info}", p.display()),
            None => format!("内部エラーが発生したため終了します。\n\n{info}"),
        };
        super::msgbox::error_no_parent(&text);
    }));
}
