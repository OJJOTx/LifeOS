use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use chrono::NaiveDate;
use lifeos_contracts::WallpaperTheme;

use crate::model::{LayoutKind, Monitor, MonitorLayout, ProjectedView, Rejected, dur};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

struct Palette {
    bg: [u8; 3],
    outer: [u8; 3],
    panel: [u8; 3],
    panel2: [u8; 3],
    line: [u8; 3],
    text: [u8; 3],
    muted: [u8; 3],
    accent: [u8; 3],
    track: [u8; 3],
    warm: [u8; 3],
    dim: [u8; 3],
}

fn palette(theme: WallpaperTheme) -> Palette {
    match theme {
        WallpaperTheme::Midnight => Palette {
            bg: [0x0A, 0x18, 0x22],
            outer: [0x07, 0x10, 0x18],
            panel: [0x10, 0x23, 0x30],
            panel2: [0x14, 0x2A, 0x38],
            line: [0x2A, 0x41, 0x4D],
            text: [0xEF, 0xF5, 0xF2],
            muted: [0xA8, 0xBD, 0xC4],
            accent: [0x72, 0xDF, 0xC1],
            track: [0x29, 0x44, 0x4E],
            warm: [0xEF, 0xC4, 0x8F],
            dim: [0x60, 0x7D, 0x89],
        },
        WallpaperTheme::Paper => Palette {
            bg: [0xE7, 0xE5, 0xDA],
            outer: [0xF1, 0xEE, 0xE4],
            panel: [0xF9, 0xF7, 0xEF],
            panel2: [0xE8, 0xED, 0xE5],
            line: [0xC7, 0xCE, 0xC3],
            text: [0x18, 0x36, 0x2F],
            muted: [0x4F, 0x68, 0x63],
            accent: [0x1D, 0x73, 0x5D],
            track: [0xD4, 0xDD, 0xD2],
            warm: [0x9D, 0x50, 0x2D],
            dim: [0x74, 0x83, 0x79],
        },
    }
}

struct FontPair {
    regular: Option<FontArc>,
    bold: Option<FontArc>,
}

fn load_system_fonts() -> FontPair {
    let load = |candidates: &[&str]| -> Option<FontArc> {
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path)
                && let Ok(font) = FontArc::try_from_vec(bytes)
            {
                return Some(font);
            }
        }
        None
    };
    FontPair {
        regular: load(&[
            r"C:\Windows\Fonts\segoeui.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ]),
        bold: load(&[
            r"C:\Windows\Fonts\segoeuib.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ]),
    }
}

fn make_gradient_bg(w: u32, h: u32, pal: &Palette) -> Vec<u8> {
    let gw = 160u32;
    let gh = 90u32;
    let mut small = vec![0u8; (gw * gh * 3) as usize];
    for y in 0..gh {
        for x in 0..gw {
            let dx = x as f64 / gw as f64 - 0.74;
            let dy = y as f64 / gh as f64 - 0.43;
            let dist = (dx * 0.86).hypot(dy * 0.95);
            let k = (1.0 - dist).max(0.0);
            let idx = ((y * gw + x) * 3) as usize;
            for c in 0..3 {
                let v = (pal.outer[c] as f64) * (1.0 - k) + (pal.bg[c] as f64) * k;
                small[idx + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    // Bilinear upscale to (w, h)
    let mut out = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        let fy = (y as f64 / h as f64) * (gh - 1) as f64;
        let y0 = (fy.floor() as u32).min(gh - 1);
        let y1 = (y0 + 1).min(gh - 1);
        let wy = fy - y0 as f64;
        for x in 0..w {
            let fx = (x as f64 / w as f64) * (gw - 1) as f64;
            let x0 = (fx.floor() as u32).min(gw - 1);
            let x1 = (x0 + 1).min(gw - 1);
            let wx = fx - x0 as f64;

            let i00 = ((y0 * gw + x0) * 3) as usize;
            let i10 = ((y0 * gw + x1) * 3) as usize;
            let i01 = ((y1 * gw + x0) * 3) as usize;
            let i11 = ((y1 * gw + x1) * 3) as usize;
            let dst = ((y * w + x) * 3) as usize;
            for c in 0..3 {
                let top = small[i00 + c] as f64 * (1.0 - wx) + small[i10 + c] as f64 * wx;
                let bot = small[i01 + c] as f64 * (1.0 - wx) + small[i11 + c] as f64 * wx;
                let val = top * (1.0 - wy) + bot * wy;
                out[dst + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

struct Canvas<'a> {
    width: i32,
    height: i32,
    rgb: Vec<u8>,
    pal: &'a Palette,
    scale: f64,
    origin_x: f64,
    origin_y: f64,
    fonts: &'a FontPair,
}

impl<'a> Canvas<'a> {
    fn pt(&self, x: f64, y: f64) -> (i32, i32) {
        (
            (self.origin_x + x * self.scale).round() as i32,
            (self.origin_y + y * self.scale).round() as i32,
        )
    }

    fn blend_pixel(&mut self, px: i32, py: i32, color: [u8; 3], alpha: f32) {
        if px < 0 || py < 0 || px >= self.width || py >= self.height || alpha <= 0.0 {
            return;
        }
        let idx = ((py as usize) * (self.width as usize) + (px as usize)) * 3;
        let a = alpha.clamp(0.0, 1.0);
        for c in 0..3 {
            let bg = self.rgb[idx + c] as f32;
            let fg = color[c] as f32;
            self.rgb[idx + c] = (bg * (1.0 - a) + fg * a).round().clamp(0.0, 255.0) as u8;
        }
    }

    fn fill_rounded_rect(
        &mut self,
        rect: (f64, f64, f64, f64),
        radius: f64,
        fill: [u8; 3],
        outline: Option<[u8; 3]>,
    ) {
        let (x, y, w, h) = rect;
        let (x0, y0) = self.pt(x, y);
        let (x1, y1) = self.pt(x + w, y + h);
        let r = (radius * self.scale).round().max(1.0) as i32;
        let border = (self.scale.round() as i32).max(1);

        let rx0 = x0.max(0);
        let ry0 = y0.max(0);
        let rx1 = x1.min(self.width);
        let ry1 = y1.min(self.height);

        for py in ry0..ry1 {
            for px in rx0..rx1 {
                let dx = if px < x0 + r {
                    x0 + r - px
                } else if px >= x1 - r {
                    px - (x1 - r - 1)
                } else {
                    0
                };
                let dy = if py < y0 + r {
                    y0 + r - py
                } else if py >= y1 - r {
                    py - (y1 - r - 1)
                } else {
                    0
                };
                if dx * dx + dy * dy <= r * r {
                    let on_border = outline.is_some()
                        && (px - x0 < border
                            || x1 - 1 - px < border
                            || py - y0 < border
                            || y1 - 1 - py < border
                            || (dx > 0
                                && dy > 0
                                && dx * dx + dy * dy >= (r - border).max(0).pow(2)));
                    let col = if on_border { outline.unwrap() } else { fill };
                    let idx = ((py as usize) * (self.width as usize) + (px as usize)) * 3;
                    self.rgb[idx..idx + 3].copy_from_slice(&col);
                }
            }
        }
    }

    fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: [u8; 3]) {
        let (ax, ay) = self.pt(x1, y1);
        let (bx, by) = self.pt(x2, y2);
        let thickness = (self.scale.round() as i32).max(1);
        for py in ay.min(by)..=(ay.max(by) + thickness - 1) {
            for px in ax.min(bx)..=bx.max(ax) {
                self.blend_pixel(px, py, color, 1.0);
            }
        }
    }

    fn mark(&mut self, x: f64, y: f64, size: f64, color: [u8; 3]) {
        self.fill_rounded_rect((x, y, size, size), size / 2.0, color, None);
    }

    fn progress(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        aligned_ms: Option<i64>,
        target_ms: Option<i64>,
    ) {
        self.fill_rounded_rect((x, y, w, h), h / 2.0, self.pal.track, None);
        if let (Some(a), Some(t)) = (aligned_ms, target_ms)
            && t > 0
        {
            let frac = (a as f64 / t as f64).clamp(0.0, 1.0);
            if frac > 0.0 {
                let fill_w = (w * frac).max(2.0);
                self.fill_rounded_rect((x, y, fill_w, h), h / 2.0, self.pal.accent, None);
            }
        }
    }

    fn text(
        &mut self,
        pos: (f64, f64),
        s: &str,
        size: f64,
        color: [u8; 3],
        bold: bool,
        align_right: bool,
    ) {
        let (x, y) = pos;
        let px_size = (size * self.scale).round().max(8.0) as f32;
        let font_opt = if bold {
            self.fonts.bold.as_ref().or(self.fonts.regular.as_ref())
        } else {
            self.fonts.regular.as_ref().or(self.fonts.bold.as_ref())
        };
        let (ax, ay) = self.pt(x, y);

        let Some(font) = font_opt else {
            // Deterministic minimal block-glyph fallback for headless CI without TTF files.
            let cell = ((px_size / 8.0).round() as i32).max(1);
            let char_w = 4 * cell;
            let total_w = (s.chars().count() as i32) * char_w;
            let start_x = if align_right { ax - total_w } else { ax };
            for (ci, ch) in s.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let cx = start_x + (ci as i32) * char_w;
                let h_px = (6 * cell).max(2);
                let w_px = (3 * cell).max(1);
                for dy in 0..h_px {
                    for dx in 0..w_px {
                        if (dx + dy + (ch as i32)) % 2 == 0 || dy == 0 || dx == 0 {
                            self.blend_pixel(cx + dx, ay + dy, color, 0.85);
                        }
                    }
                }
            }
            return;
        };

        let scaled = font.as_scaled(PxScale::from(px_size));
        let mut total_advance = 0.0f32;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for ch in s.chars() {
            let gid = scaled.glyph_id(ch);
            if let Some(p) = prev {
                total_advance += scaled.kern(p, gid);
            }
            total_advance += scaled.h_advance(gid);
            prev = Some(gid);
        }

        let start_x = if align_right {
            ax as f32 - total_advance
        } else {
            ax as f32
        };
        let baseline_y = ay as f32 + scaled.ascent();

        let mut cursor_x = start_x;
        let mut prev_g: Option<ab_glyph::GlyphId> = None;
        for ch in s.chars() {
            let gid = scaled.glyph_id(ch);
            if let Some(p) = prev_g {
                cursor_x += scaled.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(
                PxScale::from(px_size),
                ab_glyph::point(cursor_x, baseline_y),
            );
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let px = bounds.min.x as i32 + gx as i32;
                    let py = bounds.min.y as i32 + gy as i32;
                    self.blend_pixel(px, py, color, cov);
                });
            }
            cursor_x += scaled.h_advance(gid);
            prev_g = Some(gid);
        }
    }
}

fn mode_name(mode: &str) -> &'static str {
    match mode {
        "focus" => "Focus session",
        "daily" => "Daily overview",
        "break" => "Break time",
        "review" => "Daily review",
        "rest" => "Rest day",
        "no_plan" => "No plan",
        "offline" => "Disconnected",
        "privacy" => "Privacy mode",
        _ => "LifeOS",
    }
}

fn score_caption(v: &ProjectedView) -> &'static str {
    match v.score.as_ref().map(|s| s.state.as_str()) {
        Some("hidden") | None => "Score hidden",
        Some("in_progress") => "Final review pending",
        Some("insufficient_evidence") => "Insufficient evidence",
        Some("no_plan") => "No score for unplanned day",
        Some("rest_day") => "Rest day · no score",
        Some("complete") => "Plan execution / 100",
        Some("range") => "Plan execution range / 100",
        _ => "Not evaluated",
    }
}

fn health_text(v: &str) -> &'static str {
    match v {
        "available" => "Available",
        "unavailable" => "Unavailable",
        "paused" => "Paused",
        "revoked" => "Revoked",
        "syncing" => "Syncing",
        _ => "Unknown",
    }
}

fn date_label(v: &ProjectedView) -> String {
    let Some(ref d) = v.date else {
        return String::new();
    };
    NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|dt| dt.format("%a, %d %b").to_string().to_uppercase())
        .unwrap_or_else(|_| d.clone())
}

fn format_time_12h(raw: &str) -> String {
    let (time_part, suffix) = match raw.strip_suffix(" UTC") {
        Some(t) => (t, " UTC"),
        None => (raw, ""),
    };
    let Some((h_str, m_str)) = time_part.split_once(':') else {
        return raw.to_string();
    };
    let (Ok(hour), Ok(min)) = (h_str.parse::<u32>(), m_str.parse::<u32>()) else {
        return raw.to_string();
    };
    if hour >= 24 || min >= 60 {
        return raw.to_string();
    }
    let period = if hour < 12 { "AM" } else { "PM" };
    let hour12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour12}:{min:02} {period}{suffix}")
}

fn draw_header(c: &mut Canvas<'_>, v: &ProjectedView, w: f64) {
    c.mark(0.0, 9.0, 13.0, c.pal.accent);
    c.text((26.0, 0.0), "LIFEOS", 26.0, c.pal.text, true, false);
    c.text(
        (26.0, 35.0),
        &mode_name(&v.mode).to_uppercase(),
        13.0,
        c.pal.muted,
        true,
        false,
    );
    if v.date.is_some() {
        let time_lbl = v
            .as_of_label
            .as_deref()
            .map(format_time_12h)
            .unwrap_or_else(|| "—".to_string());
        let right_lbl = format!("{} · UPDATED {}", date_label(v), time_lbl);
        c.text((w, 42.0), &right_lbl, 16.0, c.pal.muted, true, true);
    }
}

fn render_wide(c: &mut Canvas<'_>, v: &ProjectedView) {
    let w = 1152.0;
    draw_header(c, v, w);
    if matches!(v.mode.as_str(), "offline" | "privacy") {
        c.fill_rounded_rect((0.0, 152.0, w, 342.0), 24.0, c.pal.panel, Some(c.pal.line));
        c.text(
            (35.0, 189.0),
            "LIFEOS / STATUS",
            18.0,
            c.pal.muted,
            true,
            false,
        );
        let headline = if v.mode == "privacy" {
            "Personal details hidden"
        } else {
            "Waiting for LifeOS"
        };
        c.text((35.0, 257.0), headline, 46.0, c.pal.text, true, false);
        c.text(
            (35.0, 330.0),
            "Open LifeOS from the system tray when you're ready.",
            24.0,
            c.pal.muted,
            false,
            false,
        );
        c.text(
            (0.0, 841.0),
            "DESKTOP VIEW  /  NO PERSONAL ACTIVITY DATA",
            15.0,
            c.pal.muted,
            true,
            false,
        );
        return;
    }

    c.fill_rounded_rect(
        (0.0, 94.0, 719.0, 310.0),
        20.0,
        c.pal.panel,
        Some(c.pal.line),
    );
    c.text(
        (30.0, 120.0),
        "TODAY / STUDY",
        17.0,
        c.pal.muted,
        true,
        false,
    );
    let main_time = if v.mode == "rest" {
        "Rest day".to_string()
    } else {
        dur(v.aligned_ms)
    };
    c.text((30.0, 167.0), &main_time, 73.0, c.pal.text, true, false);
    let goal_str = match v.target_ms {
        Some(t) => format!("of {} goal", dur(Some(t))),
        None => "No study-time target".to_string(),
    };
    c.text((32.0, 260.0), &goal_str, 25.0, c.pal.muted, false, false);
    c.progress(32.0, 310.0, 655.0, 12.0, v.aligned_ms, v.target_ms);
    let pct = match (v.aligned_ms, v.target_ms) {
        (Some(a), Some(t)) if t > 0 => format!(
            "{}% of goal",
            ((a as f64 / t as f64) * 100.0).round().min(100.0) as i64
        ),
        _ => "Goal not set".to_string(),
    };
    c.text((32.0, 342.0), &pct, 21.0, c.pal.accent, true, false);
    let cov_str = match v.coverage {
        Some(cov) => format!("Evidence {}%", (cov * 100.0).round() as i64),
        None => "Evidence unavailable".to_string(),
    };
    c.text((687.0, 344.0), &cov_str, 17.0, c.pal.muted, false, true);

    c.fill_rounded_rect(
        (743.0, 94.0, 409.0, 310.0),
        20.0,
        c.pal.panel2,
        Some(c.pal.line),
    );
    c.text(
        (770.0, 120.0),
        "PLANNED OUTCOMES",
        16.0,
        c.pal.muted,
        true,
        false,
    );
    let comp = v
        .completed
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    let plan = v
        .planned
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    c.text(
        (770.0, 167.0),
        &format!("{comp} / {plan}"),
        62.0,
        c.pal.text,
        true,
        false,
    );
    c.text((770.0, 244.0), "Completed", 20.0, c.pal.muted, false, false);
    c.line(770.0, 284.0, 1125.0, 284.0, c.pal.line);
    c.text(
        (770.0, 307.0),
        score_caption(v),
        17.0,
        c.pal.muted,
        false,
        false,
    );
    let score_text = v
        .score
        .as_ref()
        .and_then(|s| s.text.as_deref())
        .unwrap_or("—");
    let score_color = if v.score.as_ref().and_then(|s| s.text.as_ref()).is_some() {
        c.pal.accent
    } else {
        c.pal.dim
    };
    c.text((770.0, 342.0), score_text, 34.0, score_color, true, false);

    c.fill_rounded_rect(
        (0.0, 426.0, 719.0, 360.0),
        20.0,
        c.pal.panel,
        Some(c.pal.line),
    );
    c.text((30.0, 454.0), "YOUR PLAN", 19.0, c.pal.text, true, false);
    c.text((687.0, 456.0), "MAX 3 TASKS", 14.0, c.pal.muted, true, true);
    if v.tasks.is_empty() {
        c.text(
            (30.0, 523.0),
            "No tasks in this view",
            24.0,
            c.pal.muted,
            false,
            false,
        );
    }
    for (i, row) in v.tasks.iter().enumerate() {
        let y = 502.0 + 86.0 * i as f64;
        let done = row.status == "done";
        let active = row.status == "in_progress";
        let fill = if active { c.pal.panel2 } else { c.pal.panel };
        c.fill_rounded_rect((28.0, y, 663.0, 72.0), 13.0, fill, Some(c.pal.line));
        c.mark(
            48.0,
            y + 27.0,
            16.0,
            if done || active {
                c.pal.accent
            } else {
                c.pal.dim
            },
        );
        c.text((77.0, y + 13.0), &row.label, 23.0, c.pal.text, true, false);
        let st_lbl = match row.status.as_str() {
            "done" => "COMPLETED",
            "in_progress" => "IN PROGRESS",
            _ => "NEXT TO DO",
        };
        c.text(
            (77.0, y + 42.0),
            st_lbl,
            13.0,
            if done || active {
                c.pal.accent
            } else {
                c.pal.muted
            },
            true,
            false,
        );
    }

    c.fill_rounded_rect(
        (743.0, 426.0, 409.0, 360.0),
        20.0,
        c.pal.panel,
        Some(c.pal.line),
    );
    c.text(
        (770.0, 454.0),
        "ECOSYSTEM / LAST REPORTED",
        17.0,
        c.pal.text,
        true,
        false,
    );
    if let Some(ref h) = v.health {
        let items = [
            ("Desktop tracking", h.desktop.as_str()),
            ("Browser context", h.browser.as_str()),
            ("Student Tracker", h.student_tracker.as_str()),
            ("ArrestMe / phone", h.android.as_str()),
        ];
        for (i, (name, st)) in items.iter().enumerate() {
            let y = 504.0 + 48.0 * i as f64;
            let up = *st == "available";
            c.mark(
                771.0,
                y + 3.0,
                12.0,
                if up { c.pal.accent } else { c.pal.warm },
            );
            c.text((792.0, y), name, 17.0, c.pal.text, false, false);
            c.text(
                (1125.0, y),
                health_text(st),
                15.0,
                if up { c.pal.accent } else { c.pal.muted },
                false,
                true,
            );
        }
    }
    c.line(770.0, 694.0, 1125.0, 694.0, c.pal.line);
    c.text(
        (770.0, 720.0),
        "Phone focus report",
        15.0,
        c.pal.muted,
        false,
        false,
    );
    let phone_str = v.phone.as_deref().unwrap_or("unavailable");
    c.text((1125.0, 720.0), phone_str, 17.0, c.pal.text, true, true);
    c.text(
        (0.0, 841.0),
        "LIFEOS  /  ONE DAY AT A TIME",
        15.0,
        c.pal.muted,
        true,
        false,
    );
    c.text(
        (w, 841.0),
        "Open the tray for controls",
        16.0,
        c.pal.muted,
        false,
        true,
    );
}

fn render_compact(c: &mut Canvas<'_>, v: &ProjectedView) {
    let w = 670.0;
    draw_header(c, v, w);
    if matches!(v.mode.as_str(), "offline" | "privacy") {
        c.fill_rounded_rect((0.0, 130.0, w, 340.0), 20.0, c.pal.panel, Some(c.pal.line));
        c.text(
            (25.0, 170.0),
            mode_name(&v.mode),
            31.0,
            c.pal.text,
            true,
            false,
        );
        c.text(
            (25.0, 235.0),
            "Personal details hidden",
            24.0,
            c.pal.muted,
            false,
            false,
        );
        return;
    }
    c.fill_rounded_rect((0.0, 95.0, w, 265.0), 20.0, c.pal.panel, Some(c.pal.line));
    c.text(
        (25.0, 120.0),
        "TODAY / STUDY",
        18.0,
        c.pal.muted,
        true,
        false,
    );
    let main_time = if v.mode == "rest" {
        "Rest day".to_string()
    } else {
        dur(v.aligned_ms)
    };
    c.text((25.0, 172.0), &main_time, 59.0, c.pal.text, true, false);
    c.progress(25.0, 286.0, w - 50.0, 12.0, v.aligned_ms, v.target_ms);
    c.fill_rounded_rect((0.0, 380.0, w, 112.0), 20.0, c.pal.panel2, Some(c.pal.line));
    c.text(
        (25.0, 403.0),
        "PLANNED OUTCOMES",
        15.0,
        c.pal.muted,
        true,
        false,
    );
    let comp = v
        .completed
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    let plan = v
        .planned
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".to_string());
    c.text(
        (25.0, 435.0),
        &format!("{comp} / {plan}"),
        36.0,
        c.pal.text,
        true,
        false,
    );
}

fn render_minimal(c: &mut Canvas<'_>, v: &ProjectedView) {
    let w = 440.0;
    c.mark(0.0, 8.0, 11.0, c.pal.accent);
    c.text((22.0, 0.0), "LIFEOS", 21.0, c.pal.text, true, false);
    if matches!(v.mode.as_str(), "offline" | "privacy") {
        c.fill_rounded_rect((0.0, 62.0, w, 240.0), 16.0, c.pal.panel, Some(c.pal.line));
        c.text(
            (22.0, 96.0),
            mode_name(&v.mode),
            25.0,
            c.pal.text,
            true,
            false,
        );
        c.text(
            (22.0, 150.0),
            "Details hidden",
            18.0,
            c.pal.muted,
            false,
            false,
        );
        return;
    }
    c.fill_rounded_rect((0.0, 62.0, w, 270.0), 16.0, c.pal.panel, Some(c.pal.line));
    c.text(
        (22.0, 86.0),
        "TODAY / STUDY",
        15.0,
        c.pal.muted,
        true,
        false,
    );
    c.text(
        (22.0, 126.0),
        &dur(v.aligned_ms),
        44.0,
        c.pal.text,
        true,
        false,
    );
    c.progress(22.0, 202.0, w - 44.0, 10.0, v.aligned_ms, v.target_ms);
}

pub fn render(
    view: &ProjectedView,
    monitor: &Monitor,
    theme: WallpaperTheme,
) -> Result<RenderedImage, Rejected> {
    let geo: MonitorLayout = monitor.layout()?;
    let pal = palette(theme);
    let fonts = load_system_fonts();
    let w = monitor.width as u32;
    let h = monitor.height as u32;
    let rgb = make_gradient_bg(w, h, &pal);

    let mut canvas = Canvas {
        width: monitor.width,
        height: monitor.height,
        rgb,
        pal: &pal,
        scale: geo.scale,
        origin_x: geo.rect.0,
        origin_y: geo.rect.1,
        fonts: &fonts,
    };

    match geo.kind {
        LayoutKind::Wide => render_wide(&mut canvas, view),
        LayoutKind::Compact => render_compact(&mut canvas, view),
        LayoutKind::Minimal => render_minimal(&mut canvas, view),
    }

    Ok(RenderedImage {
        width: w,
        height: h,
        rgb: canvas.rgb,
    })
}

pub fn atomic_png(img: &RenderedImage, dest: &Path) -> std::io::Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp_name = format!(
        ".{}.tmp-{}",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("wallpaper.png"),
        uuid::Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let file = File::create(&tmp_path)?;
        let bw = BufWriter::new(file);
        let mut encoder = png::Encoder::new(bw, img.width, img.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        writer
            .write_image_data(&img.rgb)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        writer
            .finish()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = std::fs::rename(&tmp_path, dest) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::format_time_12h;

    #[test]
    fn format_time_12h_converts_24h_labels() {
        assert_eq!(format_time_12h("00:05"), "12:05 AM");
        assert_eq!(format_time_12h("09:30"), "9:30 AM");
        assert_eq!(format_time_12h("12:00"), "12:00 PM");
        assert_eq!(format_time_12h("15:10"), "3:10 PM");
        assert_eq!(format_time_12h("23:59"), "11:59 PM");
        assert_eq!(format_time_12h("15:10 UTC"), "3:10 PM UTC");
        assert_eq!(format_time_12h("—"), "—");
    }
}
