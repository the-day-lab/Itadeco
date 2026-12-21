//! 画面の描画（NFR-01）
//!
//! 高品質な拡縮は重いので、要素ごとに「画面解像度の絵」を作り置きして重ねる。
//! パン（整数 px の移動）では作り直さず、ドラッグ中も動かしている1枚だけを作り直す。
//! 画面より大きい絵は、見える範囲＋余白だけを持つ。作り直しは要素をまたいで並列に、
//! 重ね合わせは画面を横帯に分けて並列に行う。

use super::layer::{LayerItem, Project};
use super::raster::{self, Filter, Img, Placement, Target};
use super::view::View;
use rayon::prelude::*;
use std::sync::Arc;

/// 画素未満の位置を区別する細かさ
const PHASE_STEPS: f32 = 64.0;
/// 補間で外へにじむ分の余白
const SPRITE_MARGIN: i32 = 3;
/// 見える範囲の外に持つ余白（画面の 1/4）
const PAN_MARGIN_DIV: i32 = 4;
/// キャッシュ全体の上限（約256MB）
const BUDGET_PIXELS: usize = 64 * 1024 * 1024;
/// 背景色 RGB(96,96,96)
pub const BG: u32 = 0xFF60_6060;

/// 作り置きの絵。範囲は中心の整数座標からの相対 px
#[derive(Default)]
struct Sprite {
    key: Option<Key>,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    px: Vec<u32>,
}

/// 絵を作り直すかを決める値（どれかが変われば作り直す）
#[derive(Clone)]
struct Key {
    image: Arc<Img>,
    angle: f32,
    kx: f32,
    ky: f32,
    fx: i32,
    fy: i32,
}

impl PartialEq for Key {
    fn eq(&self, o: &Self) -> bool {
        // 画像は中身ではなく「同じ画像か」で比べる
        Arc::ptr_eq(&self.image, &o.image) && (self.angle, self.kx, self.ky, self.fx, self.fy) == (o.angle, o.kx, o.ky, o.fx, o.fy)
    }
}

impl Sprite {
    fn size(&self) -> (usize, usize) {
        ((self.right - self.left) as usize, (self.bottom - self.top) as usize)
    }
    fn pixels(&self) -> usize {
        let (w, h) = self.size();
        w * h
    }
}

/// 1フレーム分の、要素ごとの描き方
enum Plan {
    /// 非表示・画面外
    Skip,
    /// 作り置きを貼る（中心の整数座標）
    Cached { ix: i32, iy: i32 },
    /// 作り置きできない（簡易描画中・上限超過）ので直接描く
    Direct(Placement),
}

#[derive(Default)]
pub struct Renderer {
    sprites: Vec<Sprite>,
    pixels: usize,
    fb: Vec<u32>,
}

impl Renderer {
    /// 作り置きをすべて捨てる
    pub fn clear_cache(&mut self) {
        self.sprites.clear();
        self.pixels = 0;
    }

    fn release(&mut self, slot: usize) {
        if let Some(sp) = self.sprites.get_mut(slot) {
            if sp.key.is_some() {
                self.pixels -= sp.pixels();
            }
            *sp = Sprite::default();
        }
    }

    // 要素ごとに、作り置きを使えるか・作り直すかを決める
    fn plan(&mut self, slot: usize, it: &LayerItem, p: Placement, v: &View, preview: bool, rebuild: &mut [bool]) -> Plan {
        if !it.visible {
            self.release(slot);
            return Plan::Skip;
        }
        if preview {
            return Plan::Direct(p);
        }
        let (s, c) = p.angle.to_radians().sin_cos();
        let (c, s) = (c.abs(), s.abs());
        let (hw, hh) = ((it.img_w() as f32 * p.kx).abs() / 2.0, (it.img_h() as f32 * p.ky).abs() / 2.0);
        let half_w = (hw * c + hh * s).ceil() as i32 + SPRITE_MARGIN;
        let half_h = (hw * s + hh * c).ceil() as i32 + SPRITE_MARGIN;
        let (ix, iy) = (p.cx.floor() as i32, p.cy.floor() as i32);
        let key = Key {
            image: it.image.clone(),
            angle: p.angle,
            kx: p.kx,
            ky: p.ky,
            fx: ((p.cx - p.cx.floor()) * PHASE_STEPS) as i32,
            fy: ((p.cy - p.cy.floor()) * PHASE_STEPS) as i32,
        };
        // 必要な範囲＝絵全体と画面の重なり
        let (nl, nt) = ((-half_w).max(-ix), (-half_h).max(-iy));
        let (nr, nb) = ((half_w + 1).min(v.w - ix), (half_h + 1).min(v.h - iy));
        if nl >= nr || nt >= nb {
            return Plan::Skip;
        }
        let sp = &self.sprites[slot];
        if sp.key.as_ref() == Some(&key) && nl >= sp.left && nt >= sp.top && nr <= sp.right && nb <= sp.bottom {
            return Plan::Cached { ix, iy };
        }
        // 古い絵の画素バッファは捨てずに使い回す（ドラッグ中は毎フレーム作り直すため、確保・解放を減らす）
        let reuse = std::mem::take(&mut self.sprites[slot].px);
        self.release(slot);
        let (mx, my) = (v.w / PAN_MARGIN_DIV, v.h / PAN_MARGIN_DIV);
        let sp = Sprite {
            key: Some(key),
            left: (-half_w).max(-ix - mx),
            top: (-half_h).max(-iy - my),
            right: (half_w + 1).min(v.w - ix + mx),
            bottom: (half_h + 1).min(v.h - iy + my),
            px: reuse,
        };
        if self.pixels + sp.pixels() > BUDGET_PIXELS {
            return Plan::Direct(p);
        }
        self.pixels += sp.pixels();
        self.sprites[slot] = sp;
        rebuild[slot] = true;
        Plan::Cached { ix, iy }
    }

    /// 画面と同じ内容を描き、描いた画素（v.w × v.h、乗算済み BGRA）を返す。
    /// preview は簡易描画（粗い補間・作り置きを使わない）
    pub fn render(&mut self, prj: &Project, v: &View, preview: bool) -> &[u32] {
        let (w, h) = (v.w.max(0) as usize, v.h.max(0) as usize);
        // 背景色は 3) で帯ごとに並列に塗る（ここで全体を塗るとほぼ不透明な板で二度書きになる）
        self.fb.resize(w * h, BG);
        let Some(board) = &prj.board else {
            self.fb.fill(BG);
            self.clear_cache();
            return &self.fb;
        };
        let items: Vec<&LayerItem> = std::iter::once(board).chain(prj.stickers.iter()).collect();
        let n = items.len();
        while self.sprites.len() > n {
            self.release(self.sprites.len() - 1);
            self.sprites.pop();
        }
        self.sprites.resize_with(n, Sprite::default);

        // 1) 要素ごとの描き方を決める（板＝レイヤー0 から手前へ）
        let total = v.total_angle(prj);
        let mut rebuild = vec![false; n];
        let plans: Vec<Plan> = items
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let (cx, cy) = v.board_to_screen(prj, it.cx, it.cy);
                let k = v.zoom * it.scale;
                let p = Placement {
                    cx,
                    cy,
                    angle: if i == 0 { total } else { total + it.angle },
                    kx: if it.flip_h { -k } else { k },
                    ky: if it.flip_v { -k } else { k },
                };
                self.plan(i, it, p, v, preview, &mut rebuild)
            })
            .collect();

        // 2) 作り直しが必要な絵を、要素をまたいで並列に作る
        self.sprites.par_iter_mut().enumerate().filter(|(i, _)| rebuild[*i]).for_each(|(_, sp)| {
            let (sw, sh) = sp.size();
            let key = sp.key.clone().expect("作り直す絵にはキーがある");
            sp.px.clear();
            sp.px.resize(sw * sh, 0);
            if sp.px.capacity() > sp.px.len() * 2 {
                sp.px.shrink_to_fit(); // 大きく縮んだときは余った領域を返す
            }
            let mut t = Target { px: &mut sp.px, w: sw, h: sh, ox: sp.left, oy: sp.top };
            let p = Placement { cx: key.fx as f32 / PHASE_STEPS, cy: key.fy as f32 / PHASE_STEPS, angle: key.angle, kx: key.kx, ky: key.ky };
            // 板のような大きい絵は、さらに横帯に分けて並列に作る
            raster::par_bands(&mut t, |b| raster::draw_transformed(b, &key.image, p, Filter::Bicubic));
        });

        // 3) 画面を横帯に分け、帯ごとに奥から順に重ねる（帯どうしは並列）
        let filter = if preview { Filter::Nearest } else { Filter::Bicubic };
        let sprites = &self.sprites;
        let mut t = Target { px: &mut self.fb, w, h, ox: 0, oy: 0 };
        raster::par_bands(&mut t, |band| {
            band.px.fill(BG);
            for (i, plan) in plans.iter().enumerate() {
                match *plan {
                    Plan::Skip => {}
                    Plan::Cached { ix, iy } => {
                        let sp = &sprites[i];
                        let (sw, sh) = sp.size();
                        raster::blend(band, &sp.px, sw, sh, ix + sp.left, iy + sp.top);
                    }
                    Plan::Direct(p) => raster::draw_transformed(band, &items[i].image, p, filter),
                }
            }
        });
        &self.fb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::layer::tests::project_with;

    #[test]
    fn cache_is_reused_on_integer_pan_and_rebuilt_on_move() {
        let p = project_with(3);
        let mut v = View::new(300, 120);
        v.fit(&p, 1.0);
        let mut r = Renderer::default();
        let first = r.render(&p, &v, false).to_vec();
        let pixels = r.pixels;
        assert!(pixels > 0);
        // 整数 px のパンでは作り直さない（キャッシュの総量が変わらない）
        v.off_x += 1.0;
        let moved = r.render(&p, &v, false).to_vec();
        assert_eq!(r.pixels, pixels);
        assert_eq!(&first[..299], &moved[1..300]);
        // キャッシュを使った絵と、捨ててから描いた絵は同じ
        r.clear_cache();
        assert_eq!(r.render(&p, &v, false), &moved[..]);
    }

    #[test]
    fn hidden_items_are_not_drawn() {
        let mut p = project_with(1);
        p.stickers[0].image = Arc::new(Img::new(10, 10, vec![0xFFFF_0000; 100]));
        let v = View::new(500, 200);
        let mut r = Renderer::default();
        let with = r.render(&p, &v, false).to_vec();
        p.stickers[0].visible = false;
        let without = r.render(&p, &v, false).to_vec();
        assert_ne!(with, without);
    }
}
