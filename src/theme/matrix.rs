//! Green terminal rain: falling columns of mirrored glyphs with a bright
//! head, a fading green trail and a compact auth terminal over them.
//!
//! Everything is drawn from the built-in 5x7 font and original half-width
//! katakana strokes; no external font or artwork is loaded. Clicks send a
//! short ring of brightness through the nearby columns. Interaction is
//! cosmetic and never affects authentication.

use super::{Env, Opts, Spec, Theme, need, num};
use crate::args::parse_color;
use crate::font;
use crate::render::{Canvas, Rect, hash2, mix, rgb, scale, sd_segment, text_width, unit};
use crate::ui::{Phase, Ui};

const BLACK: u32 = 0xff00_0000;
const WHITE: u32 = 0xffff_ffff;
const DEFAULT_GREEN: u32 = 0x00ff41;
const DENIED: u32 = 0xffff_3b30;
const CAUTION: u32 = 0xffff_cc33;
const PULSE_MS: u64 = 700;
const RABBIT_MS: u64 = 3600;
const RABBIT_W: i32 = 48;
const RABBIT_H: i32 = 32;

fn rabbit_ellipse(px: f32, py: f32, cx: f32, cy: f32, rx: f32, ry: f32, deg: f32) -> f32 {
    let a = deg.to_radians();
    let (s, c) = (a.sin(), a.cos());
    let dx = px - cx;
    let dy = py - cy;
    let x = dx * c + dy * s;
    let y = -dx * s + dy * c;
    let k0 = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
    let k1 = ((x / (rx * rx)).powi(2) + (y / (ry * ry)).powi(2)).sqrt();
    if k1 <= 1e-6 {
        -rx.min(ry)
    } else {
        k0 * (k0 - 1.0) / k1
    }
}

fn rabbit_capsule(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    sd_segment(px, py, ax, ay, bx, by) - r
}

// A leaping white rabbit in profile, built from anti-aliased signed-distance
// shapes: long swept-back ears with cut-out inner lines, an almond eye, a
// pointed muzzle, haunch, tail and two alternating running leg poses. This is
// a stylised take on the white-rabbit tattoo from the film.
fn rabbit_sd(px: f32, py: f32, frame: usize) -> f32 {
    let mut d = rabbit_ellipse(px, py, 21.5, 19.2, 11.2, 6.1, -7.0)
        .min(rabbit_ellipse(px, py, 16.8, 20.4, 7.6, 5.8, -4.0))
        .min(rabbit_ellipse(px, py, 29.8, 17.2, 6.8, 5.4, 16.0))
        .min(rabbit_ellipse(px, py, 36.0, 11.8, 5.8, 4.9, 7.0))
        .min(rabbit_ellipse(px, py, 41.2, 13.1, 2.7, 1.75, 14.0))
        .min(rabbit_ellipse(px, py, 9.2, 14.4, 2.6, 2.3, -12.0))
        .min(rabbit_ellipse(px, py, 30.4, 4.7, 1.55, 6.2, -31.0))
        .min(rabbit_ellipse(px, py, 25.8, 5.9, 1.38, 5.4, -55.0));
    if frame == 0 {
        d = d
            .min(rabbit_capsule(px, py, 17.5, 21.5, 10.8, 26.8, 2.25))
            .min(rabbit_capsule(px, py, 10.8, 26.8, 3.6, 27.8, 1.25))
            .min(rabbit_capsule(px, py, 31.0, 20.0, 37.6, 24.0, 1.55))
            .min(rabbit_capsule(px, py, 37.6, 24.0, 43.6, 25.3, 1.0))
            .min(rabbit_capsule(px, py, 30.0, 21.0, 35.5, 26.8, 1.35))
            .min(rabbit_capsule(px, py, 35.5, 26.8, 39.6, 28.2, 0.9));
    } else {
        d = d
            .min(rabbit_capsule(px, py, 17.5, 21.5, 13.1, 27.1, 2.15))
            .min(rabbit_capsule(px, py, 13.1, 27.1, 7.0, 28.6, 1.2))
            .min(rabbit_capsule(px, py, 31.0, 20.0, 37.5, 22.9, 1.55))
            .min(rabbit_capsule(px, py, 37.5, 22.9, 43.0, 23.6, 1.0))
            .min(rabbit_capsule(px, py, 30.0, 21.0, 35.0, 25.9, 1.35))
            .min(rabbit_capsule(px, py, 35.0, 25.9, 38.9, 27.6, 0.9));
    }
    // inner ear cuts, eye and nostril
    d = d
        .max(-rabbit_ellipse(px, py, 30.7, 5.1, 0.55, 4.25, -31.0))
        .max(-rabbit_ellipse(px, py, 26.1, 6.3, 0.45, 3.65, -55.0))
        .max(-rabbit_ellipse(px, py, 37.6, 10.7, 1.05, 0.62, -10.0))
        .max(-rabbit_ellipse(px, py, 42.5, 12.6, 0.32, 0.24, 0.0));
    d
}

fn rabbit_pose(mon: Rect, elapsed: u64) -> (i32, i32, i32, usize) {
    let cell = (mon.h.max(1) / 160).clamp(3, 10);
    let w = RABBIT_W * cell;
    let h = RABBIT_H * cell;
    let p = (elapsed.min(RABBIT_MS) as f32 / RABBIT_MS as f32).clamp(0.0, 1.0);
    let x = mon.x - w / 2 + (p * (mon.w + w) as f32) as i32;
    let hop =
        ((elapsed as f32 / 360.0 * std::f32::consts::TAU).sin().abs() * 3.0 * cell as f32) as i32;
    let ground = mon.y + mon.h * 72 / 100;
    let y = ground - h - hop;
    let frame = ((elapsed / 120) % 2) as usize;
    (x, y, cell, frame)
}

fn rabbit_bounds(mon: Rect, elapsed: u64) -> Rect {
    let (x, y, cell, _) = rabbit_pose(mon, elapsed);
    Rect::new(x, y, RABBIT_W * cell, RABBIT_H * cell).intersect(&mon)
}

fn draw_rabbit(c: &mut Canvas, mon: Rect, elapsed: u64) {
    let (x, y, cell, frame) = rabbit_pose(mon, elapsed);
    let bbox = Rect::new(x, y, RABBIT_W * cell, RABBIT_H * cell).intersect(&mon);
    if bbox.is_empty() {
        return;
    }
    let cell_f = cell as f32;
    let xf = x as f32;
    let yf = y as f32;
    c.fill_sdf(bbox, WHITE, |sx, sy| {
        let ux = (sx - xf) / cell_f;
        let uy = (sy - yf) / cell_f;
        rabbit_sd(ux, uy, frame) * cell_f
    });
}

const KANA: &[char] = &[
    'ｦ', 'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ', 'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾂ', 'ﾃ',
    'ﾄ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾉ', 'ﾊ', 'ﾋ', 'ﾌ', 'ﾍ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ', 'ﾕ', 'ﾖ',
    'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ', 'ﾛ', 'ﾜ', 'ﾝ', 'ﾞ', 'ﾟ',
];
const SYMBOLS: &[char] = &['+', '-', '*', '/', '<', '>', '=', ':', '?', '#'];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatrixOpts {
    pub color: u32,
    pub fps: u32,
    pub speed: f32,
    pub density: u32,
}

impl Default for MatrixOpts {
    fn default() -> Self {
        MatrixOpts {
            color: DEFAULT_GREEN,
            fps: 30,
            speed: 1.0,
            density: 75,
        }
    }
}

pub fn parse(opts: &Opts) -> Result<Box<dyn Spec>, String> {
    parse_opts(opts).map(|o| Box::new(o) as Box<dyn Spec>)
}

fn parse_opts(opts: &Opts) -> Result<MatrixOpts, String> {
    let mut o = MatrixOpts::default();
    for &(k, v) in opts {
        match k {
            "color" => o.color = parse_color(need(k, v)?)?,
            "fps" => o.fps = num::<u32>(k, v)?.clamp(1, 60),
            "speed" => {
                let s = num::<f32>(k, v)?;
                if !s.is_finite() || s <= 0.0 {
                    return Err(format!("option {k}: must be a positive number"));
                }
                o.speed = s.clamp(0.1, 8.0);
            }
            "density" => o.density = num::<u32>(k, v)?.min(100),
            _ => return Err(format!("-bg matrix: unknown option {k}")),
        }
    }
    Ok(o)
}

impl Spec for MatrixOpts {
    fn build(&self, env: &Env) -> Result<Box<dyn Theme>, String> {
        Ok(Box::new(Matrix::new(*self, env.monitors, env.seed)))
    }
}

#[derive(Clone, Copy)]
struct Pulse {
    x: i32,
    y: i32,
    t0: u64,
}

#[derive(Clone, Copy)]
struct Column {
    x: i32,
    seed: u64,
    trail: i32,
    gap: f32,
    rate: f32,
    offset: u64,
    glyph_ms: u64,
    enabled: bool,
}

impl Column {
    fn head_at(&self, rows: i32, t: u64) -> i32 {
        let total = (rows as f32 + 2.0 * self.trail as f32 + self.gap).max(1.0);
        let adv = ((t + self.offset) as f64 * self.rate as f64 / 1000.0) % total as f64;
        (adv - self.trail as f64 - 1.0).floor() as i32
    }

    fn epoch_at(&self, t: u64) -> u64 {
        (t + self.offset) / self.glyph_ms.max(1)
    }
}

struct Panel {
    mon: Rect,
    scale: i32,
    cell_w: i32,
    cell_h: i32,
    rows: i32,
    cols: Vec<Column>,
    auth_r: Rect,
    base: u32,
}

impl Panel {
    fn new(mon: Rect, seed: u64, density: u32, speed: f32, base: u32) -> Panel {
        let scale = (mon.h.max(1) / 360).clamp(1, 5);
        let cell_w = (6 * scale).max(1);
        let cell_h = (9 * scale).max(1);
        let rows = (mon.h.max(0) / cell_h).max(1);
        let ncols = (mon.w.max(0) / cell_w).max(1);
        let spare = (mon.w - ncols * cell_w).max(0);
        let start_x = mon.x + spare / 2;

        let mut rnd = seed;
        let mut next = move || {
            rnd = hash2(rnd, 0x9e37_79b9_7f4a_7c15);
            rnd
        };

        let mut cols = Vec::with_capacity(ncols as usize);
        for i in 0..ncols {
            let s = next();
            let enabled = density > 0 && (density >= 100 || unit(s) * 100.0 < density as f32);
            let trail = (((rows as f32) * (0.20 + 0.45 * unit(next()))).round() as i32)
                .clamp(3, rows.max(3));
            let rate = (3.0 + 7.0 * unit(next())) * speed;
            let gap = 2.0 + 14.0 * unit(next());
            let glyph_ms = 130 + next() % 170;
            let total = rows as f32 + 2.0 * trail as f32 + gap;
            let offset = (unit(next()) * total / rate.max(0.01) * 1000.0) as u64;
            cols.push(Column {
                x: start_x + i * cell_w,
                seed: s,
                trail,
                gap,
                rate,
                offset,
                glyph_ms,
                enabled,
            });
        }

        let pad = 2 * scale;
        let max_w = (mon.w - 2 * pad).max(0);
        let max_h = (mon.h - 2 * pad).max(0);
        let w = (150 * scale).min(max_w);
        let h = (49 * scale).min(max_h);
        let x = mon.x + (mon.w - w) / 2;
        let y = mon.y + ((mon.h - h) as f32 * 0.55) as i32;
        let auth_r = Rect::new(x, y, w, h);

        Panel {
            mon,
            scale,
            cell_w,
            cell_h,
            rows,
            cols,
            auth_r,
            base,
        }
    }

    fn visible_range(&self, col: &Column, head: i32) -> Option<(i32, i32)> {
        let r0 = (head - col.trail + 1).max(0);
        let r1 = head.min(self.rows - 1);
        (r0 <= r1).then_some((r0, r1))
    }

    fn strip(&self, col: &Column, head: i32) -> Option<Rect> {
        let (r0, r1) = self.visible_range(col, head)?;
        Some(Rect::new(
            col.x,
            self.mon.y + r0 * self.cell_h,
            self.cell_w,
            (r1 - r0 + 1) * self.cell_h,
        ))
    }

    fn pulse_max(&self) -> f32 {
        PULSE_MS as f32 * 0.18 * self.scale as f32 + self.cell_w as f32
    }

    fn pulse_boost(&self, pulse: Option<(i32, i32, u64)>, t: u64, col: &Column, row: i32) -> f32 {
        let Some((px, py, t0)) = pulse else {
            return 0.0;
        };
        let age = t.saturating_sub(t0);
        if age >= PULSE_MS {
            return 0.0;
        }
        let cx = col.x as f32 + self.cell_w as f32 * 0.5;
        let cy = self.mon.y as f32 + (row as f32 + 0.5) * self.cell_h as f32;
        let radius = age as f32 * 0.18 * self.scale as f32;
        let width = 4.0 * self.cell_h as f32;
        let d = ((cx - px as f32).powi(2) + (cy - py as f32).powi(2)).sqrt();
        let ring = (1.0 - (d - radius).abs() / width.max(1.0)).max(0.0);
        let fade = 1.0 - age as f32 / PULSE_MS as f32;
        ring * fade * 0.85
    }

    fn glyph_rows(&self, col: &Column, row: i32, epoch: u64) -> Option<[u8; 7]> {
        let h = hash2(
            col.seed,
            ((row as u64) << 16) ^ epoch.wrapping_mul(0x9e37_79b9),
        );
        let n = (h % 96) as u32;
        let ch = match n {
            0..=7 => (b'0' + n as u8) as char,
            8..=31 => (b'A' + (n - 8) as u8) as char,
            32..=39 => SYMBOLS[(n - 32) as usize % SYMBOLS.len()],
            _ => KANA[((n - 40) as usize) % KANA.len()],
        };
        let mut rows = font::glyph(ch)?;
        if h & 4 != 0 {
            for r in &mut rows {
                *r = mirror5(*r);
            }
        }
        Some(rows)
    }

    fn paint_col(
        &self,
        c: &mut Canvas,
        col: &Column,
        t: u64,
        clear: Rect,
        pulse: Option<(i32, i32, u64)>,
    ) {
        let base = self.base;
        c.fill_rect(clear, BLACK);
        let head = col.head_at(self.rows, t);
        let Some((r0, r1)) = self.visible_range(col, head) else {
            return;
        };
        let epoch = col.epoch_at(t);
        let gy = (self.cell_h - 7 * self.scale) / 2;
        for row in r0..=r1 {
            let d = head - row;
            let f = 1.0 - d as f32 / col.trail.max(1) as f32;
            let jitter = 0.82 + 0.18 * unit(hash2(col.seed ^ 0x51ed, row as u64));
            let boost = self.pulse_boost(pulse, t, col, row);
            let inten = (f.max(0.0).powf(1.5) * jitter + boost).clamp(0.0, 1.0);
            let colr = if d == 0 {
                mix(mix(BLACK, base, inten.max(0.75)), WHITE, 0.82)
            } else if d == 1 {
                mix(mix(BLACK, base, inten), WHITE, 0.35)
            } else {
                mix(BLACK, base, inten)
            };
            if let Some(rows) = self.glyph_rows(col, row, epoch) {
                c.glyph(
                    col.x,
                    self.mon.y + row * self.cell_h + gy,
                    &rows,
                    self.scale,
                    self.scale,
                    colr,
                );
            }
        }
    }

    fn draw_all(&mut self, c: &mut Canvas, t: u64, pulse: Option<(i32, i32, u64)>) {
        c.fill_rect(self.mon, BLACK);
        for col in &self.cols {
            if !col.enabled {
                continue;
            }
            let head = col.head_at(self.rows, t);
            if let Some(strip) = self.strip(col, head) {
                self.paint_col(c, col, t, strip, pulse);
            }
        }
    }

    fn advance(
        &mut self,
        c: &mut Canvas,
        prev_t: u64,
        t: u64,
        dmg: &mut Vec<Rect>,
        pulse: Option<(i32, i32, u64)>,
        prev_pulse: Option<(i32, i32, u64)>,
    ) {
        let max_r = self.pulse_max();
        let near = |col: &Column, p: Option<(i32, i32, u64)>| {
            p.is_some_and(|(px, _, _)| ((col.x + self.cell_w / 2 - px).abs() as f32) <= max_r)
        };
        for col in &self.cols {
            if !col.enabled {
                continue;
            }
            let old_head = col.head_at(self.rows, prev_t);
            let new_head = col.head_at(self.rows, t);
            let changed = old_head != new_head
                || col.epoch_at(prev_t) != col.epoch_at(t)
                || near(col, pulse)
                || near(col, prev_pulse);
            if !changed {
                continue;
            }
            let clear = match (self.strip(col, old_head), self.strip(col, new_head)) {
                (Some(a), Some(b)) => a.union(&b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => continue,
            }
            .intersect(&self.mon);
            if clear.is_empty() {
                continue;
            }
            self.paint_col(c, col, t, clear, pulse);
            dmg.push(clear);
        }
    }

    fn draw_auth(&self, c: &mut Canvas, t: u64, ui: &Ui) {
        let base = self.base;
        let r = self.auth_r;
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let s = self.scale.max(1);
        let p = (2 * s).max(2);
        let denied = ui.denied(t);
        let accent = if denied { DENIED } else { base };

        c.fill_rect(r, scale(BLACK, 0.86));
        let border = if denied {
            DENIED
        } else {
            mix(BLACK, base, 0.55)
        };
        let b = s.max(1);
        c.fill_rect(Rect::new(r.x, r.y, r.w, b), border);
        c.fill_rect(Rect::new(r.x, r.bottom() - b, r.w, b), border);
        c.fill_rect(Rect::new(r.x, r.y, b, r.h), border);
        c.fill_rect(Rect::new(r.right() - b, r.y, b, r.h), border);

        let inner_x = r.x + p * 2;
        let inner_w = (r.w - p * 4).max(0);
        let mut y = r.y + p;

        c.text(inner_x, y, "ACCESS TERMINAL", s, s, accent);
        y += 7 * s + p;
        if inner_w > 0 {
            c.fill_rect(
                Rect::new(inner_x, y - p / 2, inner_w, (s / 2).max(1)),
                mix(BLACK, base, 0.30),
            );
        }

        let (status, scol) = if denied {
            (
                "ACCESS DENIED",
                if (t / 250).is_multiple_of(2) {
                    DENIED
                } else {
                    mix(BLACK, DENIED, 0.55)
                },
            )
        } else {
            match ui.phase {
                Phase::Checking => ("VERIFYING", mix(base, WHITE, 0.45)),
                Phase::Typing => ("ACCESS CODE", mix(base, WHITE, 0.55)),
                _ => ("ENTER ACCESS CODE", base),
            }
        };
        let w = c.text(inner_x, y, status, s, s, scol);
        if ui.phase == Phase::Idle
            && !denied
            && (t / 530).is_multiple_of(2)
            && inner_x + w + 6 * s <= r.right() - p * 2
        {
            c.fill_rect(Rect::new(inner_x + w + 2 * s, y, 4 * s, 7 * s), scol);
        }
        y += 7 * s + p;

        let avail = (r.right() - p * 2 - inner_x).max(0);
        match ui.phase {
            Phase::Typing if !denied => {
                let bw = 4 * s;
                let gap = 2 * s;
                let max = ((avail + gap) / (bw + gap)).max(1) as usize;
                let n = ui.len.min(max);
                for i in 0..n {
                    c.fill_rect(
                        Rect::new(inner_x + i as i32 * (bw + gap), y, bw, 7 * s),
                        base,
                    );
                }
                if n < max && (t / 530).is_multiple_of(2) {
                    c.fill_rect(
                        Rect::new(inner_x + n as i32 * (bw + gap), y, bw, 7 * s),
                        mix(base, WHITE, 0.60),
                    );
                }
            }
            Phase::Checking if !denied && avail > 0 => {
                let n = 10.min((avail / (2 * s).max(1)).max(1) as usize);
                let seg = (avail / n as i32).max(1);
                let k = (t / 80) as i32 % n as i32;
                for i in 0..n as i32 {
                    let col = if i == k {
                        WHITE
                    } else {
                        mix(BLACK, base, if i < k { 0.75 } else { 0.25 })
                    };
                    c.fill_rect(
                        Rect::new(inner_x + i * seg, y, (seg - s).max(1), 4 * s),
                        col,
                    );
                }
            }
            _ => {}
        }
        y += 7 * s + p;

        let mut bottom = r.bottom() - p;
        if ui.caps {
            let hc = 7 * s + p / 2;
            let sy = bottom - hc;
            if sy >= y && inner_w > 0 {
                let strip = Rect::new(inner_x, sy, inner_w, hc);
                c.fill_rect(strip, CAUTION);
                let label = if text_width("CAPS LOCK ON", s) + p <= inner_w {
                    "CAPS LOCK ON"
                } else {
                    "CAPS"
                };
                c.text(inner_x + p / 2, sy + p / 4, label, s, s, BLACK);
                bottom = sy - p / 2;
            }
        }

        if let Some(msg) = &ui.message {
            let per = ((inner_w / (6 * s)).max(4)) as usize;
            let mut line = String::new();
            let mut lines = Vec::new();
            for word in msg.split_whitespace() {
                let wl = word.chars().count();
                let ll = line.chars().count();
                if !line.is_empty() && ll + 1 + wl > per {
                    lines.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            lines.push(line);
            for l in lines.iter().take(3) {
                if y + 7 * s > bottom {
                    break;
                }
                c.text(inner_x, y, l, s, s, mix(base, WHITE, 0.30));
                y += 10 * s;
            }
        }
    }
}

fn mirror5(row: u8) -> u8 {
    ((row & 1) << 4) | ((row & 2) << 2) | (row & 4) | ((row & 8) >> 2) | ((row & 16) >> 4)
}

pub struct Matrix {
    opts: MatrixOpts,
    panels: Vec<Panel>,
    last_frame: u64,
    last_t: Option<u64>,
    last_pulse: Option<(i32, i32, u64)>,
    auth_shown: u64,
    last_keys: u64,
    last_morpheus: u64,
    rabbit_start: Option<u64>,
    pulse: Option<Pulse>,
    press: Option<(i32, i32, u64)>,
}

impl Matrix {
    pub fn new(opts: MatrixOpts, monitors: &[Rect], seed: u64) -> Self {
        let base = rgb(opts.color);
        let panels = monitors
            .iter()
            .enumerate()
            .map(|(i, m)| Panel::new(*m, hash2(seed, i as u64), opts.density, opts.speed, base))
            .collect();
        Matrix {
            opts,
            panels,
            last_frame: 0,
            last_t: None,
            last_pulse: None,
            auth_shown: u64::MAX,
            last_keys: 0,
            last_morpheus: 0,
            rabbit_start: None,
            pulse: None,
            press: None,
        }
    }

    pub fn frame_ms(&self) -> u64 {
        1000 / self.opts.fps.max(1) as u64
    }

    fn start_rabbit(&mut self, c: &mut Canvas, t: u64, dmg: &mut Vec<Rect>) {
        self.rabbit_start = Some(t);
        self.pulse = None;
        self.last_frame = t;
        self.last_t = Some(t);
        self.auth_shown = u64::MAX;
        for p in &self.panels {
            c.fill_rect(p.mon, BLACK);
        }
        for p in &self.panels {
            draw_rabbit(c, p.mon, 0);
            dmg.push(p.mon);
        }
    }
}

impl Theme for Matrix {
    fn draw_all(&mut self, c: &mut Canvas, t: u64, ui: &Ui) {
        if self.pulse.is_some_and(|p| t >= p.t0 + PULSE_MS) {
            self.pulse = None;
        }
        let now_pulse = self.pulse.map(|p| (p.x, p.y, p.t0));
        for p in &mut self.panels {
            p.draw_all(c, t, now_pulse);
        }
        self.last_frame = t;
        self.last_t = Some(t);
        self.last_pulse = now_pulse;
        self.auth_shown = u64::MAX;
        self.last_keys = ui.keypresses;
        let mut d = Vec::new();
        self.tick(c, t, ui, &mut d);
    }

    fn tick(&mut self, c: &mut Canvas, t: u64, ui: &Ui, dmg: &mut Vec<Rect>) -> Option<u64> {
        if self.pulse.is_some_and(|p| t >= p.t0 + PULSE_MS) {
            self.pulse = None;
        }
        if ui.morpheus != self.last_morpheus {
            self.last_morpheus = ui.morpheus;
            self.start_rabbit(c, t, dmg);
        }
        let fm = self.frame_ms();
        if let Some(start) = self.rabbit_start {
            let elapsed = t.saturating_sub(start);
            if elapsed >= RABBIT_MS {
                self.rabbit_start = None;
                let now_pulse = self.pulse.map(|p| (p.x, p.y, p.t0));
                for p in &mut self.panels {
                    p.draw_all(c, t, now_pulse);
                    dmg.push(p.mon);
                }
                self.last_frame = t;
                self.last_t = Some(t);
                self.last_pulse = now_pulse;
                self.auth_shown = u64::MAX;
                self.last_keys = ui.keypresses;
                return Some(t + fm);
            }
            let prev_t = self.last_t.unwrap_or(start);
            if t != prev_t {
                let prev_elapsed = prev_t.saturating_sub(start);
                for p in &self.panels {
                    let old = rabbit_bounds(p.mon, prev_elapsed);
                    if !old.is_empty() {
                        c.fill_rect(old, BLACK);
                        dmg.push(old);
                    }
                }
                for p in &self.panels {
                    draw_rabbit(c, p.mon, elapsed);
                    let new = rabbit_bounds(p.mon, elapsed);
                    if !new.is_empty() {
                        dmg.push(new);
                    }
                }
                self.last_t = Some(t);
                self.last_frame = t;
            }
            self.last_keys = ui.keypresses;
            return Some(t + fm.clamp(1, 33));
        }
        let now_pulse = self.pulse.map(|p| (p.x, p.y, p.t0));
        let frame = t + 1 >= self.last_frame + fm;
        if frame {
            let stalled = t >= self.last_frame + 2 * fm;
            if stalled {
                for p in &mut self.panels {
                    p.draw_all(c, t, now_pulse);
                    dmg.push(p.mon);
                }
            } else {
                let prev_t = self.last_t.unwrap_or(t);
                for p in &mut self.panels {
                    p.advance(c, prev_t, t, dmg, now_pulse, self.last_pulse);
                }
            }
            self.last_t = Some(t);
            self.last_frame = if stalled { t } else { self.last_frame + fm };
            self.last_pulse = now_pulse;
        }

        self.last_keys = ui.keypresses;

        let key = if ui.keypresses == 0 {
            u64::MAX
        } else {
            match ui.phase {
                Phase::Idle | Phase::Typing => t / 530,
                Phase::Checking => t / 80,
                Phase::Denied => t / 250,
            }
        };
        if key != self.auth_shown {
            self.auth_shown = key;
            dmg.extend(self.overlay_rects());
        }
        Some(self.last_frame + fm)
    }

    fn overlay_rects(&self) -> Vec<Rect> {
        self.panels.iter().map(|p| p.auth_r).collect()
    }

    fn overlay(&self, c: &mut Canvas, t: u64, ui: &Ui) {
        if self.rabbit_start.is_some() || ui.keypresses == 0 {
            return;
        }
        let clip = c.clip();
        for p in &self.panels {
            if !p.auth_r.is_empty() && p.auth_r.overlaps(&clip) {
                p.draw_auth(c, t, ui);
            }
        }
    }

    fn press(&mut self, x: i32, y: i32, t: u64) {
        self.press = Some((x, y, t));
    }

    fn release(&mut self, x: i32, y: i32, t: u64) {
        let Some((px, py, t0)) = self.press.take() else {
            return;
        };
        if t.saturating_sub(t0) <= 500 && (x - px).abs() <= 24 && (y - py).abs() <= 24 {
            self.pulse = Some(Pulse { x, y, t0: t });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options() {
        let o = parse_opts(&[
            ("color", Some("#00ff00")),
            ("fps", Some("90")),
            ("speed", Some("0.05")),
            ("density", Some("200")),
        ])
        .unwrap();
        assert_eq!(o.color, 0x00ff00);
        assert_eq!(o.fps, 60);
        assert_eq!(o.speed, 0.1);
        assert_eq!(o.density, 100);
        assert!(parse_opts(&[("speed", Some("0"))]).is_err());
        assert!(parse_opts(&[("speed", Some("NaN"))]).is_err());
        assert!(parse_opts(&[("color", Some("pink"))]).is_err());
        assert!(parse_opts(&[("bogus", None)]).is_err());
    }

    #[test]
    fn frames_keep_cadence() {
        let mon = Rect::new(0, 0, 640, 400);
        let mut m = Matrix::new(MatrixOpts::default(), &[mon], 1);
        let mut c = Canvas::new(mon, BLACK);
        let ui = Ui::new();
        m.draw_all(&mut c, 1000, &ui);
        let mut d = Vec::new();
        let next = m.tick(&mut c, 1035, &ui, &mut d).unwrap();
        assert_eq!(next, 1000 + 2 * m.frame_ms());
        let next = m.tick(&mut c, 5000, &ui, &mut d).unwrap();
        assert_eq!(next, 5000 + m.frame_ms());
    }

    #[test]
    fn rain_animates_and_mutates_glyphs() {
        let mon = Rect::new(0, 0, 640, 400);
        let opts = MatrixOpts {
            density: 100,
            ..MatrixOpts::default()
        };
        let mut m = Matrix::new(opts, &[mon], 7);
        let mut c = Canvas::new(mon, BLACK);
        let ui = Ui::new();
        m.draw_all(&mut c, 0, &ui);
        assert!(c.px.iter().any(|&px| px != BLACK));
        let mut moved = false;
        let mut d = Vec::new();
        for t in (40..1000).step_by(40) {
            m.tick(&mut c, t, &ui, &mut d);
            if !d.is_empty() {
                moved = true;
                break;
            }
        }
        assert!(moved);
    }

    #[test]
    fn auth_overlay_feedback() {
        let mon = Rect::new(0, 0, 640, 400);
        let mut m = Matrix::new(MatrixOpts::default(), &[mon], 3);
        let mut c = Canvas::new(mon, BLACK);
        let mut ui = Ui::new();
        m.draw_all(&mut c, 0, &ui);
        assert!(!m.overlay_rects()[0].is_empty());
        let ar = m.panels[0].auth_r;

        // the auth terminal is hidden until the first key press
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 40_000, &ui);
        assert!(o.px.iter().all(|&px| px == BLACK));

        ui.keypresses = 1;
        ui.phase = Phase::Typing;
        ui.len = 1;
        let mut o = Canvas::new(mon, BLACK);
        o.copy_from(&c);
        m.overlay(&mut o, 40_000, &ui);
        assert!(o.px.iter().any(|&px| px != BLACK));

        ui.caps = true;
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 40_000, &ui);
        assert!(o.px.contains(&CAUTION));

        ui.caps = false;
        ui.phase = Phase::Denied;
        ui.denied_until = 41_000;
        ui.message = Some("Place your finger on the reader ".repeat(5));
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 40_000, &ui);
        assert!(o.px.contains(&DENIED));

        ui.phase = Phase::Typing;
        ui.len = 12;
        ui.message = None;
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 40_000, &ui);
        ui.phase = Phase::Checking;
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 40_000, &ui);
        assert!(o.px.iter().any(|&px| px != BLACK));
    }

    #[test]
    fn clicks_make_a_pulse() {
        let mon = Rect::new(0, 0, 640, 400);
        let opts = MatrixOpts {
            density: 100,
            ..MatrixOpts::default()
        };
        let mut m = Matrix::new(opts, &[mon], 5);
        let mut c = Canvas::new(mon, BLACK);
        let ui = Ui::new();
        m.draw_all(&mut c, 100, &ui);
        m.press(320, 200, 200);
        m.release(320, 200, 240);
        assert!(m.pulse.is_some());
        let mut d = Vec::new();
        m.tick(&mut c, 274, &ui, &mut d);
        assert!(!d.is_empty());
        m.tick(&mut c, 240 + PULSE_MS, &ui, &mut d);
        assert!(m.pulse.is_none());
    }

    #[test]
    fn morpheus_rabbit_blanks_screen_and_resumes() {
        let mon = Rect::new(0, 0, 640, 400);
        let opts = MatrixOpts {
            density: 100,
            ..MatrixOpts::default()
        };
        let mut m = Matrix::new(opts, &[mon], 9);
        let mut c = Canvas::new(mon, BLACK);
        let mut ui = Ui::new();
        m.draw_all(&mut c, 0, &ui);

        ui.keypresses = 8;
        ui.len = 8;
        ui.phase = Phase::Typing;
        ui.morpheus = 1;
        let mut d = Vec::new();
        m.tick(&mut c, 100, &ui, &mut d);
        assert!(m.rabbit_start.is_some());
        assert!(rabbit_bounds(mon, 500).w >= 100, "rabbit is larger");
        let lit = c.px.iter().filter(|&&px| px != BLACK).count();
        assert!(lit > 0, "rabbit is visible");
        assert!(c.px.iter().all(|&px| {
            px == BLACK
                || ((px >> 16 & 0xff) == (px >> 8 & 0xff) && (px >> 8 & 0xff) == (px & 0xff))
        }));

        // the auth terminal stays hidden while the rabbit runs
        let ar = m.panels[0].auth_r;
        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 200, &ui);
        assert!(o.px.iter().all(|&px| px == BLACK));

        m.tick(&mut c, 600, &ui, &mut d);
        assert!(!d.is_empty());
        m.tick(&mut c, 100 + RABBIT_MS, &ui, &mut d);
        assert!(m.rabbit_start.is_none());
        assert!(c.px.iter().any(|&px| px != BLACK && px != WHITE));

        let mut o = Canvas::new(ar, BLACK);
        m.overlay(&mut o, 100 + RABBIT_MS, &ui);
        assert!(o.px.iter().any(|&px| px != BLACK));
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    use crate::render::hash2;

    #[test]
    fn random_input_never_panics() {
        let sizes = [
            (1, 1),
            (7, 300),
            (300, 7),
            (64, 48),
            (160, 100),
            (641, 479),
            (1280, 720),
            (2560, 360),
        ];
        for (n, (w, h)) in sizes.into_iter().enumerate() {
            let mons = [
                Rect::new(0, 0, w, h),
                Rect::new(w, 3, h.min(400), w.min(300)),
            ];
            let full = mons[0].union(&mons[1]);
            let opts = MatrixOpts {
                density: 100,
                ..MatrixOpts::default()
            };
            let mut m = Matrix::new(opts, &mons, n as u64);
            let mut c = Canvas::new(full, BLACK);
            let mut ui = Ui::new();
            let mut d = Vec::new();
            let mut t = 0u64;
            m.draw_all(&mut c, t, &ui);
            for i in 0..400u64 {
                let r = hash2(n as u64, i);
                t += r % 900;
                let x = (r >> 8) as i32 % (full.w + 40) - 20;
                let y = (r >> 24) as i32 % (full.h + 40) - 20;
                match r >> 40 & 7 {
                    0 | 1 => m.press(x, y, t),
                    2 | 3 => m.release(x, y, t),
                    4 => {
                        ui.keypresses += 1;
                        ui.len = (r >> 44) as usize % 300;
                        ui.phase = [Phase::Idle, Phase::Typing, Phase::Checking, Phase::Denied]
                            [(r >> 52) as usize % 4];
                        if r >> 58 & 3 == 0 {
                            ui.morpheus += 1;
                        }
                        ui.denied_until = t + 500;
                        ui.message = (r >> 56 & 1 == 1).then(|| "Place your finger ".repeat(40));
                        ui.caps = r >> 57 & 1 == 1;
                    }
                    _ => {}
                }
                m.tick(&mut c, t, &ui, &mut d);
                for r in m.overlay_rects() {
                    c.set_clip(Some(r));
                    m.overlay(&mut c, t, &ui);
                }
                c.set_clip(None);
                d.clear();
            }
        }
    }
}
