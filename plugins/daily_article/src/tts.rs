use crate::host::Host;
use crate::store::Scene;
use crate::text::{breaks_anywhere, is_wide};
use std::fs;
use std::path::{Path, PathBuf};

/// edge-tts writes 48 kbit/s constant bitrate mp3, so the byte count gives the length.
const MP3_BYTES_PER_SEC: u64 = 6000;
const LIMIT_MS: u64 = 60_000;
const TARGET_MS: u64 = 59_000;
const BASE_RATE: i64 = 10;
const MAX_RATE: i64 = 40;

pub fn voice(lang: &str) -> &'static str {
    match lang {
        "ja" => "ja-JP-NanamiNeural",
        "zh-Hans" => "zh-CN-XiaoxiaoNeural",
        "ko" => "ko-KR-SunHiNeural",
        "es" => "es-ES-ElviraNeural",
        "fr" => "fr-FR-DeniseNeural",
        "pt-BR" => "pt-BR-FranciscaNeural",
        _ => "en-US-AriaNeural",
    }
}

pub fn audio_path(dir: &Path, n: usize) -> PathBuf {
    dir.join(format!("scene-{n}.mp3"))
}

pub fn estimate_ms(text: &str, lang: &str) -> u64 {
    let wide = text.chars().filter(|c| is_wide(*c)).count() as f64;
    let ms = if wide > 0.0 && (breaks_anywhere(lang) || lang == "ko") {
        let per_sec = match lang {
            "ja" => 7.5,
            "zh-Hans" => 5.0,
            _ => 6.5,
        };
        text.chars().filter(|c| !c.is_whitespace()).count() as f64 / per_sec * 1000.0
    } else {
        text.split_whitespace().count() as f64 * 380.0
    };
    (ms as u64).max(2500)
}

fn clear(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("scene-") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

fn synth_all(
    host: &Host,
    dir: &Path,
    scenes: &[Scene],
    lang: &str,
    rate: i64,
) -> Result<Vec<u64>, String> {
    let mut lengths = Vec::new();
    for (n, scene) in scenes.iter().enumerate() {
        let text = dir.join(format!("scene-{n}.txt"));
        fs::write(&text, &scene.narration).map_err(|e| e.to_string())?;
        let out = audio_path(dir, n);
        let args: Vec<String> = vec![
            "--voice".into(),
            voice(lang).into(),
            format!("--rate=+{rate}%"),
            "--file".into(),
            text.to_string_lossy().into(),
            "--write-media".into(),
            out.to_string_lossy().into(),
        ];
        let r = host.run("edge-tts", &args, 120_000)?;
        let bytes = fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        if r.code != 0 || bytes == 0 {
            return Err(format!(
                "edge-tts: {}",
                r.stderr.lines().last().unwrap_or("no audio")
            ));
        }
        lengths.push(bytes * 1000 / MP3_BYTES_PER_SEC);
    }
    Ok(lengths)
}

/// Fills `duration_ms` of every scene. Returns whether the scenes have narration audio.
pub fn narrate(
    host: &Host,
    dir: &Path,
    scenes: &mut Vec<Scene>,
    lang: &str,
    enabled: bool,
) -> bool {
    clear(dir);
    let silent = |scenes: &mut Vec<Scene>| {
        for s in scenes.iter_mut() {
            s.duration_ms = estimate_ms(&s.narration, lang);
        }
        fit(scenes);
        false
    };
    if !enabled {
        return silent(scenes);
    }
    let mut rate = BASE_RATE;
    loop {
        let Ok(lengths) = synth_all(host, dir, scenes, lang, rate) else {
            clear(dir);
            return silent(scenes);
        };
        for (s, ms) in scenes.iter_mut().zip(lengths) {
            s.duration_ms = ms;
        }
        let total: u64 = scenes.iter().map(|s| s.duration_ms).sum();
        if total <= TARGET_MS || rate >= MAX_RATE {
            break;
        }
        let over = ((total as f64 / TARGET_MS as f64 - 1.0) * 100.0).ceil() as i64;
        rate = (rate + over + 2).min(MAX_RATE);
    }
    let kept = fit(scenes);
    for (new, old) in kept.iter().enumerate() {
        if new != *old {
            let _ = fs::rename(audio_path(dir, *old), audio_path(dir, new));
        }
    }
    for stale in kept.len()..kept.last().map_or(0, |l| l + 1) {
        let _ = fs::remove_file(audio_path(dir, stale));
    }
    true
}

/// Drops scenes before the last one until the total fits in a minute; returns the kept original indexes.
fn fit(scenes: &mut Vec<Scene>) -> Vec<usize> {
    let mut kept: Vec<usize> = (0..scenes.len()).collect();
    while scenes.iter().map(|s| s.duration_ms).sum::<u64>() > LIMIT_MS && scenes.len() > 3 {
        let at = scenes.len() - 2;
        scenes.remove(at);
        kept.remove(at);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_and_fits_within_a_minute() {
        assert!(estimate_ms("one two three four five six seven eight nine ten", "en") >= 3500);
        assert!(estimate_ms("한국어 문장을 읽는 시간을 계산합니다", "ko") >= 2500);
        let mut scenes: Vec<Scene> = (0..8)
            .map(|i| Scene {
                narration: format!("{i}"),
                duration_ms: 12_000,
                ..Default::default()
            })
            .collect();
        let kept = fit(&mut scenes);
        assert_eq!(scenes.len(), 5);
        assert_eq!(kept, [0, 1, 2, 3, 7]);
        assert_eq!(scenes.last().unwrap().narration, "7");
    }
}
