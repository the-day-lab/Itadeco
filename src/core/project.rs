//! プロジェクトファイル（.itdc）の保存・読込と PNG 書き出し（FR-50〜52）
//!
//! 読込は UTF-8（BOM 有無とも）、UTF-8 として不正なら ANSI（CP932）とみなす。

use super::edit::{ColorKey, Crop, ImageEdit, TOLERANCE_DEF, TOLERANCE_MAX};
use super::image;
use super::layer::{LayerItem, PH_STICKER, Project};
use super::raster::{self, Filter, Placement, Target};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// 保存ファイルの拡張子
pub const EXT: &str = "itdc";
/// 保存時に書く見出し
const HEADER: &str = "Itadeco";
const FILE_VERSION: i32 = 1;
/// 読込を許すファイルサイズ・ステッカー数の上限（壊れたファイル対策）
const FILE_MAX_BYTES: u64 = 8 * 1024 * 1024;
const FILE_MAX_STICKER: usize = 10000;

/// 読み込んだプロジェクトと、見つからず代替画像（×印）にした画像のパス
pub struct Loaded {
    pub project: Project,
    pub missing: Vec<PathBuf>,
}

/// UTF-8（BOM 有無とも）または ANSI（CP932）のテキストを読む
pub fn decode_text(raw: &[u8]) -> String {
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(raw);
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        // メモ帳で ANSI 保存された場合
        Err(_) => encoding_rs::SHIFT_JIS.decode(raw).0.into_owned(),
    }
}

/// .itdc のあるフォルダ
fn dir_of(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    full.parent().map(Path::to_path_buf).unwrap_or_default()
}

// ---- 保存（FR-50）----

// 画像パス（絶対パス＋.itdc 配下なら相対パス）と原寸を書く。
// 原寸は画像が見つからないときに同じ大きさの代替画像を作るために使う
fn put_image_info(b: &mut String, dir: &Path, it: &LayerItem) {
    let path = it.path.to_string_lossy();
    let _ = write!(b, "path={path}\r\n");
    let dir = dir.to_string_lossy();
    // 文字の途中で切れる位置なら .itdc 配下ではない（日本語のフォルダ名などで起こる）
    if !dir.is_empty() && path.len() > dir.len() && path.is_char_boundary(dir.len()) {
        let (head, rest) = path.split_at(dir.len());
        if head.eq_ignore_ascii_case(&dir) && rest.starts_with('\\') {
            let _ = write!(b, "relPath={}\r\n", &rest[1..]);
        }
    }
    let _ = write!(b, "width={}\r\nheight={}\r\n", it.img_w(), it.img_h());
    put_edit(b, &it.edit);
}

// 切り抜き・透明化の設定を書く（加工なしなら何も書かない。古い版のアプリは読み飛ばす）
fn put_edit(b: &mut String, e: &ImageEdit) {
    if let Some(c) = e.crop {
        let _ = write!(b, "crop={},{},{},{}\r\n", c.x, c.y, c.w, c.h);
    }
    if let Some(k) = e.key {
        let [r, g, bl] = k.rgb;
        let _ = write!(
            b,
            "keyColor={r:02X}{g:02X}{bl:02X}\r\nkeySeed={},{}\r\nkeyTolerance={}\r\nkeyContiguous={}\r\n",
            k.seed.0,
            k.seed.1,
            k.tolerance,
            u8::from(k.contiguous)
        );
    }
}

/// .itdc の本文を作る
pub fn to_text(prj: &Project, path: &Path) -> Option<String> {
    let board = prj.board.as_ref()?;
    let dir = dir_of(path);
    let mut b = format!("[{HEADER}]\r\nversion={FILE_VERSION}\r\n\r\n[board]\r\n");
    put_image_info(&mut b, &dir, board);
    let _ = write!(b, "angle={:.3}\r\nlengthCm={:.1}\r\n", board.angle, prj.board_length_cm);
    for (i, it) in prj.stickers.iter().enumerate() {
        b += "\r\n[sticker]\r\n";
        put_image_info(&mut b, &dir, it);
        let _ = write!(b, "layer={}\r\ncx={:.3}\r\ncy={:.3}\r\nscale={:.6}\r\nangle={:.3}\r\n", i + 1, it.cx, it.cy, it.scale, it.angle);
        let n = |v: bool| u8::from(v);
        let _ =
            write!(b, "flipH={}\r\nflipV={}\r\nvisible={}\r\nlocked={}\r\nopacity={}\r\n", n(it.flip_h), n(it.flip_v), n(it.visible), n(it.locked), it.opacity);
    }
    Some(b)
}

/// 保存する。一時ファイルに書いてから差し替える（書込失敗で既存の .itdc を壊さないため）
pub fn save(prj: &Project, path: &Path) -> Result<(), String> {
    let text = to_text(prj, path).ok_or("板が設定されていません")?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = std::fs::write(&tmp, text.as_bytes()).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| e.to_string())
}

// ---- 読込（FR-51）----

/// 読込中の1要素分の情報（板・ステッカー共通）
struct Info {
    path: String,
    rel: String,
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    scale: f32,
    angle: f32,
    layer: i32,
    flip_h: bool,
    flip_v: bool,
    visible: bool,
    locked: bool,
    opacity: u8,
    /// 旧形式の「白を透明扱い」（keyColor が無いときだけ白の透明化として読む）
    white_key: bool,
    crop: Option<Crop>,
    key_color: Option<[u8; 3]>,
    key_seed: (u32, u32),
    key_tolerance: u8,
    key_contiguous: bool,
    /// ファイル内の出現順（同じ layer 値の並びを安定させる）
    order: usize,
}

impl Info {
    fn new(order: usize) -> Info {
        Info {
            path: String::new(),
            rel: String::new(),
            w: 0,
            h: 0,
            cx: 0.0,
            cy: 0.0,
            scale: 1.0,
            angle: 0.0,
            layer: i32::MAX, // layer 指定なしは末尾（最前面）
            flip_h: false,
            flip_v: false,
            visible: true,
            locked: false,
            opacity: 100,
            white_key: false,
            crop: None,
            key_color: None,
            key_seed: (0, 0),
            key_tolerance: TOLERANCE_DEF,
            key_contiguous: true,
            order,
        }
    }

    // key=value を1件反映する（未知のキーは将来の版との互換のため無視）
    fn set(&mut self, key: &str, val: &str, length_cm: Option<&mut f32>) {
        let f = |d: f32| leading_number(val).map_or(d, |v| v as f32);
        let i = |d: i64| leading_number(val).map_or(d, |v| v as i64);
        match key.to_ascii_lowercase().as_str() {
            "path" => self.path = val.to_string(),
            "relpath" => self.rel = val.to_string(),
            "width" => self.w = u32::try_from(i(0)).unwrap_or(0),
            "height" => self.h = u32::try_from(i(0)).unwrap_or(0),
            "angle" => self.angle = f(0.0),
            "layer" => self.layer = i32::try_from(i(i64::from(i32::MAX))).unwrap_or(i32::MAX),
            "cx" => self.cx = f(0.0),
            "cy" => self.cy = f(0.0),
            "scale" => self.scale = f(1.0),
            "fliph" => self.flip_h = i(0) != 0,
            "flipv" => self.flip_v = i(0) != 0,
            "visible" => self.visible = i(1) != 0,
            "locked" => self.locked = i(0) != 0,
            "whitekey" => self.white_key = i(0) != 0,
            "opacity" => self.opacity = i(100).clamp(0, 100) as u8,
            "crop" => {
                self.crop = match uints(val)[..] {
                    [x, y, w, h] if w > 0 && h > 0 => Some(Crop { x, y, w, h }),
                    _ => None,
                }
            }
            "keycolor" => self.key_color = parse_rgb(val),
            "keyseed" => {
                if let [x, y] = uints(val)[..] {
                    self.key_seed = (x, y);
                }
            }
            "keytolerance" => self.key_tolerance = i(i64::from(TOLERANCE_DEF)).clamp(0, i64::from(TOLERANCE_MAX)) as u8,
            "keycontiguous" => self.key_contiguous = i(1) != 0,
            "lengthcm" => {
                if let Some(l) = length_cm {
                    *l = f(0.0);
                }
            }
            _ => {}
        }
    }
}

impl Info {
    /// 読んだ値から加工の設定を組み立てる
    fn edit(&self) -> ImageEdit {
        let key = match (self.key_color, self.white_key) {
            (Some(rgb), _) => Some(ColorKey { rgb, seed: self.key_seed, tolerance: self.key_tolerance, contiguous: self.key_contiguous }),
            (None, true) => Some(ColorKey { rgb: [255, 255, 255], seed: (0, 0), tolerance: TOLERANCE_DEF, contiguous: false }),
            (None, false) => None,
        };
        ImageEdit { crop: self.crop, key }
    }
}

/// "1,2,3" のようなカンマ区切りの符号なし整数（1つでも読めなければ空）
fn uints(s: &str) -> Vec<u32> {
    let v: Vec<Option<u32>> = s.split(',').map(|t| t.trim().parse().ok()).collect();
    if v.iter().all(Option::is_some) { v.into_iter().flatten().collect() } else { Vec::new() }
}

/// "RRGGBB"（16進）の色
fn parse_rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// 先頭の数値部分を読む（C版の wcstod と同じく、後ろに続く文字は無視する）
pub fn leading_number(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || c == 'e' || c == 'E'))
        .map_or(s.len(), |(i, _)| i);
    // "1e" のように指数が途中で切れていたら、読める所まで縮める
    (1..=end).rev().find_map(|n| s[..n].parse::<f64>().ok()).filter(|v| v.is_finite())
}

fn is_abs(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 2 && b[1] == b':') || p.starts_with("\\\\")
}

fn join_full(dir: &Path, name: &str) -> PathBuf {
    let j = dir.join(name);
    std::path::absolute(&j).unwrap_or(j)
}

// 画像の場所を探す（フォルダ移動対策）
// 優先順：relPath（.itdc からの相対）→ path（相対なら .itdc 基準）→ .itdc と同じフォルダの同名ファイル。
// どれも無ければ元の path のまま（代替画像になる。再保存しても参照先は失われない）
fn resolve(dir: &Path, info: &Info) -> PathBuf {
    if !info.rel.is_empty() {
        let c = join_full(dir, &info.rel);
        if c.is_file() {
            return c;
        }
    }
    if info.path.is_empty() {
        return join_full(dir, &info.rel);
    }
    let direct = if is_abs(&info.path) { PathBuf::from(&info.path) } else { join_full(dir, &info.path) };
    if direct.is_file() {
        return direct;
    }
    if let Some(name) = Path::new(&info.path).file_name() {
        let c = dir.join(name);
        if c.is_file() {
            return c;
        }
    }
    // 見つからない相対パスも、警告表示用に絶対パスへ直す
    direct
}

/// .itdc を読み込む。形式エラー時は Err（呼び出し側の現在のプロジェクトはそのまま：NFR-04）
pub fn load(path: &Path) -> Result<Loaded, String> {
    let meta = std::fs::metadata(path).map_err(|_| "ファイルを開けません。".to_string())?;
    if meta.len() > FILE_MAX_BYTES {
        return Err("ファイルが大きすぎます。".into());
    }
    let raw = std::fs::read(path).map_err(|_| "ファイルを読み込めません。".to_string())?;
    let text = decode_text(&raw);
    let dir = dir_of(path);

    #[derive(PartialEq)]
    enum Sec {
        None,
        Header,
        Board,
        Sticker,
        Unknown,
    }
    let mut sec = Sec::None;
    let mut board = Info::new(0);
    let mut stickers: Vec<Info> = Vec::new();
    let (mut version, mut length_cm) = (0i64, 0.0f32);
    let (mut has_header, mut has_board) = (false, false);

    // ---- 1. 解析 ----
    for line in text.lines() {
        let s = line.trim_matches([' ', '\t', '\r']);
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') {
            continue;
        }
        if let Some(rest) = s.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                sec = Sec::Unknown;
                continue;
            };
            let name = rest[..end].trim();
            sec = if name.eq_ignore_ascii_case(HEADER) {
                has_header = true;
                Sec::Header
            } else if name.eq_ignore_ascii_case("board") {
                has_board = true;
                board = Info::new(0); // FR-06：板は1枚。複数あれば後のものを採用
                Sec::Board
            } else if name.eq_ignore_ascii_case("sticker") {
                if stickers.len() >= FILE_MAX_STICKER {
                    return Err("ステッカーの数が多すぎます。".into());
                }
                stickers.push(Info::new(stickers.len()));
                Sec::Sticker
            } else {
                Sec::Unknown
            };
            continue;
        }
        let Some((k, v)) = s.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim_matches([' ', '\t']));
        match sec {
            Sec::Header if k.eq_ignore_ascii_case("version") => version = leading_number(v).map_or(0, |n| n as i64),
            Sec::Board => board.set(k, v, Some(&mut length_cm)),
            Sec::Sticker => stickers.last_mut().expect("[sticker] で追加済み").set(k, v, None),
            _ => {}
        }
    }
    if !has_header {
        return Err("Itadeco のプロジェクトファイルではありません。".into());
    }
    if version > i64::from(FILE_VERSION) {
        return Err("新しい版のアプリで保存されたファイルのため開けません。".into());
    }
    if !has_board || (board.path.is_empty() && board.rel.is_empty()) {
        return Err("板画像の情報がありません。".into());
    }

    // ---- 2. 画像の場所を解決し、レイヤー順（同じ番号ならファイル内の出現順）に並べる ----
    stickers.sort_by_key(|s| (s.layer, s.order));

    // ---- 3. 新しいプロジェクトを組み立てる ----
    let mut prj = Project::default();
    let mut missing = Vec::new();
    prj.restore_board(&resolve(&dir, &board), board.w, board.h, board.angle, length_cm, board.edit());
    let b = prj.board.as_ref().expect("restore_board で設定済み");
    if b.missing {
        missing.push(b.path.clone());
    }
    for s in &stickers {
        let mut it = LayerItem::load_or_placeholder(&resolve(&dir, s), s.w, s.h, PH_STICKER);
        it.init_edit(s.edit());
        it.cx = s.cx;
        it.cy = s.cy;
        it.scale = s.scale;
        it.angle = s.angle;
        it.flip_h = s.flip_h;
        it.flip_v = s.flip_v;
        it.visible = s.visible;
        it.locked = s.locked;
        it.opacity = s.opacity;
        if it.missing {
            missing.push(it.path.clone());
        }
        prj.restore_sticker(it);
    }
    prj.modified = false;
    Ok(Loaded { project: prj, missing })
}

// ---- PNG 書き出し（FR-52）----

/// 完成イメージを板の解像度で描く（板の回転は外接矩形サイズ・余白は透明）。(画素, 幅, 高さ)
pub fn render_export(prj: &Project) -> Option<(Vec<u32>, u32, u32)> {
    let bd = prj.board.as_ref()?;
    let (s, c) = bd.angle.to_radians().sin_cos();
    let (bw, bh) = (bd.img_w() as f32, bd.img_h() as f32);
    // 90°等の誤差で1px増えないよう少し引いて切り上げ
    let w = ((bw * c.abs() + bh * s.abs() - 0.01).ceil() as u32).max(1);
    let h = ((bw * s.abs() + bh * c.abs() - 0.01).ceil() as u32).max(1);
    let (ox, oy) = (w as f32 / 2.0, h as f32 / 2.0);

    // 板中心を (ox, oy) に置き、板の角度で回転した位置へ各要素を置く
    let items: Vec<(&LayerItem, Placement)> = std::iter::once(bd)
        .chain(prj.stickers.iter())
        .filter(|it| it.visible)
        .map(|it| {
            let (dx, dy) = (it.cx - bd.cx, it.cy - bd.cy);
            let angle = if std::ptr::eq(it, bd) { bd.angle } else { bd.angle + it.angle };
            let k = it.scale;
            let p =
                Placement { cx: ox + dx * c - dy * s, cy: oy + dx * s + dy * c, angle, kx: if it.flip_h { -k } else { k }, ky: if it.flip_v { -k } else { k } };
            (it, p)
        })
        .collect();
    let mut px = vec![0u32; w as usize * h as usize];
    let mut t = Target { px: &mut px, w: w as usize, h: h as usize, ox: 0, oy: 0 };
    raster::par_bands(&mut t, |band| {
        for (it, p) in &items {
            raster::draw_transformed(band, &it.image, *p, Filter::Bicubic);
        }
    });
    Some((px, w, h))
}

pub fn export_png(prj: &Project, path: &Path) -> Result<(), String> {
    let (px, w, h) = render_export(prj).ok_or("板が設定されていません")?;
    image::save_png(&px, w, h, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join("itadeco_test").join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        image::save_png(&vec![0xFF80_4020; (w * h) as usize], w, h, path).unwrap();
    }

    #[test]
    fn leading_number_like_wcstod() {
        assert_eq!(leading_number("12.5"), Some(12.5));
        assert_eq!(leading_number(" -3abc"), Some(-3.0));
        assert_eq!(leading_number("1e"), Some(1.0));
        assert_eq!(leading_number("abc"), None);
    }

    #[test]
    fn save_and_load_roundtrip_with_relative_paths() {
        let dir = temp_dir("roundtrip");
        write_png(&dir.join("board.png"), 40, 20);
        write_png(&dir.join("a.png"), 4, 4);
        let mut p = Project::default();
        p.set_board(&dir.join("board.png")).unwrap();
        p.set_board_angle(12.5);
        p.set_board_length(154.0);
        p.add_sticker(&dir.join("a.png"), 10.0, 5.0).unwrap();
        p.add_sticker(&dir.join("a.png"), 20.0, 5.0).unwrap();
        p.rotate_sticker(1, -30.0);
        p.flip_sticker(1, true);
        p.set_locked(0, true);
        let file = dir.join("p.itdc");
        save(&p, &file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("[Itadeco]\r\n"));
        assert!(text.contains("relPath=a.png\r\n"));
        assert!(text.contains("angle=12.500\r\nlengthCm=154.0\r\n"));

        // フォルダごと移しても relPath で見つかる
        let moved = temp_dir("roundtrip_moved");
        for f in ["board.png", "a.png", "p.itdc"] {
            std::fs::copy(dir.join(f), moved.join(f)).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let l = load(&moved.join("p.itdc")).unwrap();
        assert!(l.missing.is_empty());
        let q = l.project;
        assert_eq!(q.stickers.len(), 2);
        assert_eq!(q.board.as_ref().unwrap().angle, 12.5);
        assert_eq!(q.board_length_cm, 154.0);
        assert_eq!(q.stickers[1].angle, -30.0);
        assert!(q.stickers[1].flip_h && q.stickers[0].locked);
        assert!(!q.modified);
        assert_eq!(q.stickers[0].path, moved.join("a.png"));
    }

    #[test]
    fn save_does_not_split_multibyte_folder_names() {
        // .itdc のフォルダ名の長さが、画像パスの文字の途中にあたる場合でも落ちない
        let root = temp_dir("multibyte");
        let file_dir = root.join("作業");
        let img_dir = root.join("a画像");
        std::fs::create_dir_all(&file_dir).unwrap();
        std::fs::create_dir_all(&img_dir).unwrap();
        write_png(&img_dir.join("x.png"), 4, 4);
        let mut p = Project::default();
        p.set_board(&img_dir.join("x.png")).unwrap();
        let file = file_dir.join("p.itdc");
        save(&p, &file).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("relPath="));
    }

    #[test]
    fn itdc_is_saved_back_identically() {
        // 全項目を書いた .itdc を読み、保存し直すと一字一句同じになる
        let dir = temp_dir("c_compat");
        write_png(&dir.join("board.png"), 40, 20);
        write_png(&dir.join("a.png"), 4, 4);
        let d = dir.to_string_lossy();
        let text = format!(
            "[Itadeco]\r\nversion=1\r\n\r\n[board]\r\npath={d}\\board.png\r\nrelPath=board.png\r\n\
             width=30\r\nheight=20\r\ncrop=5,0,30,20\r\nangle=-12.500\r\nlengthCm=154.0\r\n\r\n[sticker]\r\npath={d}\\a.png\r\n\
             relPath=a.png\r\nwidth=4\r\nheight=4\r\nkeyColor=80FF0A\r\nkeySeed=1,2\r\nkeyTolerance=30\r\nkeyContiguous=0\r\n\
             layer=1\r\ncx=10.250\r\ncy=5.000\r\nscale=0.350000\r\n\
             angle=33.333\r\nflipH=1\r\nflipV=0\r\nvisible=0\r\nlocked=1\r\nopacity=80\r\n"
        );
        let file = dir.join("c.itdc");
        std::fs::write(&file, &text).unwrap();
        let l = load(&file).unwrap();
        assert_eq!(to_text(&l.project, &file).unwrap(), text);
    }

    #[test]
    fn edits_are_applied_on_load_and_old_white_key_is_read() {
        let dir = temp_dir("edit");
        write_png(&dir.join("board.png"), 40, 20);
        image::save_png(&[0xFFFF_FFFF, 0xFF80_4020, 0xFFFF_FFFF, 0xFFFF_FFFF], 2, 2, &dir.join("w.png")).unwrap();
        let text = "[Itadeco]\r\nversion=1\r\n[board]\r\npath=board.png\r\ncrop=10,5,20,10\r\n\
                    [sticker]\r\npath=w.png\r\nwhiteKey=1\r\n[sticker]\r\npath=w.png\r\ncrop=bad\r\nkeyColor=zz\r\n";
        std::fs::write(dir.join("e.itdc"), text).unwrap();
        let p = load(&dir.join("e.itdc")).unwrap().project;
        let b = p.board.as_ref().unwrap();
        assert_eq!((b.img_w(), b.img_h(), b.cx), (20, 10, 10.0));
        assert_eq!(p.stickers[0].image.levels[0].px[0], 0); // 白が消えている
        assert_eq!(p.stickers[0].image.levels[0].px[1], 0xFF80_4020);
        assert!(p.stickers[1].edit.is_empty()); // 壊れた値は加工なし
        assert!(!p.modified);
    }

    #[test]
    fn load_sorts_by_layer_and_uses_placeholders() {
        let dir = temp_dir("sort");
        let text = "\u{feff}[Itadeco]\r\nversion=1\r\n[board]\r\npath=C:\\none\\board.jpg\r\nwidth=300\r\nheight=100\r\n\
                    [sticker]\r\npath=x.png\r\nlayer=2\r\n[sticker]\r\npath=y.png\r\nlayer=1\r\nopacity=150\r\nscale=99\r\n";
        std::fs::write(dir.join("s.itdc"), text).unwrap();
        let l = load(&dir.join("s.itdc")).unwrap();
        assert_eq!(l.missing.len(), 3);
        let p = l.project;
        let b = p.board.as_ref().unwrap();
        assert!(b.missing && b.img_w() == 300 && b.img_h() == 100);
        assert_eq!(p.stickers[0].path, dir.join("y.png"));
        assert_eq!(p.stickers[0].opacity, 100);
        assert_eq!(p.stickers[0].scale, crate::core::layer::SCALE_MAX);
        assert_eq!((p.stickers[1].img_w(), p.stickers[1].img_h()), PH_STICKER);
    }

    #[test]
    fn load_rejects_bad_files() {
        let dir = temp_dir("bad");
        let cases = [
            ("a.itdc", "[board]\r\npath=a.png\r\n", "プロジェクトファイルではありません"),
            ("b.itdc", "[Itadeco]\r\nversion=2\r\n[board]\r\npath=a\r\n", "新しい版"),
            ("c.itdc", "[Itadeco]\r\nversion=1\r\n", "板画像の情報"),
            // 旧名時代の .bsd の見出しは受け付けない
            ("d.itdc", "[BoardStickerDesigner]\r\nversion=1\r\n[board]\r\npath=a\r\n", "プロジェクトファイルではありません"),
        ];
        for (name, text, msg) in cases {
            std::fs::write(dir.join(name), text).unwrap();
            let e = load(&dir.join(name)).err().unwrap();
            assert!(e.contains(msg), "{name}: {e}");
        }
    }

    #[test]
    fn ansi_text_is_decoded_as_cp932() {
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("板=ボード");
        assert_eq!(decode_text(&bytes), "板=ボード");
    }

    #[test]
    fn export_size_follows_board_rotation() {
        let dir = temp_dir("export");
        write_png(&dir.join("board.png"), 40, 20);
        let mut p = Project::default();
        p.set_board(&dir.join("board.png")).unwrap();
        assert_eq!(render_export(&p).map(|r| (r.1, r.2)), Some((40, 20)));
        p.set_board_angle(90.0);
        let (px, w, h) = render_export(&p).unwrap();
        assert_eq!((w, h), (20, 40));
        assert_eq!(px[(h as usize / 2) * w as usize + w as usize / 2], 0xFF80_4020);
        p.set_board_angle(45.0);
        let (px, w, _) = render_export(&p).unwrap();
        assert_eq!(px[0], 0); // 隅は透明
        assert_eq!(w, 43);
    }
}
