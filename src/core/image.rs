//! 画像の読込（EXIF の向きを反映）・代替画像（×印）・PNG 書き出し

use super::raster::{self, Img};
use image::{DynamicImage, ImageDecoder, ImageReader};
use rayon::prelude::*;
use std::path::Path;
use std::sync::Arc;

/// 開くファイル選択で使う拡張子（5.7 対応画像形式）
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

/// 画像ファイルを読み込む（ファイルはすぐ閉じるので、読込後にロックしない）
pub fn load(path: &Path) -> Result<Arc<Img>, String> {
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let reader = ImageReader::open(path).map_err(|e| fail(&e))?.with_guessed_format().map_err(|e| fail(&e))?;
    let mut decoder = reader.into_decoder().map_err(|e| fail(&e))?;
    // 撮影時の向き（EXIF Orientation）を画素へ反映する
    let orientation = decoder.orientation().map_err(|e| fail(&e))?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| fail(&e))?;
    img.apply_orientation(orientation);
    let rgba = img.into_rgba8(); // 元が RGBA8 ならコピーせずに引き取る
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err(fail(&"画像の大きさが 0 です"));
    }
    Ok(Arc::new(Img::new(w, h, raster::premultiply_rgba(rgba.as_raw()))))
}

/// 画像が見つからないときの代替画像（半透明の灰色に赤い×印と枠）を作る（FR-51）
pub fn placeholder(w: u32, h: u32) -> Arc<Img> {
    let (fw, fh) = (w as f32, h as f32);
    // 線の太さは画像サイズに比例させる
    let width = (w.min(h) as f32 / 40.0).max(2.0);
    let half = width / 2.0;
    // 半透明の地（クリックで選択できるよう、不透明度は当たり判定のしきい値より大きくする）
    const GROUND: u32 = 0x8060_6060; // 0x80C0C0C0 の乗算済み
    const RED: u32 = 0xFFD0_2020;
    let len = (fw * fw + fh * fh).sqrt();
    let mut px = vec![GROUND; w as usize * h as usize];
    px.par_chunks_mut(w as usize).enumerate().for_each(|(y, row)| {
        let py = y as f32 + 0.5;
        for (x, p) in row.iter_mut().enumerate() {
            let pxf = x as f32 + 0.5;
            let border = pxf < width || py < width || pxf > fw - width || py > fh - width;
            // 対角線 (0,0)-(w,h) と (w,0)-(0,h) までの距離
            let d1 = (fh * pxf - fw * py).abs() / len;
            let d2 = (fh * pxf + fw * py - fw * fh).abs() / len;
            if border || d1 <= half || d2 <= half {
                *p = RED;
            }
        }
    });
    Arc::new(Img::new(w, h, px))
}

/// 乗算済み BGRA の画素を PNG（透明部分あり）で保存する（FR-52）
pub fn save_png(px: &[u32], w: u32, h: u32, path: &Path) -> Result<(), String> {
    let rgba = raster::unpremultiply_to_rgba(px);
    image::save_buffer_with_format(path, &rgba, w, h, image::ExtendedColorType::Rgba8, image::ImageFormat::Png).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_has_red_cross_and_gray_ground() {
        let img = placeholder(200, 100);
        let lv = &img.levels[0];
        assert_eq!(lv.px[0], 0xFFD0_2020); // 枠
        assert_eq!(lv.px[50 * 200 + 100], 0xFFD0_2020); // 中央は対角線の交点
        assert_eq!(lv.px[20 * 200 + 100], 0x8060_6060); // 線の無い所は半透明の地
    }

    #[test]
    fn png_roundtrip() {
        let dir = std::env::temp_dir().join("itadeco_test_png");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rt.png");
        let px = vec![0xFF10_2030, 0x8040_2010, 0, 0xFFFF_FFFF];
        save_png(&px, 2, 2, &path).unwrap();
        let img = load(&path).unwrap();
        assert_eq!((img.w, img.h), (2, 2));
        assert_eq!(img.levels[0].px[0], 0xFF10_2030);
        assert_eq!(img.levels[0].px[2], 0);
    }
}
