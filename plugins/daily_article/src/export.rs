use crate::host::Host;
use crate::scene::{Ctx, Mode, render};
use crate::store::Item;
use crate::tts::audio_path;
use resvg::{tiny_skia, usvg};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const FPS: u64 = 30;

fn fonts() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(usvg::FontdbResolver::system)
}

fn resolvers() -> usvg::Resolvers<'static> {
    usvg::Resolvers {
        font: fonts(),
        ..Default::default()
    }
}

pub fn frame_count(item: &Item) -> usize {
    (item.total_ms() * FPS).div_ceil(1000) as usize
}

/// The SVG of the frame shown at `t_ms` from the start of the short.
pub fn frame_svg(item: &Item, t_ms: u64) -> String {
    let mut start = 0;
    let last = item.scenes.len().saturating_sub(1);
    for (i, scene) in item.scenes.iter().enumerate() {
        if t_ms < start + scene.duration_ms || i == last {
            let ctx = Ctx {
                index: i,
                count: item.scenes.len(),
                duration_ms: scene.duration_ms,
                lang: &item.lang,
                site: &item.site,
            };
            return render(
                scene,
                &ctx,
                Mode::At(
                    t_ms.saturating_sub(start)
                        .min(scene.duration_ms.saturating_sub(1)),
                ),
            );
        }
        start += scene.duration_ms;
    }
    String::new()
}

pub fn render_png(
    svg: &str,
    opt: &usvg::Options,
    resolvers: &usvg::Resolvers,
    out: &Path,
) -> Result<(), String> {
    let tree = usvg::Tree::from_str(svg, opt, resolvers).map_err(|e| e.to_string())?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height()).ok_or("empty frame")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(out).map_err(|e| e.to_string())
}

pub fn render_frames(
    item: &Item,
    dir: &Path,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<usize, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let total = frame_count(item);
    let opt = usvg::Options::default();
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8);
    let done = AtomicUsize::new(0);
    let failure: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for w in 0..workers {
            let (opt, done, failure) = (&opt, &done, &failure);
            s.spawn(move || {
                let resolvers = resolvers();
                for f in (w..total).step_by(workers) {
                    if failure.lock().map(|g| g.is_some()).unwrap_or(true) {
                        return;
                    }
                    let svg = frame_svg(item, f as u64 * 1000 / FPS);
                    if let Err(e) =
                        render_png(&svg, opt, &resolvers, &dir.join(format!("{f:05}.png")))
                    {
                        *failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                        return;
                    }
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 30 == 0 || n == total {
                        progress(n, total);
                    }
                }
            });
        }
    });
    match failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(e) => Err(e),
        None => Ok(total),
    }
}

fn concat_list(item_dir: &Path, scenes: usize) -> Result<PathBuf, String> {
    let mut list = String::new();
    for n in 0..scenes {
        let path = audio_path(item_dir, n)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        list.push_str(&format!(
            "file '{}'\n",
            path.to_string_lossy().replace('\'', r"'\''")
        ));
    }
    let out = item_dir.join("audio.txt");
    fs::write(&out, list).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn encode(
    host: &Host,
    item: &Item,
    item_dir: &Path,
    frames: &Path,
    out: &Path,
) -> Result<(), String> {
    let mut args: Vec<String> = ["-y", "-loglevel", "error", "-framerate", "30", "-i"]
        .map(String::from)
        .to_vec();
    args.push(frames.join("%05d.png").to_string_lossy().into());
    let voiced = item.voiced && (0..item.scenes.len()).all(|n| audio_path(item_dir, n).exists());
    if voiced {
        args.extend(["-f", "concat", "-safe", "0", "-i"].map(String::from));
        args.push(
            concat_list(item_dir, item.scenes.len())?
                .to_string_lossy()
                .into(),
        );
    }
    args.extend(
        [
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "veryfast", "-crf", "20", "-r",
            "30",
        ]
        .map(String::from),
    );
    if voiced {
        args.extend(["-c:a", "aac", "-b:a", "128k", "-shortest"].map(String::from));
    }
    args.extend(["-movflags", "+faststart"].map(String::from));
    args.push(out.to_string_lossy().into());
    let r = host.run("ffmpeg", &args, 900_000)?;
    if r.code != 0 {
        return Err(format!(
            "ffmpeg: {}",
            r.stderr.lines().last().unwrap_or_default()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Diagram, Scene};

    #[test]
    fn frames_cover_every_scene_and_render() {
        let scene = |kind: &str, ms| Scene {
            narration: "Hello there. General Kenobi.".into(),
            diagram: Diagram {
                kind: kind.into(),
                heading: "Heading".into(),
                ..Default::default()
            },
            duration_ms: ms,
        };
        let item = Item {
            lang: "en".into(),
            site: "blog.dev".into(),
            scenes: vec![scene("title", 1000), scene("list", 500)],
            ..Default::default()
        };
        assert_eq!(frame_count(&item), 45);
        assert!(frame_svg(&item, 0).contains("Heading"));
        assert!(frame_svg(&item, 1200).contains(r#"font-weight="800""#));
        let dir = std::env::temp_dir().join(format!("da-frames-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        render_png(
            &frame_svg(&item, 900),
            &usvg::Options::default(),
            &resolvers(),
            &dir.join("f.png"),
        )
        .unwrap();
        assert!(fs::metadata(dir.join("f.png")).unwrap().len() > 1000);
        let _ = fs::remove_dir_all(dir);
    }
}
