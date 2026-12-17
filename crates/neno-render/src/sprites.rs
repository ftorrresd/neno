//! Characters drawn from geometry instead of the font, so they fill the
//! cell exactly and join their neighbours: box drawing (U+2500–U+257F),
//! block elements (U+2580–U+259F), braille (U+2800–U+28FF) and the
//! Powerline separators (U+E0B0–U+E0BF).
//!
//! Written for neno from the Unicode names of the characters.

/// Whether `c` is drawn here rather than from the font.
pub(crate) fn is_sprite(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x2800..=0x28FF | 0xE0B0..=0xE0BF)
}

/// The coverage mask (`w × h` bytes, 0–255) for `c` in a span of `w × h`
/// pixels, with light lines `light` pixels thick.
pub(crate) fn render(c: char, w: u32, h: u32, light: u32) -> Option<Vec<u8>> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut m = Mask::new(w, h);
    let light = light.clamp(1, (w / 3).max(1));
    let cp = c as u32;
    match cp {
        0x2500..=0x257F => box_drawing(&mut m, cp, light)?,
        0x2580..=0x259F => block(&mut m, cp),
        0x2800..=0x28FF => braille(&mut m, cp - 0x2800),
        0xE0B0..=0xE0BF => powerline(&mut m, cp, light),
        _ => return None,
    }
    Some(m.data)
}

struct Mask {
    w: u32,
    h: u32,
    data: Vec<u8>,
}

impl Mask {
    fn new(w: u32, h: u32) -> Mask {
        Mask {
            w,
            h,
            data: vec![0; (w * h) as usize],
        }
    }

    /// Fills `[x0, x1) × [y0, y1)` (clamped) with `a`.
    fn rect(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, a: u8) {
        let (x0, x1) = (x0.clamp(0, self.w.into()), x1.clamp(0, self.w.into()));
        let (y0, y1) = (y0.clamp(0, self.h.into()), y1.clamp(0, self.h.into()));
        for y in y0..y1 {
            for x in x0..x1 {
                let p = &mut self.data[(y * i64::from(self.w) + x) as usize];
                *p = (*p).max(a);
            }
        }
    }

    /// Sets each pixel to the max of its value and `f(px, py)` (a coverage
    /// 0.0–1.0 at the pixel centre).
    fn shade(&mut self, f: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let a = (f(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                let p = &mut self.data[(y * self.w + x) as usize];
                *p = (*p).max(a);
            }
        }
    }

    /// Fills the area where `inside(x, y)` holds, 4×4 supersampled.
    fn fill(&mut self, inside: impl Fn(f32, f32) -> bool) {
        self.shade(|cx, cy| {
            let mut n = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = cx - 0.5 + (sx as f32 + 0.5) / 4.0;
                    let y = cy - 0.5 + (sy as f32 + 0.5) / 4.0;
                    if inside(x, y) {
                        n += 1;
                    }
                }
            }
            n as f32 / 16.0
        });
    }

    /// A stroke `t` pixels wide along the segment `a`–`b`.
    fn line(&mut self, a: (f32, f32), b: (f32, f32), t: f32) {
        self.shade(|x, y| t / 2.0 + 0.5 - segment_distance((x, y), a, b));
    }
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

fn in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let cross = |o: (f32, f32), u: (f32, f32), v: (f32, f32)| {
        (u.0 - o.0) * (v.1 - o.1) - (u.1 - o.1) * (v.0 - o.0)
    };
    let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

// ---- Box drawing ----

const NONE: u8 = 0;
const LIGHT: u8 = 1;
const HEAVY: u8 = 2;
const DOUBLE: u8 = 3;

/// Line weights `[up, right, down, left]` for U+2500–U+257F. Dashes
/// (U+2504–U+250B, U+254C–U+254F), arcs (U+256D–U+2570) and diagonals
/// (U+2571–U+2573) are drawn separately and have zeros here.
#[rustfmt::skip]
const LINES: [[u8; 4]; 128] = [
    [0,1,0,1], [0,2,0,2], [1,0,1,0], [2,0,2,0], // 2500–2503
    [0,0,0,0], [0,0,0,0], [0,0,0,0], [0,0,0,0], // 2504–2507 dashes
    [0,0,0,0], [0,0,0,0], [0,0,0,0], [0,0,0,0], // 2508–250B dashes
    [0,1,1,0], [0,2,1,0], [0,1,2,0], [0,2,2,0], // 250C–250F
    [0,0,1,1], [0,0,1,2], [0,0,2,1], [0,0,2,2], // 2510–2513
    [1,1,0,0], [1,2,0,0], [2,1,0,0], [2,2,0,0], // 2514–2517
    [1,0,0,1], [1,0,0,2], [2,0,0,1], [2,0,0,2], // 2518–251B
    [1,1,1,0], [1,2,1,0], [2,1,1,0], [1,1,2,0], // 251C–251F
    [2,1,2,0], [2,2,1,0], [1,2,2,0], [2,2,2,0], // 2520–2523
    [1,0,1,1], [1,0,1,2], [2,0,1,1], [1,0,2,1], // 2524–2527
    [2,0,2,1], [2,0,1,2], [1,0,2,2], [2,0,2,2], // 2528–252B
    [0,1,1,1], [0,1,1,2], [0,2,1,1], [0,2,1,2], // 252C–252F
    [0,1,2,1], [0,1,2,2], [0,2,2,1], [0,2,2,2], // 2530–2533
    [1,1,0,1], [1,1,0,2], [1,2,0,1], [1,2,0,2], // 2534–2537
    [2,1,0,1], [2,1,0,2], [2,2,0,1], [2,2,0,2], // 2538–253B
    [1,1,1,1], [1,1,1,2], [1,2,1,1], [1,2,1,2], // 253C–253F
    [2,1,1,1], [1,1,2,1], [2,1,2,1], [2,1,1,2], // 2540–2543
    [2,2,1,1], [1,1,2,2], [1,2,2,1], [2,2,1,2], // 2544–2547
    [1,2,2,2], [2,1,2,2], [2,2,2,1], [2,2,2,2], // 2548–254B
    [0,0,0,0], [0,0,0,0], [0,0,0,0], [0,0,0,0], // 254C–254F dashes
    [0,3,0,3], [3,0,3,0], [0,3,1,0], [0,1,3,0], // 2550–2553
    [0,3,3,0], [0,0,1,3], [0,0,3,1], [0,0,3,3], // 2554–2557
    [1,3,0,0], [3,1,0,0], [3,3,0,0], [1,0,0,3], // 2558–255B
    [3,0,0,1], [3,0,0,3], [1,3,1,0], [3,1,3,0], // 255C–255F
    [3,3,3,0], [1,0,1,3], [3,0,3,1], [3,0,3,3], // 2560–2563
    [0,3,1,3], [0,1,3,1], [0,3,3,3], [1,3,0,3], // 2564–2567
    [3,1,0,1], [3,3,0,3], [1,3,1,3], [3,1,3,1], // 2568–256B
    [3,3,3,3], [0,0,0,0], [0,0,0,0], [0,0,0,0], // 256C–256F (arcs)
    [0,0,0,0], [0,0,0,0], [0,0,0,0], [0,0,0,0], // 2570–2573 (arc, diagonals)
    [0,0,0,1], [1,0,0,0], [0,1,0,0], [0,0,1,0], // 2574–2577
    [0,0,0,2], [2,0,0,0], [0,2,0,0], [0,0,2,0], // 2578–257B
    [0,2,0,1], [1,0,2,0], [0,1,0,2], [2,0,1,0], // 257C–257F
];

fn box_drawing(m: &mut Mask, cp: u32, light: u32) -> Option<()> {
    let (w, h) = (i64::from(m.w), i64::from(m.h));
    let l = i64::from(light);
    let heavy = (l * 2).min(w);
    match cp {
        // Dashed lines: (horizontal?, heavy?, dashes)
        0x2504..=0x250B | 0x254C..=0x254F => {
            let (horizontal, heavy_line, dashes) = match cp {
                0x2504 => (true, false, 3),
                0x2505 => (true, true, 3),
                0x2506 => (false, false, 3),
                0x2507 => (false, true, 3),
                0x2508 => (true, false, 4),
                0x2509 => (true, true, 4),
                0x250A => (false, false, 4),
                0x250B => (false, true, 4),
                0x254C => (true, false, 2),
                0x254D => (true, true, 2),
                0x254E => (false, false, 2),
                _ => (false, true, 2),
            };
            let t = if heavy_line { heavy } else { l };
            dashed(m, horizontal, t, dashes);
            return Some(());
        }
        0x256D..=0x2570 => {
            arc(m, cp, l);
            return Some(());
        }
        0x2571..=0x2573 => {
            let (wf, hf) = (w as f32, h as f32);
            if cp != 0x2572 {
                m.line((wf, 0.0), (0.0, hf), l as f32);
            }
            if cp != 0x2571 {
                m.line((0.0, 0.0), (wf, hf), l as f32);
            }
            return Some(());
        }
        _ => {}
    }

    let [up, right, down, left] = LINES[(cp - 0x2500) as usize];
    if up | right | down | left == 0 {
        return None;
    }
    let thick = |weight: u8| if weight == HEAVY { heavy } else { l };
    // Bands of single strokes through the centre.
    let band = |size: i64, t: i64| ((size - t) / 2, (size - t) / 2 + t);
    // Double strokes: two light lines with a light gap, `d0` is the first.
    let dx0 = (w - 3 * l) / 2;
    let dy0 = (h - 3 * l) / 2;
    let (cx, cy) = (w / 2, h / 2);

    let vert_double = up == DOUBLE || down == DOUBLE;
    let horiz_double = left == DOUBLE || right == DOUBLE;
    // The widest single vertical / horizontal stroke, to fill joints.
    let vmax = [up, down]
        .iter()
        .filter(|&&x| x == LIGHT || x == HEAVY)
        .map(|&x| thick(x))
        .max()
        .unwrap_or(0);
    let hmax = [left, right]
        .iter()
        .filter(|&&x| x == LIGHT || x == HEAVY)
        .map(|&x| thick(x))
        .max()
        .unwrap_or(0);

    // Single (light or heavy) horizontal segments.
    for (weight, to_right) in [(right, true), (left, false)] {
        if weight != LIGHT && weight != HEAVY {
            continue;
        }
        let t = thick(weight);
        let (y0, y1) = band(h, t);
        let joint = band(w, t.max(vmax));
        let (inner_start, inner_end) = if vert_double {
            if up == DOUBLE && down == DOUBLE {
                // Stop at the near line of the double vertical.
                (dx0 + 2 * l, dx0 + l)
            } else {
                // Cap the double vertical: reach its far line.
                (dx0, dx0 + 3 * l)
            }
        } else {
            (joint.0, joint.1)
        };
        if to_right {
            m.rect(inner_start, y0, w, y1, 255);
        } else {
            m.rect(0, y0, inner_end, y1, 255);
        }
    }
    // Single vertical segments.
    for (weight, to_down) in [(down, true), (up, false)] {
        if weight != LIGHT && weight != HEAVY {
            continue;
        }
        let t = thick(weight);
        let (x0, x1) = band(w, t);
        let joint = band(h, t.max(hmax));
        let (inner_start, inner_end) = if horiz_double {
            if left == DOUBLE && right == DOUBLE {
                (dy0 + 2 * l, dy0 + l)
            } else {
                (dy0, dy0 + 3 * l)
            }
        } else {
            (joint.0, joint.1)
        };
        if to_down {
            m.rect(x0, inner_start, x1, h, 255);
        } else {
            m.rect(x0, 0, x1, inner_end, 255);
        }
    }

    // Where a double line meets a perpendicular stroke on side `side`.
    let single_band = |size: i64| band(size, l);
    // Double horizontal segments: a top line (dy0) and a bottom line (dy0+2l).
    for (weight, to_right) in [(right, true), (left, false)] {
        if weight != DOUBLE {
            continue;
        }
        let other = if to_right { left } else { right };
        for (line_y, near, far) in [(dy0, up, down), (dy0 + 2 * l, down, up)] {
            // How far the line reaches towards the centre (as a distance
            // from the near edge of the vertical strokes, mirrored for
            // the left side).
            let (start_r, end_l) = if near == DOUBLE {
                (dx0 + 2 * l, dx0 + l)
            } else if near != NONE {
                let (a, b) = single_band(w);
                (a, b)
            } else if other == DOUBLE {
                (cx, cx)
            } else if far == DOUBLE {
                (dx0, dx0 + 3 * l)
            } else if far != NONE {
                let (a, b) = single_band(w);
                (a, b)
            } else {
                (cx, cx)
            };
            if to_right {
                m.rect(start_r, line_y, w, line_y + l, 255);
            } else {
                m.rect(0, line_y, end_l, line_y + l, 255);
            }
        }
    }
    // Double vertical segments: a left line (dx0) and a right line (dx0+2l).
    for (weight, to_down) in [(down, true), (up, false)] {
        if weight != DOUBLE {
            continue;
        }
        let other = if to_down { up } else { down };
        for (line_x, near, far) in [(dx0, left, right), (dx0 + 2 * l, right, left)] {
            let (start_d, end_u) = if near == DOUBLE {
                (dy0 + 2 * l, dy0 + l)
            } else if near != NONE {
                single_band(h)
            } else if other == DOUBLE {
                (cy, cy)
            } else if far == DOUBLE {
                (dy0, dy0 + 3 * l)
            } else if far != NONE {
                single_band(h)
            } else {
                (cy, cy)
            };
            if to_down {
                m.rect(line_x, start_d, line_x + l, h, 255);
            } else {
                m.rect(line_x, 0, line_x + l, end_u, 255);
            }
        }
    }
    Some(())
}

fn dashed(m: &mut Mask, horizontal: bool, t: i64, dashes: i64) {
    let (w, h) = (i64::from(m.w), i64::from(m.h));
    let len = if horizontal { w } else { h };
    let across = if horizontal { h } else { w };
    let (a0, a1) = ((across - t) / 2, (across - t) / 2 + t);
    let gap = (len / (dashes * 4)).max(1);
    for i in 0..dashes {
        let s = len * i / dashes + gap / 2;
        let e = len * (i + 1) / dashes - (gap - gap / 2);
        if horizontal {
            m.rect(s, a0, e, a1, 255);
        } else {
            m.rect(a0, s, a1, e, 255);
        }
    }
}

/// ╭ ╮ ╯ ╰: a quarter circle joining the two edge midpoints, continued by
/// straight lines so it meets the light lines of neighbouring cells.
fn arc(m: &mut Mask, cp: u32, l: i64) {
    let (w, h) = (m.w as f32, m.h as f32);
    let t = l as f32;
    // Centre of the light strokes, as the straight lines draw them.
    let cxf = ((i64::from(m.w) - l) / 2) as f32 + t / 2.0;
    let cyf = ((i64::from(m.h) - l) / 2) as f32 + t / 2.0;
    // Mirror into the ╭ case: arc from the bottom edge to the right edge.
    let (flip_x, flip_y) = match cp {
        0x256D => (false, false), // ╭ down and right
        0x256E => (true, false),  // ╮ down and left
        0x256F => (true, true),   // ╯ up and left
        _ => (false, true),       // ╰ up and right
    };
    let (ax, ay) = (
        if flip_x { w - cxf } else { cxf },
        if flip_y { h - cyf } else { cyf },
    );
    let r = (w - ax).min(h - ay);
    let (ox, oy) = (ax + r, ay + r);
    let mut q = Mask::new(m.w, m.h);
    q.shade(|x, y| {
        let d = if x <= ox && y <= oy {
            (((x - ox).powi(2) + (y - oy).powi(2)).sqrt() - r).abs()
        } else if x > ox {
            // Straight line along y = ay towards the right edge.
            (y - ay).abs()
        } else {
            (x - ax).abs()
        };
        t / 2.0 + 0.5 - d
    });
    for y in 0..m.h {
        for x in 0..m.w {
            let sx = if flip_x { m.w - 1 - x } else { x };
            let sy = if flip_y { m.h - 1 - y } else { y };
            m.data[(y * m.w + x) as usize] = q.data[(sy * m.w + sx) as usize];
        }
    }
}

// ---- Block elements ----

fn block(m: &mut Mask, cp: u32) {
    let (w, h) = (i64::from(m.w), i64::from(m.h));
    let eighth_h = |n: i64| (h * n + 4) / 8;
    let eighth_w = |n: i64| (w * n + 4) / 8;
    let (hw, hh) = ((w + 1) / 2, (h + 1) / 2);
    match cp {
        0x2580 => m.rect(0, 0, w, eighth_h(4), 255),
        0x2581..=0x2588 => {
            let n = i64::from(cp - 0x2580);
            m.rect(0, h - eighth_h(n), w, h, 255);
        }
        0x2589..=0x258F => {
            let n = i64::from(8 - (cp - 0x2588));
            m.rect(0, 0, eighth_w(n), h, 255);
        }
        0x2590 => m.rect(w - eighth_w(4), 0, w, h, 255),
        0x2591 => m.rect(0, 0, w, h, 64),
        0x2592 => m.rect(0, 0, w, h, 128),
        0x2593 => m.rect(0, 0, w, h, 191),
        0x2594 => m.rect(0, 0, w, eighth_h(1), 255),
        0x2595 => m.rect(w - eighth_w(1), 0, w, h, 255),
        _ => {
            // Quadrants: upper left, upper right, lower left, lower right.
            let (ul, ur, ll, lr) = match cp {
                0x2596 => (false, false, true, false),
                0x2597 => (false, false, false, true),
                0x2598 => (true, false, false, false),
                0x2599 => (true, false, true, true),
                0x259A => (true, false, false, true),
                0x259B => (true, true, true, false),
                0x259C => (true, true, false, true),
                0x259D => (false, true, false, false),
                0x259E => (false, true, true, false),
                _ => (false, true, true, true),
            };
            if ul {
                m.rect(0, 0, hw, hh, 255);
            }
            if ur {
                m.rect(hw, 0, w, hh, 255);
            }
            if ll {
                m.rect(0, hh, hw, h, 255);
            }
            if lr {
                m.rect(hw, hh, w, h, 255);
            }
        }
    }
}

// ---- Braille ----

fn braille(m: &mut Mask, bits: u32) {
    let (w, h) = (m.w as f32, m.h as f32);
    // Dot n (1–8) → (column, row): 1 2 3 7 down the left, 4 5 6 8 right.
    const DOTS: [(u32, u32); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];
    let r = (w / 4.0).min(h / 8.0) * 0.75;
    let centres: Vec<(f32, f32)> = DOTS
        .iter()
        .enumerate()
        .filter(|(i, _)| bits & (1 << i) != 0)
        .map(|(_, &(col, row))| {
            (
                w * (1.0 + 2.0 * col as f32) / 4.0,
                h * (1.0 + 2.0 * row as f32) / 8.0,
            )
        })
        .collect();
    m.shade(|x, y| {
        centres
            .iter()
            .map(|&(cx, cy)| r + 0.5 - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt())
            .fold(0.0, f32::max)
    });
}

// ---- Powerline ----

fn powerline(m: &mut Mask, cp: u32, light: u32) {
    let (w, h) = (m.w as f32, m.h as f32);
    let t = light as f32;
    match cp {
        0xE0B0 => m.fill(|x, y| in_triangle((x, y), (0.0, 0.0), (w, h / 2.0), (0.0, h))),
        0xE0B1 => {
            m.line((0.0, 0.0), (w, h / 2.0), t);
            m.line((w, h / 2.0), (0.0, h), t);
        }
        0xE0B2 => m.fill(|x, y| in_triangle((x, y), (w, 0.0), (0.0, h / 2.0), (w, h))),
        0xE0B3 => {
            m.line((w, 0.0), (0.0, h / 2.0), t);
            m.line((0.0, h / 2.0), (w, h), t);
        }
        // Half circles: right-pointing (E0B4/E0B5), left-pointing (E0B6/E0B7).
        0xE0B4..=0xE0B7 => {
            let cx = if cp <= 0xE0B5 { 0.0 } else { w };
            let (rx, ry) = (w, h / 2.0);
            let inside =
                |x: f32, y: f32| ((x - cx) / rx).powi(2) + ((y - h / 2.0) / ry).powi(2) <= 1.0;
            if cp == 0xE0B4 || cp == 0xE0B6 {
                m.fill(inside);
            } else {
                // Outline: inside the ellipse but not inside a smaller one.
                let (irx, iry) = ((rx - t).max(0.0), (ry - t).max(0.0));
                m.fill(|x, y| {
                    inside(x, y) && ((x - cx) / irx).powi(2) + ((y - h / 2.0) / iry).powi(2) > 1.0
                });
            }
        }
        0xE0B8 => m.fill(|x, y| in_triangle((x, y), (0.0, 0.0), (0.0, h), (w, h))),
        0xE0B9 | 0xE0BF => m.line((0.0, 0.0), (w, h), t),
        0xE0BA => m.fill(|x, y| in_triangle((x, y), (w, 0.0), (w, h), (0.0, h))),
        0xE0BB | 0xE0BD => m.line((w, 0.0), (0.0, h), t),
        0xE0BC => m.fill(|x, y| in_triangle((x, y), (0.0, 0.0), (w, 0.0), (0.0, h))),
        _ => m.fill(|x, y| in_triangle((x, y), (0.0, 0.0), (w, 0.0), (w, h))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(mask: &[u8], w: u32, x: u32, y: u32) -> u8 {
        mask[(y * w + x) as usize]
    }

    #[test]
    fn light_horizontal_and_vertical_lines_reach_every_edge() {
        let (w, h) = (9, 19);
        let horizontal = render('─', w, h, 1).unwrap();
        assert_eq!(at(&horizontal, w, 0, h / 2), 255);
        assert_eq!(at(&horizontal, w, w - 1, h / 2), 255);
        assert_eq!(at(&horizontal, w, w / 2, 0), 0);
        let vertical = render('│', w, h, 1).unwrap();
        assert_eq!(at(&vertical, w, w / 2, 0), 255);
        assert_eq!(at(&vertical, w, w / 2, h - 1), 255);
    }

    #[test]
    fn a_full_block_covers_the_whole_cell() {
        let mask = render('█', 8, 17, 1).unwrap();
        assert!(mask.iter().all(|&a| a == 255));
    }

    #[test]
    fn every_box_drawing_character_draws_something() {
        for cp in 0x2500..=0x257F {
            let c = char::from_u32(cp).unwrap();
            let mask = render(c, 10, 20, 1).unwrap_or_else(|| panic!("U+{cp:04X}"));
            assert!(mask.iter().any(|&a| a > 0), "U+{cp:04X} is empty");
        }
    }
}
