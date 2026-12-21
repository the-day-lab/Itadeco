//! 利用者が変えられる操作の設定（exe と同じ場所・同じ名前の .ini。5.8・8.3）
//!
//! C版は Win32 の GetPrivateProfileInt / WritePrivateProfileString で読み書きしていた。
//! そのため新規作成時の文字コードは ANSI（CP932）、先頭に BOM があれば UTF-16LE / UTF-8。
//! 同じファイルを両方の版で使えるよう、読んだときの文字コードのまま書き戻す（NFR-10）。

use std::path::{Path, PathBuf};

const SECTION: &str = "操作";
const KEY_ZOOM: &str = "ZoomPercent";
const KEY_ROTATE: &str = "RotateStep";

pub const ZOOM_DEF: i32 = 10; // ホイール1段の拡大率（％）
pub const ZOOM_RANGE: (i32, i32) = (1, 100);
pub const ROTATE_DEF: i32 = 15; // 回転の刻み（度）
pub const ROTATE_RANGE: (i32, i32) = (1, 90);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub zoom_percent: i32,
    pub rotate_step: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { zoom_percent: ZOOM_DEF, rotate_step: ROTATE_DEF }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Encoding {
    Ansi,
    Utf8Bom,
    Utf16Le,
}

fn decode(raw: &[u8]) -> (String, Encoding) {
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE][..]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return (String::from_utf16_lossy(&units), Encoding::Utf16Le);
    }
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF][..]) {
        return (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom);
    }
    (encoding_rs::SHIFT_JIS.decode(raw).0.into_owned(), Encoding::Ansi)
}

fn encode(text: &str, enc: Encoding) -> Vec<u8> {
    match enc {
        Encoding::Ansi => encoding_rs::SHIFT_JIS.encode(text).0.into_owned(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => {
            let mut v = vec![0xFF, 0xFE];
            v.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            v
        }
    }
}

fn section_name(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[').and_then(|s| s.split_once(']')).map(|(n, _)| n.trim())
}

/// section の key の値（GetPrivateProfileInt と同じく、大文字小文字を区別しない）
fn get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        if let Some(name) = section_name(line) {
            inside = name.eq_ignore_ascii_case(section);
        } else if inside
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// section の key を value にした本文を返す（他の行はそのまま残す）
fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut out: Vec<String> = text.lines().map(str::to_string).collect();
    let start = out.iter().position(|l| section_name(l).is_some_and(|n| n.eq_ignore_ascii_case(section)));
    let Some(start) = start else {
        if out.last().is_some_and(|l| !l.is_empty()) {
            out.push(String::new());
        }
        out.push(format!("[{section}]"));
        out.push(format!("{key}={value}"));
        return out.join("\r\n") + "\r\n";
    };
    let end = (start + 1..out.len()).find(|&i| section_name(&out[i]).is_some()).unwrap_or(out.len());
    let found = (start + 1..end).find(|&i| out[i].split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)));
    match found {
        Some(i) => out[i] = format!("{key}={value}"),
        None => {
            // 区画の最後の空行より前に足す
            let mut at = end;
            while at > start + 1 && out[at - 1].trim().is_empty() {
                at -= 1;
            }
            out.insert(at, format!("{key}={value}"));
        }
    }
    out.join("\r\n") + "\r\n"
}

fn parse_int(v: Option<String>, def: i32, (lo, hi): (i32, i32)) -> i32 {
    // GetPrivateProfileInt と同じく先頭の数字だけを読む
    let v = v.unwrap_or_default();
    let digits: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    digits.parse().unwrap_or(def).clamp(lo, hi)
}

/// 実行中の exe と同じ場所・同じ名前の .ini
pub fn ini_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_extension("ini"))
}

/// 読む（無くても壊れていても既定値で動く）
pub fn load(path: &Path) -> Settings {
    let text = std::fs::read(path).map(|r| decode(&r).0).unwrap_or_default();
    Settings {
        zoom_percent: parse_int(get(&text, SECTION, KEY_ZOOM), ZOOM_DEF, ZOOM_RANGE),
        rotate_step: parse_int(get(&text, SECTION, KEY_ROTATE), ROTATE_DEF, ROTATE_RANGE),
    }
}

/// 書く（範囲外は丸める）。読んだときの文字コードのまま書き戻す
pub fn save(path: &Path, s: Settings) -> Result<Settings, String> {
    let s = Settings { zoom_percent: s.zoom_percent.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1), rotate_step: s.rotate_step.clamp(ROTATE_RANGE.0, ROTATE_RANGE.1) };
    let (text, enc) = std::fs::read(path).map(|r| decode(&r)).unwrap_or((String::new(), Encoding::Ansi));
    let text = set(&text, SECTION, KEY_ZOOM, &s.zoom_percent.to_string());
    let text = set(&text, SECTION, KEY_ROTATE, &s.rotate_step.to_string());
    std::fs::write(path, encode(&text, enc)).map_err(|e| e.to_string())?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join("itadeco_test_ini");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn reads_c_version_ansi_ini() {
        let p = temp("ansi.ini");
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("[操作]\r\nZoomPercent=25\r\nRotateStep=500\r\n");
        std::fs::write(&p, &bytes).unwrap();
        assert_eq!(load(&p), Settings { zoom_percent: 25, rotate_step: 90 });
    }

    #[test]
    fn missing_file_gives_defaults_and_save_creates_ansi() {
        let p = temp("new.ini");
        assert_eq!(load(&p), Settings::default());
        save(&p, Settings { zoom_percent: 30, rotate_step: 5 }).unwrap();
        let raw = std::fs::read(&p).unwrap();
        assert_eq!(decode(&raw).1, Encoding::Ansi);
        assert_eq!(load(&p), Settings { zoom_percent: 30, rotate_step: 5 });
    }

    #[test]
    fn keeps_utf16_and_other_lines() {
        let p = temp("utf16.ini");
        std::fs::write(&p, encode("[他]\r\nA=1\r\n\r\n[操作]\r\nZoomPercent=10\r\n", Encoding::Utf16Le)).unwrap();
        save(&p, Settings { zoom_percent: 50, rotate_step: 45 }).unwrap();
        let (text, enc) = decode(&std::fs::read(&p).unwrap());
        assert_eq!(enc, Encoding::Utf16Le);
        assert!(text.contains("A=1"));
        assert_eq!(load(&p), Settings { zoom_percent: 50, rotate_step: 45 });
    }
}
