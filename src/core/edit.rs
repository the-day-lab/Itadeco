//! 画像の加工（切り抜き・指定色の透明化）
//!
//! 元の画像ファイルは書き換えず、加工の設定値だけを持つ。表示・書き出しには
//! 元画像へ設定値を当てた画像を使う（設定を外せば元に戻る。元に戻す／やり直しも効く）。
//! 座標はすべて元画像（EXIF の向きを反映したもの）の原寸 px。

use super::raster::Img;
use std::collections::VecDeque;
use std::sync::Arc;

/// 透明化の許容範囲の上限（%）
pub const TOLERANCE_MAX: u8 = 100;
/// 透明化の許容範囲の初期値（%）
pub const TOLERANCE_DEF: u8 = 15;

/// 切り抜く範囲（元画像の px。左上と幅・高さ）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Crop {
    /// 画像 w×h に収まるよう丸める。幅か高さが 0 になれば None
    pub fn clamp(self, w: u32, h: u32) -> Option<Crop> {
        let x = self.x.min(w);
        let y = self.y.min(h);
        let cw = self.w.min(w - x);
        let ch = self.h.min(h - y);
        (cw > 0 && ch > 0).then_some(Crop { x, y, w: cw, h: ch })
    }

    /// 画像全体と同じ範囲か（切り抜いていないのと同じ）
    pub fn is_whole(&self, w: u32, h: u32) -> bool {
        self.x == 0 && self.y == 0 && self.w == w && self.h == h
    }
}

/// 指定色の透明化（1回のクリック分。何か所でも重ねられる）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorKey {
    /// 透明にする色（R, G, B）
    pub rgb: [u8; 3],
    /// 色を選んだ位置（「つながった部分だけ」の起点）
    pub seed: (u32, u32),
    /// 許容範囲 0〜100（%）。大きいほど近い色まで消える
    pub tolerance: u8,
    /// true：起点とつながった部分だけ消す／false：画像全体から同じ色を消す
    pub contiguous: bool,
}

/// 1枚の画像に対する加工の設定（切り抜きなし・透明化なしなら加工なし）
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ImageEdit {
    pub crop: Option<Crop>,
    /// 透明にする所（クリックした順に当てる）
    pub keys: Vec<ColorKey>,
}

impl ImageEdit {
    pub fn is_empty(&self) -> bool {
        self.crop.is_none() && self.keys.is_empty()
    }

    /// 元画像 w×h のうち、加工後に残る範囲（切り抜きなしなら全体）
    pub fn rect(&self, w: u32, h: u32) -> Crop {
        self.crop.and_then(|c| c.clamp(w, h)).unwrap_or(Crop { x: 0, y: 0, w, h })
    }

    /// 縮小段 level（1/2^level の大きさ）用に座標を縮めた設定（編集画面のプレビュー用）
    pub fn scaled(&self, level: usize) -> ImageEdit {
        let d = |v: u32| v >> level;
        let up = |v: u32| v.div_ceil(1 << level).max(1);
        ImageEdit {
            crop: self.crop.map(|c| Crop { x: d(c.x), y: d(c.y), w: up(c.w), h: up(c.h) }),
            keys: self.keys.iter().map(|k| ColorKey { seed: (d(k.seed.0), d(k.seed.1)), ..*k }).collect(),
        }
    }
}

/// 乗算済み BGRA の画素を、乗算前の (R, G, B, A) にする
pub fn unpremultiply(p: u32) -> [u8; 4] {
    let a = (p >> 24) as u8;
    if a == 0 {
        return [0, 0, 0, 0];
    }
    let un = |c: u32| ((c & 0xFF) * 255 / u32::from(a)).min(255) as u8;
    [un(p >> 16), un(p >> 8), un(p), a]
}

/// 消す色との差（0〜255。各チャンネルの差の最大）。
/// 透明な画素は差 255（もう消えているので触らない。「つながった部分」もここで止まり、
/// 透明な背景を伝って別の所まで消えることがない）
fn distance(p: u32, rgb: [u8; 3]) -> u8 {
    let [r, g, b, a] = unpremultiply(p);
    if a == 0 {
        return 255;
    }
    [r.abs_diff(rgb[0]), g.abs_diff(rgb[1]), b.abs_diff(rgb[2])].into_iter().max().unwrap_or(0)
}

/// 差 d の画素に掛ける不透明度（0〜256）。許容範囲内は 0、その外側の幅 soft で徐々に戻す（縁のギザギザ防止）
fn keep_factor(d: u8, limit: u32, soft: u32) -> u32 {
    let d = u32::from(d);
    if d <= limit {
        0
    } else if d >= limit + soft {
        256
    } else {
        (d - limit) * 256 / soft
    }
}

/// 乗算済みの画素に不透明度 f/256 を掛ける
fn fade(p: u32, f: u32) -> u32 {
    if f >= 256 {
        return p;
    }
    let ch = |s: u32| (((p >> s) & 0xFF) * f / 256) << s;
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// 画素列 px（w×h、乗算済み BGRA）の、k の色を透明にする
fn apply_key(px: &mut [u32], w: usize, h: usize, k: &ColorKey) {
    let limit = u32::from(k.tolerance.min(TOLERANCE_MAX)) * 255 / u32::from(TOLERANCE_MAX);
    // 許容範囲の外側をなめらかにする幅（許容範囲の 1/3、最低 6 段）
    let soft = (limit / 3).max(6);
    if !k.contiguous {
        for p in px.iter_mut() {
            *p = fade(*p, keep_factor(distance(*p, k.rgb), limit, soft));
        }
        return;
    }
    // 起点から、なめらかにする幅まで含めて上下左右につながった画素だけを消す
    let (sx, sy) = (k.seed.0 as usize, k.seed.1 as usize);
    if sx >= w || sy >= h {
        return;
    }
    let mut seen = vec![false; w * h];
    let mut queue = VecDeque::from([sy * w + sx]);
    seen[sy * w + sx] = true;
    while let Some(i) = queue.pop_front() {
        let d = distance(px[i], k.rgb);
        if u32::from(d) >= limit + soft {
            continue;
        }
        let f = keep_factor(d, limit, soft);
        px[i] = fade(px[i], f);
        // 縁（徐々に戻す部分）の先へは広げない
        if f > 0 {
            continue;
        }
        let (x, y) = (i % w, i / w);
        let mut push = |j: usize| {
            if !seen[j] {
                seen[j] = true;
                queue.push_back(j);
            }
        };
        if x > 0 {
            push(i - 1);
        }
        if x + 1 < w {
            push(i + 1);
        }
        if y > 0 {
            push(i - w);
        }
        if y + 1 < h {
            push(i + w);
        }
    }
}

/// 画素列 px（w×h）に加工を当て、(画素, 幅, 高さ) を返す。透明化 → 切り抜きの順
pub fn apply_px(px: &[u32], w: u32, h: u32, e: &ImageEdit) -> (Vec<u32>, u32, u32) {
    let mut out = px.to_vec();
    for k in &e.keys {
        apply_key(&mut out, w as usize, h as usize, k);
    }
    let r = e.rect(w, h);
    if r.is_whole(w, h) {
        return (out, w, h);
    }
    let mut cut = Vec::with_capacity(r.w as usize * r.h as usize);
    for y in r.y..r.y + r.h {
        let start = (y * w + r.x) as usize;
        cut.extend_from_slice(&out[start..start + r.w as usize]);
    }
    (cut, r.w, r.h)
}

/// 透明化 k を当てると (x, y) の画素が半分以上透明になるか（クリックした所を消している透明化を探す）
pub fn key_hits(px: &[u32], w: u32, h: u32, k: &ColorKey, x: u32, y: u32) -> bool {
    if x >= w || y >= h {
        return false;
    }
    let i = (y * w + x) as usize;
    let before = px[i] >> 24;
    let mut out = px.to_vec();
    apply_key(&mut out, w as usize, h as usize, k);
    before > 0 && (out[i] >> 24) * 2 < before
}

/// 元画像に加工を当てた画像を作る（加工なしなら元画像をそのまま共有する）
pub fn apply(src: &Arc<Img>, e: &ImageEdit) -> Arc<Img> {
    if e.is_empty() {
        return src.clone();
    }
    let lv = &src.levels[0];
    let (px, w, h) = apply_px(&lv.px, src.w, src.h, e);
    Arc::new(Img::new(w, h, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: u32 = 0xFFFF_FFFF;
    const RED: u32 = 0xFFFF_0000;

    // 白地の中央に赤い縦線、右端の列にも白（赤で分断されて起点とつながらない）
    fn sample() -> Vec<u32> {
        let mut px = vec![WHITE; 5 * 3];
        for y in 0..3 {
            px[y * 5 + 3] = RED;
        }
        px
    }

    fn key(contiguous: bool) -> ColorKey {
        ColorKey { rgb: [255, 255, 255], seed: (0, 0), tolerance: 10, contiguous }
    }

    #[test]
    fn key_whole_image_removes_all_matching_color() {
        let e = ImageEdit { crop: None, keys: vec![key(false)] };
        let (px, _, _) = apply_px(&sample(), 5, 3, &e);
        assert_eq!(px[0], 0);
        assert_eq!(px[4], 0);
        assert_eq!(px[3], RED);
    }

    #[test]
    fn key_contiguous_stops_at_other_colors() {
        let e = ImageEdit { crop: None, keys: vec![key(true)] };
        let (px, _, _) = apply_px(&sample(), 5, 3, &e);
        assert_eq!(px[0], 0);
        assert_eq!(px[2 * 5 + 2], 0);
        assert_eq!(px[3], RED);
        assert_eq!(px[4], WHITE); // 赤の向こう側は残る
    }

    #[test]
    fn near_colors_fade_smoothly() {
        // 許容範囲のすぐ外の色は半透明になる
        let k = ColorKey { tolerance: 10, ..key(false) };
        let limit = 25u32;
        let soft = (limit / 3).max(6);
        let gray = 255 - (limit + soft / 2) as u8;
        let p = 0xFF00_0000 | u32::from(gray) << 16 | u32::from(gray) << 8 | u32::from(gray);
        let (px, _, _) = apply_px(&[p], 1, 1, &ImageEdit { crop: None, keys: vec![k] });
        let a = px[0] >> 24;
        assert!(a > 0 && a < 255, "a = {a}");
    }

    #[test]
    fn crop_cuts_and_clamps() {
        let px: Vec<u32> = (0..12).collect(); // 4×3
        let e = ImageEdit { crop: Some(Crop { x: 1, y: 1, w: 9, h: 9 }), keys: vec![] };
        let (out, w, h) = apply_px(&px, 4, 3, &e);
        assert_eq!((w, h), (3, 2));
        assert_eq!(out, [5, 6, 7, 9, 10, 11]);
        assert_eq!(Crop { x: 4, y: 0, w: 1, h: 1 }.clamp(4, 3), None);
    }

    #[test]
    fn empty_edit_shares_source() {
        let src = Arc::new(Img::new(2, 1, vec![WHITE, RED]));
        assert!(Arc::ptr_eq(&apply(&src, &ImageEdit::default()), &src));
    }

    #[test]
    fn scaled_halves_coordinates() {
        let e = ImageEdit { crop: Some(Crop { x: 10, y: 6, w: 5, h: 3 }), keys: vec![ColorKey { seed: (9, 4), ..key(true) }] };
        let s = e.scaled(1);
        assert_eq!(s.crop, Some(Crop { x: 5, y: 3, w: 3, h: 2 }));
        assert_eq!(s.keys[0].seed, (4, 2));
    }

    #[test]
    fn several_keys_and_no_leak_through_transparent() {
        // 白｜赤｜白 の右の白を、左の白を消した後に別のクリックで消す
        let mut e = ImageEdit { crop: None, keys: vec![key(true)] };
        let (px, _, _) = apply_px(&sample(), 5, 3, &e);
        assert_eq!(px[4], WHITE);
        e.keys.push(ColorKey { seed: (4, 0), ..key(true) });
        let (px, _, _) = apply_px(&sample(), 5, 3, &e);
        assert_eq!((px[0], px[3], px[4]), (0, RED, 0));
        assert!(key_hits(&sample(), 5, 3, &e.keys[1], 4, 1));
        assert!(!key_hits(&sample(), 5, 3, &e.keys[1], 0, 1));
        // 透明な画素を伝って広がらない：左の列が透明で、その先の白は残る
        let mut px = vec![0u32, WHITE, RED, WHITE];
        apply_key(&mut px, 4, 1, &ColorKey { seed: (1, 0), ..key(true) });
        assert_eq!(px, [0, 0, RED, WHITE]);
    }
}
