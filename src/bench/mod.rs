//! 性能計測（NFR-01）：C版（版 1.0）の RunBenchmark と同じ手順で描画時間を測り、結果を1行ずつ書き出す
//!   --bench プロジェクト.itdc 結果.txt [--size 幅x高さ]
//! 方式は2つ：native-1t（1スレッド）、native（全コア）。過去の C版の計測値と比べられるよう、
//! 手順と出力の形式（C版の行に engine・threads を足したもの）は変えない。tools/bench.ps1 が読む

use itadeco::core::layer::Project;
use itadeco::core::project;
use itadeco::core::render::Renderer;
use itadeco::core::view::View;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy)]
enum Mode {
    /// 画面のパン
    Pan,
    /// 最背面ステッカーのドラッグ
    Drag,
    /// ホイールでの連続ズーム（簡易描画）
    Zoom,
    /// 作り置きを毎回捨てて全部作り直す
    Redraw,
}

/// C版と同じズーム幅（過去の計測と比べられるよう固定）
const BENCH_ZOOM_BASE: f32 = 1.2;

/// C版 Canvas_Benchmark と同じ手順で frames 回描き、1回あたりのミリ秒を返す
fn measure(r: &mut Renderer, prj: &mut Project, v: &mut View, frames: usize, mode: Mode) -> f64 {
    if matches!(mode, Mode::Drag) {
        if prj.stickers.is_empty() {
            return 0.0;
        }
        prj.select(Some(0));
    }
    let t0 = Instant::now();
    for i in 0..frames {
        let sign = if i & 1 == 1 { -1.0 } else { 1.0 };
        let mut preview = false;
        let zoom = v.zoom;
        match mode {
            Mode::Drag => {
                let (cx, cy) = (prj.stickers[0].cx, prj.stickers[0].cy);
                prj.move_sticker(0, cx + 4.0 * sign, cy);
            }
            Mode::Pan => v.off_x += sign,
            Mode::Zoom => {
                preview = true;
                v.zoom = zoom * if i & 1 == 1 { 1.0 } else { BENCH_ZOOM_BASE };
            }
            Mode::Redraw => r.clear_cache(),
        }
        std::hint::black_box(r.render(prj, v, preview));
        v.zoom = zoom;
    }
    t0.elapsed().as_secs_f64() * 1000.0 / frames as f64
}

/// 全体表示・100%・400% の3段階で4項目を測る（C版 RunBenchmark と同じ）
fn run_engine(name: &str, threads: usize, prj: &Project, w: i32, h: i32) -> String {
    let mut prj = prj.clone();
    let mut r = Renderer::default();
    let mut v = View::new(w, h);
    v.fit(&prj, 1.0);
    let mut out = String::new();
    for z in [0.0f32, 1.0, 4.0] {
        if z > 0.0 {
            v.zoom_at_center(&prj, z);
        }
        let pan = measure(&mut r, &mut prj, &mut v, 30, Mode::Pan);
        let drag = measure(&mut r, &mut prj, &mut v, 30, Mode::Drag);
        let zoom = measure(&mut r, &mut prj, &mut v, 30, Mode::Zoom);
        let redraw = measure(&mut r, &mut prj, &mut v, 10, Mode::Redraw);
        out += &format!(
            "engine={name} threads={threads} stickers={} zoom={:.3} pan_ms={pan:.1} drag_ms={drag:.1} zoom_ms={zoom:.1} redraw_ms={redraw:.1} w={w} h={h}\r\n",
            prj.stickers.len(),
            v.zoom
        );
    }
    out
}

/// "--size 幅x高さ" を読む。既定値は C版の Sandbox 計測時の描画領域
fn parse_size(args: &[String]) -> (i32, i32) {
    args.iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1014, 588))
}

pub fn run(args: &[String]) -> Result<(), String> {
    if args.len() < 4 {
        return Err("使い方: --bench プロジェクト.itdc 結果.txt [--size 幅x高さ]".into());
    }
    let (w, h) = parse_size(args);
    let prj = project::load(Path::new(&args[2]))?.project;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().map_err(|e| e.to_string());
    let mut text = pool(1)?.install(|| run_engine("native-1t", 1, &prj, w, h));
    text += &pool(cores)?.install(|| run_engine("native", cores, &prj, w, h));
    std::fs::write(&args[3], &text).map_err(|e| format!("結果を書き込めません: {e}"))
}
