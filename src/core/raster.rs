//! 画素処理：縮小段（ミップマップ）・双三次補間による拡縮と回転・乗算済みアルファの合成
//!
//! 画素は 32bit の乗算済みアルファで、メモリ上は B,G,R,A の順（Windows の DIB と同じ並び）。

use rayon::prelude::*;

/// 1段の画像（縮小段の1つ）
pub struct Level {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// 元画像と、半分ずつ縮小した段。大きく縮小するときに細部がちらつかないようにする
pub struct Img {
    pub w: u32,
    pub h: u32,
    pub levels: Vec<Level>,
}

impl Img {
    /// 原寸の画素（乗算済み BGRA）から縮小段を作る
    pub fn new(w: u32, h: u32, px: Vec<u32>) -> Img {
        assert_eq!(px.len(), w as usize * h as usize, "画素数が寸法と合わない");
        let mut levels = vec![Level { w: w as usize, h: h as usize, px }];
        loop {
            let last = levels.last().expect("段は1つ以上ある");
            if last.w <= 1 && last.h <= 1 {
                break;
            }
            let next = half(last);
            levels.push(next);
        }
        Img { w, h, levels }
    }

    /// 原寸の画素 (x, y) の不透明度（範囲外は 0）
    pub fn alpha_at(&self, x: i64, y: i64) -> u8 {
        let l = &self.levels[0];
        if x < 0 || y < 0 || x as usize >= l.w || y as usize >= l.h {
            return 0;
        }
        (l.px[y as usize * l.w + x as usize] >> 24) as u8
    }
}

impl std::fmt::Debug for Img {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Img({}x{})", self.w, self.h)
    }
}

// 2×2 画素の平均で半分の大きさにする（端の奇数列・行は同じ画素を繰り返す）
pub fn half(src: &Level) -> Level {
    let (w, h) = (src.w.div_ceil(2), src.h.div_ceil(2));
    let mut px = vec![0u32; w * h];
    px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let y0 = (y * 2).min(src.h - 1);
        let y1 = (y * 2 + 1).min(src.h - 1);
        for (x, out) in row.iter_mut().enumerate() {
            let x0 = (x * 2).min(src.w - 1);
            let x1 = (x * 2 + 1).min(src.w - 1);
            let p = [src.px[y0 * src.w + x0], src.px[y0 * src.w + x1], src.px[y1 * src.w + x0], src.px[y1 * src.w + x1]];
            let mut v = 0u32;
            for sh in [0, 8, 16, 24] {
                let s: u32 = p.iter().map(|q| (q >> sh) & 0xFF).sum();
                v |= ((s + 2) / 4) << sh;
            }
            *out = v;
        }
    });
    Level { w, h, px }
}

/// 補間の方式
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    /// 高画質（Catmull-Rom の双三次補間）
    Bicubic,
    /// 簡易描画（ズーム・表示回転の操作中）
    Nearest,
}

/// 描画先（画面の一部を表すバッファ）。画素 (x, y) は画面座標 (ox + x, oy + y) に当たる
pub struct Target<'a> {
    pub px: &'a mut [u32],
    pub w: usize,
    pub h: usize,
    pub ox: i32,
    pub oy: i32,
}

/// 置き方：画面座標 (cx, cy) を中心に angle 度（時計回り）回転し、(kx, ky) 倍する（負なら反転）
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    pub cx: f32,
    pub cy: f32,
    pub angle: f32,
    pub kx: f32,
    pub ky: f32,
}

/// src を dst へ重ねる（乗算済みアルファの「上に重ねる」合成）
#[inline]
pub fn over(dst: u32, src: u32) -> u32 {
    let a = src >> 24;
    if a == 255 {
        return src;
    }
    if a == 0 {
        return dst;
    }
    let inv = 255 - a;
    let rb = (dst & 0x00FF_00FF) * inv;
    let ag = ((dst >> 8) & 0x00FF_00FF) * inv;
    // 2チャンネルずつまとめて 255 で割る（16bit ずつの区画は桁あふれしない）
    let rb = ((rb + 0x0080_0080 + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let ag = (ag + 0x0080_0080 + ((ag >> 8) & 0x00FF_00FF)) & 0xFF00_FF00;
    src + (rb | ag)
}

#[inline]
fn cubic(t: f32) -> f32 {
    let t = t.abs();
    if t < 1.0 {
        (1.5 * t - 2.5) * t * t + 1.0
    } else if t < 2.0 {
        ((-0.5 * t + 2.5) * t - 4.0) * t + 2.0
    } else {
        0.0
    }
}

#[inline]
fn unpack(p: u32) -> [f32; 4] {
    [(p & 0xFF) as f32, ((p >> 8) & 0xFF) as f32, ((p >> 16) & 0xFF) as f32, (p >> 24) as f32]
}

// 双三次補間で1点を取る（lv の画素中心基準の座標）。範囲外の画素は透明として扱う
#[inline]
fn sample_bicubic(lv: &Level, sx: f32, sy: f32) -> u32 {
    let fx = sx.floor();
    let fy = sy.floor();
    let (tx, ty) = (sx - fx, sy - fy);
    let (ix, iy) = (fx as isize, fy as isize);
    let wx = [cubic(tx + 1.0), cubic(tx), cubic(1.0 - tx), cubic(2.0 - tx)];
    let wy = [cubic(ty + 1.0), cubic(ty), cubic(1.0 - ty), cubic(2.0 - ty)];
    let (w, h) = (lv.w as isize, lv.h as isize);
    let inside = ix >= 1 && iy >= 1 && ix + 2 < w && iy + 2 < h;
    let mut acc = [0f32; 4];
    for (j, wyj) in wy.iter().enumerate() {
        let y = iy - 1 + j as isize;
        if !inside && (y < 0 || y >= h) {
            continue;
        }
        let row = &lv.px[(y * w) as usize..];
        let mut r = [0f32; 4];
        for (i, wxi) in wx.iter().enumerate() {
            let x = ix - 1 + i as isize;
            if !inside && (x < 0 || x >= w) {
                continue;
            }
            let p = row[x as usize];
            if p == 0 {
                continue;
            }
            let c = unpack(p);
            for k in 0..4 {
                r[k] += c[k] * wxi;
            }
        }
        for k in 0..4 {
            acc[k] += r[k] * wyj;
        }
    }
    let a = (acc[3] + 0.5).clamp(0.0, 255.0);
    if a < 1.0 {
        return 0;
    }
    // 補間の行き過ぎで色がアルファを超えないよう抑える（乗算済みの前提を守る）
    let b = (acc[0] + 0.5).clamp(0.0, a) as u32;
    let g = (acc[1] + 0.5).clamp(0.0, a) as u32;
    let r = (acc[2] + 0.5).clamp(0.0, a) as u32;
    ((a as u32) << 24) | (r << 16) | (g << 8) | b
}

/// 画像を p の置き方で target へ重ねる（1スレッドで処理。並列にするときは `par_bands` と組み合わせる）
pub fn draw_transformed(t: &mut Target, img: &Img, p: Placement, filter: Filter) {
    let k = p.kx.abs().max(1e-6);
    // 縮小率に合わせて段を選ぶ（選んだ段での倍率が 0.5〜1 になるように）
    let lvl = if k < 1.0 { ((1.0 / k).log2().floor() as usize).min(img.levels.len() - 1) } else { 0 };
    let lv = &img.levels[lvl];
    let f = (1usize << lvl) as f32;
    let (s, c) = p.angle.to_radians().sin_cos();
    let (hw, hh) = (img.w as f32 / 2.0, img.h as f32 / 2.0);

    // 画面上の外接矩形（補間のにじみ分を足す）
    let ex = (hw * p.kx).abs() * c.abs() + (hh * p.ky).abs() * s.abs() + 2.0 * f * k + 1.0;
    let ey = (hw * p.kx).abs() * s.abs() + (hh * p.ky).abs() * c.abs() + 2.0 * f * k + 1.0;
    let x0 = ((p.cx - ex).floor() as i32 - t.ox).max(0);
    let y0 = ((p.cy - ey).floor() as i32 - t.oy).max(0);
    let x1 = ((p.cx + ex).ceil() as i32 - t.ox).min(t.w as i32);
    let y1 = ((p.cy + ey).ceil() as i32 - t.oy).min(t.h as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    // 描画先の画素 (x, y) → 段の画素中心基準の座標 (u, v) は (x, y) の一次式
    //   d = 画面座標の画素中心 − 中心、l = 回転(−angle)·d、u = l / k + 画像の半分
    let du_dx = c / p.kx / f;
    let dv_dx = -s / p.ky / f;
    let du_dy = s / p.kx / f;
    let dv_dy = c / p.ky / f;
    let base_x = t.ox as f32 + 0.5 - p.cx;
    let base_y = t.oy as f32 + 0.5 - p.cy;
    let u00 = (base_x * c + base_y * s) / p.kx / f + hw / f - 0.5;
    let v00 = (-base_x * s + base_y * c) / p.ky / f + hh / f - 0.5;
    let (lw, lh) = (lv.w as f32, lv.h as f32);

    let w = t.w;
    let rows = &mut t.px[y0 as usize * w..y1 as usize * w];
    for (j, row) in rows.chunks_mut(w).enumerate() {
        let y = (y0 as usize + j) as f32;
        let mut u = u00 + du_dy * y + du_dx * x0 as f32;
        let mut v = v00 + dv_dy * y + dv_dx * x0 as f32;
        for d in &mut row[x0 as usize..x1 as usize] {
            match filter {
                Filter::Bicubic => {
                    if u > -2.0 && v > -2.0 && u < lw + 1.0 && v < lh + 1.0 {
                        let s = sample_bicubic(lv, u, v);
                        if s != 0 {
                            *d = over(*d, s);
                        }
                    }
                }
                Filter::Nearest => {
                    let (nx, ny) = ((u + 0.5).floor(), (v + 0.5).floor());
                    if nx >= 0.0 && ny >= 0.0 && nx < lw && ny < lh {
                        *d = over(*d, lv.px[ny as usize * lv.w + nx as usize]);
                    }
                }
            }
            u += du_dx;
            v += dv_dx;
        }
    }
}

/// 作り置きの絵（sw×sh、左上が画面座標 (sx, sy)）を描画先へ重ねる（1スレッドで処理）
pub fn blend(t: &mut Target, src: &[u32], sw: usize, sh: usize, sx: i32, sy: i32) {
    let x0 = (sx - t.ox).max(0);
    let y0 = (sy - t.oy).max(0);
    let x1 = (sx - t.ox + sw as i32).min(t.w as i32);
    let y1 = (sy - t.oy + sh as i32).min(t.h as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (w, ox, oy) = (t.w, t.ox, t.oy);
    let rows = &mut t.px[y0 as usize * w..y1 as usize * w];
    for (j, row) in rows.chunks_mut(w).enumerate() {
        let screen_y = oy + y0 + j as i32;
        let src_row = &src[(screen_y - sy) as usize * sw..][..sw];
        let off = (ox + x0 - sx) as usize;
        for (d, s) in row[x0 as usize..x1 as usize].iter_mut().zip(&src_row[off..]) {
            *d = over(*d, *s);
        }
    }
}

/// 描画先を横帯に分け、帯ごとに f を並列に実行する（小さい描画先や1スレッド時はそのまま実行）。
/// 並列処理の起動は1回だけにする（仮想マシンなどではスレッドの起床に時間がかかるため、細かく起動しない）
pub fn par_bands<F: Fn(&mut Target) + Sync>(t: &mut Target, f: F) {
    let threads = rayon::current_num_threads();
    if threads == 1 || t.w * t.h < 64 * 1024 {
        f(t);
        return;
    }
    let band = t.h.div_ceil(threads * 2).max(8);
    let (w, ox, oy) = (t.w, t.ox, t.oy);
    t.px.par_chunks_mut(band * w).enumerate().for_each(|(i, chunk)| {
        let h = chunk.len() / w;
        f(&mut Target { px: chunk, w, h, ox, oy: oy + (i * band) as i32 });
    });
}

/// RGBA（乗算なし、1画素4バイト）→ 乗算済み BGRA の 32bit 値
pub fn premultiply_rgba(rgba: &[u8]) -> Vec<u32> {
    rgba.par_chunks_exact(4)
        .map(|p| {
            let a = u32::from(p[3]);
            let m = |c: u8| (u32::from(c) * a + 127) / 255;
            (a << 24) | (m(p[0]) << 16) | (m(p[1]) << 8) | m(p[2])
        })
        .collect()
}

/// 乗算済み BGRA の1画素 → 乗算前の (R, G, B, A)。透明な画素は (0, 0, 0, 0)
pub fn unpremultiply_px(p: u32) -> [u8; 4] {
    let a = p >> 24;
    if a == 0 {
        return [0; 4];
    }
    let un = |c: u32| ((c * 255 + a / 2) / a).min(255) as u8;
    [un((p >> 16) & 0xFF), un((p >> 8) & 0xFF), un(p & 0xFF), a as u8]
}

/// 乗算済み BGRA → RGBA（乗算なし）。PNG 書き出し用
pub fn unpremultiply_to_rgba(px: &[u32]) -> Vec<u8> {
    let mut out = vec![0u8; px.len() * 4];
    out.par_chunks_exact_mut(4).zip(px.par_iter()).for_each(|(o, &p)| o.copy_from_slice(&unpremultiply_px(p)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_opaque_and_transparent() {
        assert_eq!(over(0xFF11_2233, 0xFF44_5566), 0xFF44_5566);
        assert_eq!(over(0xFF11_2233, 0), 0xFF11_2233);
        // 半透明の白（乗算済み）を黒の上に重ねると灰色
        let g = over(0xFF00_0000, 0x8080_8080);
        assert_eq!(g >> 24, 0xFF);
        assert!(((g & 0xFF) as i32 - 128).abs() <= 1);
    }

    #[test]
    fn premultiply_roundtrip() {
        let rgba = [200u8, 100, 50, 128, 1, 2, 3, 0, 255, 255, 255, 255];
        let back = unpremultiply_to_rgba(&premultiply_rgba(&rgba));
        for (a, b) in rgba.iter().zip(&back).take(4) {
            assert!((*a as i32 - *b as i32).abs() <= 2);
        }
        assert_eq!(&back[4..8], &[0, 0, 0, 0]);
        assert_eq!(&back[8..12], &[255, 255, 255, 255]);
    }

    #[test]
    fn identity_draw_copies_pixels() {
        // 原寸・回転なし・画素中心に置くと元の画素がそのまま出る
        let px: Vec<u32> = (0..16).map(|i| 0xFF00_0000 | (i * 0x10)).collect();
        let img = Img::new(4, 4, px.clone());
        let mut buf = vec![0u32; 16];
        let mut t = Target { px: &mut buf, w: 4, h: 4, ox: 0, oy: 0 };
        draw_transformed(&mut t, &img, Placement { cx: 2.0, cy: 2.0, angle: 0.0, kx: 1.0, ky: 1.0 }, Filter::Nearest);
        assert_eq!(buf, px);
    }
}
