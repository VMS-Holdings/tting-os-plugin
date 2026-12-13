//! One scene of a short as SVG, either with CSS animations (screen) or frozen at a time (video frames).
//! Both come from the same timeline, so the video matches what the player shows.
use crate::store::{DiagramItem, Scene};
use crate::text::{esc, subtitle_chunks, width, wrap};
use std::f64::consts::PI;
use std::fmt::Write;

const W: f64 = 1080.0;
const MARGIN: f64 = 80.0;
const INNER: f64 = W - 2.0 * MARGIN;
const BOTTOM: f64 = 1430.0;
const BG: &str = "#151110";
const PANEL: &str = "#201e1c";
const INK: &str = "#eae8e6";
const INK2: &str = "#a8a5a3";
const LINE: &str = "#3a3634";
const ACCENT: &str = "#e07850";
const COLORS: [&str; 5] = ["#7aa2f7", "#e0af68", "#9ece6a", "#bb9af7", "#f7768e"];
pub const KINDS: [&str; 8] = [
    "title", "list", "flow", "compare", "stat", "timeline", "cycle", "quote",
];
const ENTER_MS: u64 = 600;

const STYLE: &str = "<style>.fx{animation-fill-mode:both;animation-timing-function:cubic-bezier(.33,1,.68,1)}\
.fade{animation-name:fade}.pop{animation-name:pop;transform-box:fill-box;transform-origin:center}\
.grow,.bar{animation-name:grow;transform-box:fill-box;transform-origin:left center}.bar{animation-timing-function:linear}\
.draw{animation-name:draw}.show{opacity:0;animation-name:show;animation-fill-mode:none;animation-timing-function:linear}\
@keyframes fade{from{opacity:0;transform:translateY(40px)}to{opacity:1;transform:translateY(0)}}\
@keyframes pop{from{opacity:0;transform:scale(.6)}to{opacity:1;transform:scale(1)}}\
@keyframes grow{from{transform:scaleX(0)}to{transform:scaleX(1)}}\
@keyframes draw{from{stroke-dashoffset:1}to{stroke-dashoffset:0}}\
@keyframes show{from,to{opacity:1}}</style>";

#[derive(Clone, Copy, Debug)]
pub enum Mode {
    Animated,
    At(u64),
}

pub struct Ctx<'a> {
    pub index: usize,
    pub count: usize,
    pub duration_ms: u64,
    pub lang: &'a str,
    pub site: &'a str,
}

#[derive(Clone, Copy)]
struct Font(f64, u32, &'static str, &'static str);

#[derive(Clone, Copy)]
enum Fx {
    Fade,
    Pop,
    Grow,
    Bar,
    Show,
}

fn ease(p: f64) -> f64 {
    1.0 - (1.0 - p).powi(3)
}

fn font(lang: &str) -> &'static str {
    match lang {
        "ko" => {
            "'Apple SD Gothic Neo','Malgun Gothic','Noto Sans CJK KR','Noto Sans KR',sans-serif"
        }
        "ja" => {
            "'Hiragino Sans','Hiragino Kaku Gothic ProN','Yu Gothic','Meiryo','Noto Sans CJK JP',sans-serif"
        }
        "zh-Hans" => "'PingFang SC','Microsoft YaHei','Noto Sans CJK SC',sans-serif",
        _ => "'Helvetica Neue','Segoe UI','Noto Sans','Roboto',Arial,sans-serif",
    }
}

struct Canvas<'a> {
    mode: Mode,
    lang: &'a str,
    out: String,
}

impl Canvas<'_> {
    fn progress(&self, start: u64, dur: u64, linear: bool) -> f64 {
        let Mode::At(t) = self.mode else { return 1.0 };
        let p = ((t as f64 - start as f64) / dur.max(1) as f64).clamp(0.0, 1.0);
        if linear { p } else { ease(p) }
    }

    fn open(&mut self, fx: Fx, start: u64, dur: u64, origin: (f64, f64)) {
        if let Mode::Animated = self.mode {
            let class = match fx {
                Fx::Fade => "fade",
                Fx::Pop => "pop",
                Fx::Grow => "grow",
                Fx::Bar => "bar",
                Fx::Show => "show",
            };
            let _ = write!(
                self.out,
                r#"<g class="fx {class}" style="animation-delay:{start}ms;animation-duration:{dur}ms">"#
            );
            return;
        }
        let Mode::At(t) = self.mode else {
            unreachable!()
        };
        let (ox, oy) = origin;
        let _ = match fx {
            Fx::Fade => {
                let p = self.progress(start, dur, false);
                write!(
                    self.out,
                    r#"<g opacity="{p:.3}" transform="translate(0 {:.1})">"#,
                    (1.0 - p) * 40.0
                )
            }
            Fx::Pop => {
                let p = self.progress(start, dur, false);
                let s = 0.6 + 0.4 * p;
                write!(
                    self.out,
                    r#"<g opacity="{p:.3}" transform="translate({ox:.1} {oy:.1}) scale({s:.4}) translate({:.1} {:.1})">"#,
                    -ox, -oy
                )
            }
            Fx::Grow | Fx::Bar => {
                let p = self.progress(start, dur, matches!(fx, Fx::Bar)).max(0.0001);
                write!(
                    self.out,
                    r#"<g transform="translate({ox:.1} 0) scale({p:.4} 1) translate({:.1} 0)">"#,
                    -ox
                )
            }
            Fx::Show => {
                let on = t >= start && t < start + dur;
                self.out
                    .write_str(if on { "<g>" } else { r#"<g display="none">"# })
            }
        };
    }

    fn close(&mut self) {
        self.out.push_str("</g>");
    }

    fn lines(
        &mut self,
        (x, y): (f64, f64),
        Font(size, weight, fill, anchor): Font,
        lines: &[String],
        lh: f64,
    ) -> f64 {
        for (i, line) in lines.iter().enumerate() {
            let _ = write!(
                self.out,
                r#"<text x="{x:.1}" y="{:.1}" font-family="{}" font-size="{size}" font-weight="{weight}" fill="{fill}" text-anchor="{anchor}">{}</text>"#,
                y + i as f64 * lh,
                font(self.lang),
                esc(line)
            );
        }
        y + lines.len().saturating_sub(1) as f64 * lh
    }

    fn rect(
        &mut self,
        (x, y, w, h): (f64, f64, f64, f64),
        r: f64,
        fill: &str,
        stroke: Option<&str>,
    ) {
        let stroke = stroke
            .map(|s| format!(r#" stroke="{s}" stroke-width="2""#))
            .unwrap_or_default();
        let _ = write!(
            self.out,
            r#"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="{r:.1}" fill="{fill}"{stroke}/>"#
        );
    }

    fn circle(&mut self, cx: f64, cy: f64, r: f64, fill: &str, stroke: Option<(&str, f64)>) {
        let stroke = stroke
            .map(|(s, w)| format!(r#" stroke="{s}" stroke-width="{w}""#))
            .unwrap_or_default();
        let _ = write!(
            self.out,
            r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{fill}"{stroke}/>"#
        );
    }

    fn draw(&mut self, d: &str, len: f64, stroke: &str, w: f64, start: u64, dur: u64) {
        let dash = match self.mode {
            Mode::Animated => format!(
                r#" pathLength="1" stroke-dasharray="1" class="fx draw" style="animation-delay:{start}ms;animation-duration:{dur}ms""#
            ),
            Mode::At(_) => {
                let p = self.progress(start, dur, false);
                format!(
                    r#" stroke-dasharray="{len:.1}" stroke-dashoffset="{:.1}""#,
                    len * (1.0 - p)
                )
            }
        };
        let _ = write!(
            self.out,
            r#"<path d="{d}" fill="none" stroke="{stroke}" stroke-width="{w}" stroke-linecap="round"{dash}/>"#
        );
    }

    fn arrowhead(&mut self, x: f64, y: f64, angle: f64, fill: &str, start: u64) {
        let (s, c) = angle.sin_cos();
        let pt = |dx: f64, dy: f64| (x + dx * c - dy * s, y + dx * s + dy * c);
        let (a, b, d) = (pt(0.0, 0.0), pt(-26.0, -16.0), pt(-26.0, 16.0));
        self.open(Fx::Fade, start, 300, (x, y));
        let _ = write!(
            self.out,
            r#"<polygon points="{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}" fill="{fill}"/>"#,
            a.0, a.1, b.0, b.1, d.0, d.1
        );
        self.close();
    }

    fn wrap(&self, text: &str, max: f64, size: f64, lines: usize) -> Vec<String> {
        wrap(text, max, size, self.lang, lines)
    }
}

/// Top of a block of `height` placed a little above the middle of the space left for the diagram.
fn settle(top: f64, height: f64) -> f64 {
    top + ((BOTTOM - top) - height).max(0.0) * 0.4
}

fn color(i: usize) -> &'static str {
    COLORS[i % COLORS.len()]
}

struct Beat {
    first: u64,
    step: u64,
}

impl Beat {
    fn new(duration_ms: u64, n: usize) -> Self {
        let span = (duration_ms as f64 * 0.55) as u64;
        let step = if n == 0 {
            0
        } else {
            (span.saturating_sub(400) / n as u64).clamp(250, 900)
        };
        Beat { first: 400, step }
    }

    fn at(&self, i: usize) -> u64 {
        self.first + self.step * i as u64
    }
}

fn heading(c: &mut Canvas, text: &str) -> f64 {
    let lines = c.wrap(text, INNER, 72.0, 2);
    c.open(Fx::Fade, 0, ENTER_MS, (MARGIN, 330.0));
    let last = c.lines((MARGIN, 330.0), Font(72.0, 800, INK, "start"), &lines, 88.0);
    c.close();
    last + 110.0
}

fn title_card(c: &mut Canvas, scene: &Scene, site: &str) {
    let chip_w = width(site, 34.0) + 80.0;
    c.open(Fx::Fade, 0, ENTER_MS, (MARGIN, 560.0));
    c.rect((MARGIN, 520.0, chip_w, 72.0), 36.0, PANEL, Some(LINE));
    c.circle(MARGIN + 34.0, 556.0, 9.0, ACCENT, None);
    c.lines(
        (MARGIN + 56.0, 568.0),
        Font(34.0, 600, INK2, "start"),
        &[site.to_string()],
        0.0,
    );
    c.close();
    let lines = c.wrap(&scene.diagram.heading, INNER, 100.0, 5);
    c.open(Fx::Fade, 200, ENTER_MS + 100, (MARGIN, 760.0));
    let last = c.lines(
        (MARGIN, 760.0),
        Font(100.0, 800, INK, "start"),
        &lines,
        122.0,
    );
    c.close();
    let y = last + 80.0;
    let len = (lines.iter().map(|l| width(l, 100.0)).fold(0.0, f64::max)).clamp(240.0, INNER) * 0.6;
    c.draw(
        &format!("M{MARGIN} {y:.1} H{:.1}", MARGIN + len),
        len,
        ACCENT,
        14.0,
        800,
        700,
    );
    if let Some(detail) = scene.diagram.items.first().map(|i| {
        if i.detail.is_empty() {
            &i.label
        } else {
            &i.detail
        }
    }) {
        let lines = c.wrap(detail, INNER, 46.0, 3);
        c.open(Fx::Fade, 1200, ENTER_MS, (MARGIN, y + 110.0));
        c.lines(
            (MARGIN, y + 110.0),
            Font(46.0, 500, INK2, "start"),
            &lines,
            62.0,
        );
        c.close();
    }
}

fn list(c: &mut Canvas, items: &[DiagramItem], top: f64, beat: &Beat) {
    let n = items.len().max(1);
    let row = ((BOTTOM - top) / n as f64).min(230.0);
    let top = settle(top, row * n as f64);
    for (i, item) in items.iter().enumerate() {
        let y = top + i as f64 * row;
        let t = beat.at(i);
        c.open(Fx::Pop, t, ENTER_MS, (130.0, y + 46.0));
        c.circle(130.0, y + 46.0, 44.0, color(i), None);
        c.lines(
            (130.0, y + 62.0),
            Font(44.0, 800, BG, "middle"),
            &[format!("{}", i + 1)],
            0.0,
        );
        c.close();
        c.open(Fx::Fade, t + 120, ENTER_MS, (210.0, y));
        let label = c.wrap(&item.label, INNER - 130.0, 50.0, 1);
        c.lines(
            (210.0, y + 64.0),
            Font(50.0, 700, INK, "start"),
            &label,
            0.0,
        );
        let detail_lines = if row >= 200.0 { 2 } else { 1 };
        let detail = c.wrap(&item.detail, INNER - 130.0, 38.0, detail_lines);
        c.lines(
            (210.0, y + 122.0),
            Font(38.0, 400, INK2, "start"),
            &detail,
            50.0,
        );
        c.close();
    }
}

fn flow(c: &mut Canvas, items: &[DiagramItem], top: f64, beat: &Beat) {
    let n = items.len().max(1) as f64;
    let gap = 70.0;
    let h = ((BOTTOM - top - (n - 1.0) * gap) / n).min(180.0);
    let top = settle(top, n * h + (n - 1.0) * gap);
    for (i, item) in items.iter().enumerate() {
        let y = top + i as f64 * (h + gap);
        let t = beat.at(i);
        c.open(Fx::Fade, t, ENTER_MS, (MARGIN, y));
        c.rect((MARGIN, y, INNER, h), 28.0, PANEL, Some(LINE));
        c.rect((MARGIN, y, 14.0, h), 7.0, color(i), None);
        let has_detail = !item.detail.is_empty() && h >= 140.0;
        let label_y = if has_detail {
            y + h / 2.0 - 8.0
        } else {
            y + h / 2.0 + 17.0
        };
        let label = c.wrap(&item.label, INNER - 90.0, 48.0, 1);
        c.lines(
            (MARGIN + 50.0, label_y),
            Font(48.0, 700, INK, "start"),
            &label,
            0.0,
        );
        if has_detail {
            let detail = c.wrap(&item.detail, INNER - 90.0, 36.0, 1);
            c.lines(
                (MARGIN + 50.0, label_y + 52.0),
                Font(36.0, 400, INK2, "start"),
                &detail,
                0.0,
            );
        }
        c.close();
        if i + 1 < items.len() {
            let (y1, y2) = (y + h + 8.0, y + h + gap - 10.0);
            c.draw(
                &format!("M540 {y1:.1} V{:.1}", y2 - 14.0),
                y2 - 14.0 - y1,
                ACCENT,
                6.0,
                t + 350,
                350,
            );
            c.arrowhead(540.0, y2, PI / 2.0, ACCENT, t + 600);
        }
    }
}

fn compare(c: &mut Canvas, scene: &Scene, top: f64, beat: &Beat) {
    let col_w = (INNER - 40.0) / 2.0;
    let count = |side: &str| {
        let n = scene
            .diagram
            .items
            .iter()
            .filter(|i| i.side == side)
            .take(4)
            .count();
        n.max(1) as f64
    };
    let rows = count("left").max(count("right"));
    let h = ((BOTTOM - top - 140.0 - (rows - 1.0) * 24.0) / rows).min(220.0);
    let top = settle(top, 140.0 + rows * h + (rows - 1.0) * 24.0);
    let sides = [
        ("left", &scene.diagram.left, MARGIN),
        ("right", &scene.diagram.right, MARGIN + col_w + 40.0),
    ];
    for (s, (side, header, x)) in sides.iter().enumerate() {
        c.open(
            Fx::Pop,
            beat.at(0) + s as u64 * 200,
            ENTER_MS,
            (x + col_w / 2.0, top + 55.0),
        );
        c.rect((*x, top, col_w, 110.0), 24.0, color(s), None);
        let lines = c.wrap(header, col_w - 40.0, 44.0, 1);
        c.lines(
            (x + col_w / 2.0, top + 70.0),
            Font(44.0, 800, BG, "middle"),
            &lines,
            0.0,
        );
        c.close();
        let entries: Vec<&DiagramItem> = scene
            .diagram
            .items
            .iter()
            .filter(|i| i.side == *side)
            .take(4)
            .collect();
        for (k, item) in entries.iter().enumerate() {
            let y = top + 140.0 + k as f64 * (h + 24.0);
            c.open(Fx::Fade, beat.at(k + 1) + s as u64 * 150, ENTER_MS, (*x, y));
            c.rect((*x, y, col_w, h), 22.0, PANEL, Some(LINE));
            let label = c.wrap(&item.label, col_w - 48.0, 40.0, 2);
            let end = c.lines(
                (x + 24.0, y + 60.0),
                Font(40.0, 700, INK, "start"),
                &label,
                50.0,
            );
            if h - (end - y) > 60.0 {
                let rows = ((h - (end - y) - 30.0) / 44.0).max(1.0) as usize;
                let detail = c.wrap(&item.detail, col_w - 48.0, 32.0, rows.min(3));
                c.lines(
                    (x + 24.0, end + 52.0),
                    Font(32.0, 400, INK2, "start"),
                    &detail,
                    44.0,
                );
            }
            c.close();
        }
    }
}

fn percent(value: &str) -> Option<f64> {
    let v = value.trim().strip_suffix('%')?.trim().replace(',', ".");
    v.parse::<f64>().ok().map(|p| (p / 100.0).clamp(0.02, 1.0))
}

fn stat(c: &mut Canvas, items: &[DiagramItem], top: f64, beat: &Beat) {
    let Some(main) = items.first() else { return };
    let size = if width(&main.value, 220.0) > INNER {
        220.0 * INNER / width(&main.value, 220.0)
    } else {
        220.0
    };
    let top = settle(top, if items.len() > 1 { 760.0 } else { 540.0 });
    let cy = top + 200.0;
    c.open(
        Fx::Pop,
        beat.at(0),
        ENTER_MS + 100,
        (540.0, cy - size * 0.35),
    );
    c.lines(
        (540.0, cy),
        Font(size, 900, ACCENT, "middle"),
        std::slice::from_ref(&main.value),
        0.0,
    );
    c.close();
    let bar_y = cy + 70.0;
    c.rect((140.0, bar_y, 800.0, 24.0), 12.0, LINE, None);
    c.open(Fx::Grow, beat.at(1), 900, (140.0, bar_y));
    c.rect(
        (
            140.0,
            bar_y,
            800.0 * percent(&main.value).unwrap_or(1.0),
            24.0,
        ),
        12.0,
        ACCENT,
        None,
    );
    c.close();
    c.open(Fx::Fade, beat.at(1) + 200, ENTER_MS, (540.0, bar_y + 120.0));
    let label = c.wrap(&main.label, INNER, 56.0, 2);
    let end = c.lines(
        (540.0, bar_y + 130.0),
        Font(56.0, 700, INK, "middle"),
        &label,
        70.0,
    );
    let detail = c.wrap(&main.detail, INNER, 40.0, 2);
    let mut y = c.lines(
        (540.0, end + 66.0),
        Font(40.0, 400, INK2, "middle"),
        &detail,
        54.0,
    ) + 70.0;
    c.close();
    let extra: Vec<&DiagramItem> = items.iter().skip(1).take(2).collect();
    if extra.is_empty() || y + 200.0 > BOTTOM {
        return;
    }
    let w = (INNER - 40.0) / extra.len() as f64;
    y = y.min(BOTTOM - 210.0);
    for (k, item) in extra.iter().enumerate() {
        let x = MARGIN + k as f64 * (w + 40.0);
        c.open(Fx::Fade, beat.at(2 + k), ENTER_MS, (x, y));
        c.rect((x, y, w, 200.0), 24.0, PANEL, Some(LINE));
        c.lines(
            (x + w / 2.0, y + 96.0),
            Font(64.0, 800, color(k), "middle"),
            &c.wrap(&item.value, w - 40.0, 64.0, 1),
            0.0,
        );
        c.lines(
            (x + w / 2.0, y + 156.0),
            Font(32.0, 500, INK2, "middle"),
            &c.wrap(&item.label, w - 40.0, 32.0, 1),
            0.0,
        );
        c.close();
    }
}

fn timeline(c: &mut Canvas, items: &[DiagramItem], top: f64, beat: &Beat) {
    let x = 170.0;
    let n = items.len().max(1) as f64;
    let step = ((BOTTOM - top - 40.0) / n).min(240.0);
    let top = settle(top, step * (n - 1.0) + 180.0);
    let end = top + step * (n - 1.0) + 40.0;
    c.draw(
        &format!("M{x} {top:.1} V{end:.1}"),
        end - top,
        LINE,
        8.0,
        200,
        (beat.at(items.len()) - 200).max(600),
    );
    for (i, item) in items.iter().enumerate() {
        let y = top + 20.0 + i as f64 * step;
        let t = beat.at(i);
        c.open(Fx::Pop, t, ENTER_MS, (x, y));
        c.circle(x, y, 22.0, color(i), Some((BG, 8.0)));
        c.close();
        c.open(Fx::Fade, t + 120, ENTER_MS, (230.0, y));
        c.lines(
            (230.0, y + 14.0),
            Font(38.0, 800, color(i), "start"),
            &c.wrap(&item.value, INNER - 170.0, 38.0, 1),
            0.0,
        );
        c.lines(
            (230.0, y + 76.0),
            Font(48.0, 700, INK, "start"),
            &c.wrap(&item.label, INNER - 170.0, 48.0, 1),
            0.0,
        );
        if step >= 180.0 {
            c.lines(
                (230.0, y + 130.0),
                Font(36.0, 400, INK2, "start"),
                &c.wrap(&item.detail, INNER - 170.0, 36.0, 1),
                0.0,
            );
        }
        c.close();
    }
}

fn cycle(c: &mut Canvas, items: &[DiagramItem], top: f64, beat: &Beat) {
    let n = items.len().clamp(1, 5);
    let cx = 540.0;
    let cy = top + (BOTTOM - top) / 2.0;
    let radius = ((BOTTOM - top) / 2.0 - 130.0).clamp(200.0, 320.0);
    let node = 120.0;
    let angle = |i: usize| -PI / 2.0 + i as f64 * 2.0 * PI / n as f64;
    for (i, item) in items.iter().take(n).enumerate() {
        let (x, y) = (cx + radius * angle(i).cos(), cy + radius * angle(i).sin());
        c.open(Fx::Pop, beat.at(i), ENTER_MS, (x, y));
        c.circle(x, y, node, PANEL, Some((color(i), 8.0)));
        let lines = c.wrap(&item.label, node * 1.6, 36.0, 3);
        let first = y + 13.0 - (lines.len() as f64 - 1.0) * 23.0;
        c.lines((x, first), Font(36.0, 700, INK, "middle"), &lines, 46.0);
        c.close();
    }
    if n < 2 {
        return;
    }
    let gap = (node + 24.0) / radius;
    for i in 0..n {
        let (a1, a2) = (angle(i) + gap, angle(i + 1) - gap);
        let (x1, y1) = (cx + radius * a1.cos(), cy + radius * a1.sin());
        let (x2, y2) = (cx + radius * a2.cos(), cy + radius * a2.sin());
        let t = beat.at(i) + 350;
        c.draw(
            &format!("M{x1:.1} {y1:.1} A{radius:.1} {radius:.1} 0 0 1 {x2:.1} {y2:.1}"),
            radius * (a2 - a1),
            ACCENT,
            6.0,
            t,
            450,
        );
        c.arrowhead(x2, y2, a2 + PI / 2.0, ACCENT, t + 400);
    }
}

fn quote(c: &mut Canvas, items: &[DiagramItem], heading: &str, top: f64, beat: &Beat) {
    let text = items
        .first()
        .map(|i| i.detail.as_str())
        .filter(|d| !d.is_empty())
        .unwrap_or(heading);
    let lines = c.wrap(text, INNER, 62.0, 7);
    let top = settle(top, 430.0 + lines.len() as f64 * 86.0);
    c.open(Fx::Pop, beat.at(0), ENTER_MS, (150.0, top + 110.0));
    c.lines(
        (MARGIN, top + 230.0),
        Font(300.0, 900, ACCENT, "start"),
        &["\u{201C}".to_string()],
        0.0,
    );
    c.close();
    c.open(Fx::Fade, beat.at(1), ENTER_MS + 200, (MARGIN, top + 300.0));
    let end = c.lines(
        (MARGIN, top + 330.0),
        Font(62.0, 600, INK, "start"),
        &lines,
        86.0,
    );
    if let Some(who) = items
        .first()
        .map(|i| i.label.as_str())
        .filter(|l| !l.is_empty())
    {
        c.lines(
            (MARGIN, end + 100.0),
            Font(40.0, 500, INK2, "start"),
            &[format!("— {who}")],
            0.0,
        );
    }
    c.close();
}

fn progress_bar(c: &mut Canvas, ctx: &Ctx) {
    let n = ctx.count.max(1) as f64;
    let gap = 12.0;
    let seg = (INNER - (n - 1.0) * gap) / n;
    for i in 0..ctx.count.max(1) {
        let x = MARGIN + i as f64 * (seg + gap);
        c.rect((x, 96.0, seg, 8.0), 4.0, LINE, None);
        if i < ctx.index {
            c.rect((x, 96.0, seg, 8.0), 4.0, INK, None);
        } else if i == ctx.index {
            c.open(Fx::Bar, 0, ctx.duration_ms, (x, 96.0));
            c.rect((x, 96.0, seg, 8.0), 4.0, INK, None);
            c.close();
        }
    }
}

pub fn subtitle_timing(narration: &str, lang: &str, duration_ms: u64) -> Vec<(String, u64, u64)> {
    let chunks = subtitle_chunks(narration, lang, 900.0, 50.0);
    let total: usize = chunks.iter().map(|c| c.chars().count().max(1)).sum();
    let mut at = 0u64;
    let mut out = Vec::new();
    for chunk in chunks {
        let len =
            (duration_ms as f64 * chunk.chars().count().max(1) as f64 / total.max(1) as f64) as u64;
        out.push((chunk, at, len));
        at += len;
    }
    if let Some(last) = out.last_mut() {
        last.2 = duration_ms.saturating_sub(last.1);
    }
    out
}

fn subtitles(c: &mut Canvas, narration: &str, duration_ms: u64) {
    for (text, start, dur) in subtitle_timing(narration, c.lang, duration_ms) {
        if let Mode::At(t) = c.mode
            && (t < start || t >= start + dur)
        {
            continue;
        }
        let lines = c.wrap(&text, 900.0, 50.0, 2);
        let h = 50.0 + lines.len() as f64 * 66.0;
        let y = 1640.0 - h / 2.0;
        c.open(Fx::Show, start, dur, (540.0, y));
        let _ = write!(
            c.out,
            r##"<rect x="60" y="{y:.1}" width="960" height="{h:.1}" rx="24" fill="#000000" fill-opacity="0.55"/>"##
        );
        c.lines(
            (540.0, y + 25.0 + 50.0),
            Font(50.0, 700, "#ffffff", "middle"),
            &lines,
            66.0,
        );
        c.close();
    }
}

pub fn render(scene: &Scene, ctx: &Ctx, mode: Mode) -> String {
    let mut c = Canvas {
        mode,
        lang: ctx.lang,
        out: String::with_capacity(8192),
    };
    c.out.push_str(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1080 1920" width="1080" height="1920">"#);
    if let Mode::Animated = mode {
        c.out.push_str(STYLE);
    }
    let _ = write!(c.out, r#"<rect width="1080" height="1920" fill="{BG}"/>"#);
    progress_bar(&mut c, ctx);
    let d = &scene.diagram;
    let items: Vec<DiagramItem> = d.items.iter().take(5).cloned().collect();
    let beat = Beat::new(ctx.duration_ms, items.len() + 1);
    if d.kind == "title" {
        title_card(&mut c, scene, ctx.site);
    } else {
        let top = heading(&mut c, &d.heading);
        match d.kind.as_str() {
            "flow" => flow(&mut c, &items, top, &beat),
            "compare" => compare(&mut c, scene, top, &beat),
            "stat" => stat(&mut c, &items, top, &beat),
            "timeline" => timeline(&mut c, &items, top, &beat),
            "cycle" => cycle(&mut c, &items, top, &beat),
            "quote" => quote(&mut c, &items, &d.heading, top, &beat),
            _ => list(&mut c, &items, top, &beat),
        }
    }
    subtitles(&mut c, &scene.narration, ctx.duration_ms);
    let _ = write!(
        c.out,
        r#"<text x="540" y="1862" font-family="{}" font-size="32" font-weight="500" fill="{INK2}" text-anchor="middle">{}</text>"#,
        font(ctx.lang),
        esc(ctx.site)
    );
    c.out.push_str("</svg>");
    c.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Diagram;

    fn scene(kind: &str) -> Scene {
        let items = (0..4)
            .map(|i| DiagramItem {
                label: format!("Label <{i}>"),
                detail: "A detail that is long enough to wrap onto another line".into(),
                value: if i == 0 {
                    "42%".into()
                } else {
                    format!("{i}x")
                },
                side: if i % 2 == 0 {
                    "left".into()
                } else {
                    "right".into()
                },
            })
            .collect();
        Scene {
            narration: "First sentence here. Second sentence follows!".into(),
            diagram: Diagram {
                kind: kind.into(),
                heading: "Heading & more".into(),
                left: "Before".into(),
                right: "After".into(),
                items,
            },
            duration_ms: 8000,
        }
    }

    #[test]
    fn every_kind_renders_valid_svg_in_both_modes() {
        for kind in KINDS {
            let ctx = Ctx {
                index: 1,
                count: 5,
                duration_ms: 8000,
                lang: "en",
                site: "blog.dev",
            };
            for mode in [Mode::Animated, Mode::At(0), Mode::At(3000), Mode::At(8000)] {
                let svg = render(&scene(kind), &ctx, mode);
                resvg::usvg::Tree::from_str(
                    &svg,
                    &resvg::usvg::Options::default(),
                    &resvg::usvg::Resolvers::default(),
                )
                .unwrap_or_else(|e| panic!("{kind} {mode:?}: {e}"));
                assert!(
                    svg.contains("Label &lt;") || kind == "title" || kind == "quote",
                    "{kind}"
                );
                assert!(!svg.contains("<0>"));
            }
        }
    }

    #[test]
    fn frozen_frames_follow_the_timeline() {
        let ctx = Ctx {
            index: 0,
            count: 3,
            duration_ms: 8000,
            lang: "en",
            site: "blog.dev",
        };
        let start = render(&scene("list"), &ctx, Mode::At(0));
        let end = render(&scene("list"), &ctx, Mode::At(7999));
        assert!(start.contains(r#"opacity="0.000""#));
        assert!(!end.contains(r#"opacity="0.000""#));
        assert!(start.contains("First sentence here.") && !start.contains("Second sentence"));
        assert!(end.contains("Second sentence follows!") && !end.contains("First sentence here."));
        assert!(render(&scene("list"), &ctx, Mode::Animated).contains("animation-delay"));
    }

    #[test]
    fn subtitle_timing_covers_the_scene() {
        let t = subtitle_timing("One. Two two two two.", "en", 1000);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].1, 0);
        assert_eq!(t[1].1 + t[1].2, 1000);
        assert_eq!(percent("42%"), Some(0.42));
        assert_eq!(percent("3x"), None);
    }
}
