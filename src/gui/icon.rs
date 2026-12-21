//! exe に埋め込んだアイコン（リソース ID 101）をウィンドウのアイコンにする
//! （指定しないと egui の既定アイコンになるため。Hayanami と同じ方式）

use std::sync::Arc;

/// 窓の設定にアプリのアイコンを付ける（読めなければそのまま）
pub fn with_app_icon(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    match load(48) {
        Some(icon) => builder.with_icon(Arc::new(icon)),
        None => builder,
    }
}

/// リソースのアイコンを size×size の RGBA にする
fn load(size: i32) -> Option<egui::IconData> {
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
    };
    // SAFETY: Win32 のアイコン・ビットマップ操作。取得したハンドルは最後にすべて解放する
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let h = LoadImageW(hinst, 101 as *const u16, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        if h.is_null() {
            return None;
        }
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(h, &mut info) == 0 {
            DestroyIcon(h);
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // 上から下へ
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut px = vec![0u8; (size * size * 4) as usize];
        let dc = GetDC(std::ptr::null_mut());
        let lines =
            GetDIBits(dc, info.hbmColor, 0, size as u32, px.as_mut_ptr().cast(), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(std::ptr::null_mut(), dc);
        DeleteObject(info.hbmColor);
        DeleteObject(info.hbmMask);
        DestroyIcon(h);
        if lines == 0 {
            return None;
        }
        // BGRA → RGBA
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        Some(egui::IconData { rgba: px, width: size as u32, height: size as u32 })
    }
}
