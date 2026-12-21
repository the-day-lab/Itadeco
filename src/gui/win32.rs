//! unsafe を含む Win32 呼び出しはこのモジュールだけに置く（NFR-09）

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, SPI_GETWORKAREA, SystemParametersInfoW};

/// 操作できないことを警告音で知らせる（ロック中のステッカーを削除しようとした等。C版と同じ音）
pub fn beep_warning() {
    // SAFETY: MessageBeep は値渡しの引数1つだけを取り、メモリを読み書きしない
    unsafe {
        MessageBeep(MB_ICONWARNING);
    }
}

/// 作業領域（タスクバーを除いた画面）の左上と大きさ。単位は 96DPI 換算の論理座標
pub fn work_area() -> Option<([f32; 2], [f32; 2])> {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: SPI_GETWORKAREA は pvParam に RECT を1つ書き込む。rc は有効な RECT で、呼び出しの間生きている
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut rc).cast(), 0) } != 0;
    // SAFETY: GetDpiForSystem は引数を取らず、値を返すだけ
    let k = 96.0 / unsafe { GetDpiForSystem() }.max(1) as f32;
    ok.then(|| {
        let pos = [rc.left as f32 * k, rc.top as f32 * k];
        let size = [(rc.right - rc.left) as f32 * k, (rc.bottom - rc.top) as f32 * k];
        (pos, size)
    })
}
