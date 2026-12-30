//! A bounded software lens for Slint's software and FemtoVG backends.
//! Only the moving region is rasterized. Card edges sample decoded cover art.
use super::{AppWindow, Glass, GlassFrame, GlassShape};
use slint::{Color, ComponentHandle, Image, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer};

pub(super) fn wire(app: &AppWindow) {
    let glass = app.global::<Glass>();
    let scale_source = app.as_weak();
    glass.on_render(move |frame| {
        let scale = scale_source
            .upgrade()
            .map_or(1., |ui| ui.window().scale_factor());
        render(frame, scale)
    });
    let weak = app.as_weak();
    glass.on_capture(move |x, y, w, h| {
        let Some(app) = weak.upgrade() else {
            return Image::default();
        };
        let window = app.window();
        let scale = window.scale_factor();
        // Snapshot once on entry, outside the paint binding. Retain only a
        // crop of this application, never the desktop or any foreign window.
        let Ok(frame) = window.take_snapshot() else {
            return Image::default();
        };
        if frame.width() == 0 || frame.height() == 0 {
            return Image::default();
        }
        let (width, height) = raster_size(w * scale, h * scale, 240_000.);
        let mut crop = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
        let stride = frame.width() as usize;
        for (row, line) in crop.make_mut_slice().chunks_mut(width as usize).enumerate() {
            let v = ((y + row as f32 * h / height as f32) * scale) as u32;
            let start = v.min(frame.height() - 1) as usize * stride;
            for (col, p) in line.iter_mut().enumerate() {
                let u = ((x + col as f32 * w / width as f32) * scale) as usize;
                // Low-pass the crop once so high-contrast background glyphs
                // cannot compete with labels inside the refracting surface.
                let idx = start + u.min(stride - 1);
                let pixels = frame.as_slice();
                let d = (scale * 1.5).round() as usize;
                let dx = d.min(idx - start).min(start + stride - 1 - idx);
                let dy = (stride * d).min(start).min(pixels.len() - start - stride);
                let a = pixels[idx - dx];
                let b = pixels[idx + dx];
                let c = pixels[idx - dy];
                let e = pixels[idx + dy];
                let mean = |a: u8, b: u8, c: u8, e: u8| {
                    ((u16::from(a) + u16::from(b) + u16::from(c) + u16::from(e)) / 4) as u8
                };
                *p = Rgb8Pixel::new(
                    mean(a.r, b.r, c.r, e.r),
                    mean(a.g, b.g, c.g, e.g),
                    mean(a.b, b.b, c.b, e.b),
                );
            }
        }
        Image::from_rgb8(crop)
    });
}

fn raster_size(w: f32, h: f32, limit: f32) -> (u32, u32) {
    let factor = (limit / (w * h).max(1.)).sqrt().min(1.);
    (
        (w * factor).round().clamp(1., 4096.) as u32,
        (h * factor).round().clamp(1., 4096.) as u32,
    )
}
fn ease(t: f32) -> f32 {
    let p = t.clamp(0., 1.);
    p * p * (3. - 2. * p)
}
fn blend(a: f32, b: f32, p: f32) -> f32 {
    a + (b - a) * p
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
}
impl Point {
    fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    fn offset(self, b: Self) -> Self {
        Self {
            x: self.x - b.x,
            y: self.y - b.y,
        }
    }
    fn mix(self, b: Self, p: f32) -> Self {
        Self {
            x: blend(self.x, b.x, p),
            y: blend(self.y, b.y, p),
        }
    }
}
struct Lens {
    origin: Point,
    center: Point,
    half: Point,
    radius: f32,
    neck: f32,
    reach: Point,
    length2: f32,
    dice: bool,
}
impl Lens {
    fn new(f: &GlassFrame) -> Self {
        let p = f.phase;
        let origin = Point {
            x: f.anchor_x,
            y: f.anchor_y,
        };
        let goal = Point {
            x: f.width * 0.5,
            y: f.height * 0.5,
        };
        let axis = goal.offset(origin);
        let length = axis.length().max(1.);
        let lift = (p * 3.).min(1.) * length.min(35.);
        let mut head = origin.mix(goal, lift / length);
        let mut grow = ease((p - 0.28) / 0.69);
        let bead = 2. + 17. * ease(p * 2.3);
        let mut half = Point {
            x: blend(bead, goal.x, grow),
            y: blend(bead, goal.y, grow),
        };
        let mut radius = blend(bead, 15., grow);
        let mut neck = (1. - ease((p - 0.54) / 0.35)) * ease(p * 6.);
        match f.shape {
            GlassShape::Menu => {
                // Lock the droplet to the button axis until it has travelled
                // left. The upper tangent settles exactly at the button top.
                head.x = origin.x - 54. * ease(p * 2.2);
                head.y = origin.y;
                half.y = blend(bead.min(origin.y), goal.y, grow);
            }
            GlassShape::Storage => {
                head = Point {
                    x: origin.x,
                    y: origin.y - 38. * ease(p * 2.3),
                };
                half.y = blend(bead + 9. * ease(p * 2.3), goal.y, grow);
                radius = blend(half.y, 16., grow);
            }
            GlassShape::Dice => {
                // Right edge and dice remain stationary as the label grows left.
                let travel = (goal.x - origin.y) * ease(p * 1.85);
                head = Point {
                    x: origin.x - travel,
                    y: origin.y,
                };
                half = Point {
                    x: blend(17., goal.x, grow),
                    y: blend(9., goal.y, ease(p * 1.5)),
                };
                radius = blend(14., 15., p);
                neck = 1. - ease((p - 0.61) * 2.9);
            }
            GlassShape::Edge => {
                half = goal;
                grow = 1.;
                radius = 12.;
                neck = 0.;
            }
            GlassShape::Panel => {}
        }
        let center = head.mix(goal, grow);
        let reach = center.offset(origin);
        Self {
            origin,
            center,
            half,
            radius: radius.min(half.x).min(half.y),
            neck,
            reach,
            length2: (reach.x * reach.x + reach.y * reach.y).max(1.),
            dice: f.shape == GlassShape::Dice,
        }
    }

    fn distance(&self, at: Point) -> f32 {
        let d = at.offset(self.center);
        let x = d.x.abs() - self.half.x + self.radius;
        let y = d.y.abs() - self.half.y + self.radius;
        let mut rect = Point {
            x: x.max(0.),
            y: y.max(0.),
        }
        .length()
            + x.max(y).min(0.)
            - self.radius;
        let a = at.offset(self.origin);
        if self.dice {
            // Keep the compact die under its icon until the label has joined it.
            let corner = Point {
                x: (a.x.abs() - 7.).max(0.),
                y: (a.y.abs() - 7.).max(0.),
            };
            let button = corner.length() - 12.;
            let k = self.neck * 5.;
            if k > 0. {
                rect = rect.min(button) - (k - (rect - button).abs()).max(0.).powi(2) / (4. * k);
            }
        }
        if self.neck <= 0. {
            return rect;
        }
        let t = ((a.x * self.reach.x + a.y * self.reach.y) / self.length2).clamp(0., 1.);
        let base = if self.dice { 17. } else { 10. };
        let thickness = base * (0.45 + 2.2 * (t - 0.5).powi(2)) * self.neck;
        let bridge = Point {
            x: a.x - self.reach.x * t,
            y: a.y - self.reach.y * t,
        }
        .length()
            - thickness;
        // Polynomial smooth union, including a continuous pinch-off.
        let k = 9. * self.neck;
        let union = rect.min(bridge) - (k - (rect - bridge).abs()).max(0.).powi(2) / (4. * k);
        blend(rect, union, ease(self.neck * 4.))
    }
}

fn rgb(c: Color) -> [f32; 3] {
    [c.red() as f32, c.green() as f32, c.blue() as f32]
}

fn render(f: GlassFrame, scale: f32) -> Image {
    let p = f.phase.clamp(0., 1.);
    if p <= 0. || f.width <= 0. || f.height <= 0. {
        return Image::default();
    }
    let edge = f.shape == GlassShape::Edge;
    let (w, h) = if edge {
        (f.width, f.height)
    } else {
        (
            f.width.max(f.anchor_x) + 9. - f.left,
            f.height.max(f.anchor_y) + 9. - f.top,
        )
    };
    // Match physical pixels on scaled monitors while bounding the work for
    // full-size dialogs. Geometry and refraction stay in logical units.
    let (width, height) = raster_size(w * scale, h * scale, 125_000.);
    let lens = Lens::new(&f);
    let pixels = f
        .pixels
        .to_rgb8()
        .filter(|b| b.width() > 0 && b.height() > 0);
    let art_height = (f.height - f.footer).max(1.);
    let sample = |x: f32, y: f32| {
        let Some(buf) = &pixels else {
            return rgb(f.surface);
        };
        let (bw, bh) = (buf.width() as f32, buf.height() as f32);
        let (u, v) = if edge {
            if y >= art_height {
                return rgb(f.surface);
            }
            let zoom = (bw / w).min(bh / art_height);
            (
                (x - w * 0.5) * zoom + bw * 0.5,
                (y - art_height * 0.5) * zoom + bh * 0.5,
            )
        } else {
            ((x - f.left) * bw / w, (y - f.top) * bh / h)
        };
        let c = buf.as_slice()[(v as u32).min(buf.height() - 1) as usize * buf.width() as usize
            + (u as u32).min(buf.width() - 1) as usize];
        [c.r as f32, c.g as f32, c.b as f32]
    };
    let tint = rgb(f.tint);
    let surface = rgb(f.surface);
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let step_x = w / width as f32;
    let step_y = h / height as f32;
    let aa = step_x.max(step_y);
    let body = ease((p - 0.22) / 0.58);
    let amount = if edge {
        p
    } else if f.shape == GlassShape::Dice {
        1.
    } else {
        ease(p * 8.)
    };
    for (row, line) in out.make_mut_slice().chunks_mut(width as usize).enumerate() {
        let y = f.top + (row as f32 + 0.5) * step_y;
        if !edge
            && (y < lens.center.y - lens.half.y - 10. && y < lens.origin.y - 22.
                || y > lens.center.y + lens.half.y + 10. && y > lens.origin.y + 22.)
        {
            continue;
        }
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = f.left + (col as f32 + 0.5) * step_x;
            if edge && x > 14. && x < w - 14. && y > 14. && y < h - 14. {
                continue;
            }
            let d = lens.distance(Point { x, y });
            if d > aa * 0.5 || edge && d < -7. {
                continue;
            }
            let rim = ease(1. + d / 6.5);
            let mut light = 0.;
            let mut dx = 0.;
            let mut dy = 0.;
            if rim > 0. {
                let nx =
                    lens.distance(Point { x: x + 0.5, y }) - lens.distance(Point { x: x - 0.5, y });
                let ny =
                    lens.distance(Point { x, y: y + 0.5 }) - lens.distance(Point { x, y: y - 0.5 });
                let bend = 5. * rim * if edge { p } else { 1. };
                dx = bend * nx;
                dy = bend * ny;
                let sheen = ((-nx * 0.53 - ny * 0.84) * (0.68 + 0.32 * p)).abs();
                light = (1. - (d + 0.58 * aa).abs() / (1.1 * aa)).max(0.) * (31. + 87. * sheen)
                    + rim * (10. - ny * 11.)
                    - 18. * rim * (1. - rim);
            }
            let source = sample(x - dx, y - dy);
            let alpha =
                amount * (0.5 - d / aa).clamp(0., 1.) * if edge { rim.sqrt() } else { 0.99 };
            let channel = |i: usize| {
                let base = if edge {
                    source[i]
                } else {
                    let color = blend(tint[i], surface[i], body);
                    blend(color, source[i], 0.045 + rim * 0.31) + (1. - y / h) * 6.
                };
                (base + light).clamp(0., 255.) as u8
            };
            *pixel = Rgba8Pixel::new(channel(0), channel(1), channel(2), (alpha * 255.) as u8);
        }
    }
    Image::from_rgba8(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(phase: f32) -> GlassFrame {
        GlassFrame {
            width: 204.,
            height: 94.,
            anchor_x: 228.,
            anchor_y: 16.,
            left: -9.,
            top: -9.,
            phase,
            shape: GlassShape::Menu,
            ..Default::default()
        }
    }

    #[test]
    fn horizontal_head_stays_on_axis_then_top_aligns() {
        for i in 1..=28 {
            let lens = Lens::new(&menu(i as f32 / 100.));
            assert_eq!(lens.center.y, 16.);
            assert!(lens.center.x < lens.origin.x);
            for offset in 0..=15 {
                let at = Point {
                    x: lens.center.x,
                    y: 16. - offset as f32,
                };
                let mirror = Point {
                    x: at.x,
                    y: 32. - at.y,
                };
                assert_eq!(lens.distance(at), lens.distance(mirror));
            }
        }
        let full = Lens::new(&menu(1.));
        assert_eq!(full.center.y - full.half.y, 0.);
        assert!(full.distance(full.origin) > 7.);
        assert_eq!(render(menu(0.), 1.).size().width, 0);
    }

    #[test]
    fn storage_neck_connects_the_source_and_detaches_only_after_expansion() {
        for anchor_x in [4., 147., 290.] {
            let mut frame = GlassFrame {
                shape: GlassShape::Storage,
                anchor_x,
                anchor_y: 160.,
                width: 294.,
                height: 146.,
                phase: 0.4,
                ..Default::default()
            };
            let lens = Lens::new(&frame);
            assert_eq!(lens.center.x.signum(), 1.);
            for step in 0..=20 {
                assert!(lens.distance(lens.origin.mix(lens.center, step as f32 / 20.)) < 0.);
            }
            frame.phase = 1.;
            let open = Lens::new(&frame);
            assert_eq!(open.center.x, 147.);
            assert!(open.distance(open.origin) >= 14.);
        }
    }

    #[test]
    fn small_lenses_match_scaled_monitors_and_large_lenses_are_bounded() {
        for scale in [1., 1.25, 1.5] {
            let size = render(menu(1.), scale).size();
            assert_eq!(size.width, (246. * scale).round() as u32);
            assert_eq!(size.height, (112. * scale).round() as u32);
        }
        let (w, h) = raster_size(3840., 2160., 125_000.);
        assert!(w * h <= 126_000);
    }

    #[test]
    fn cover_lens_refracts_real_art_only_in_the_rim() {
        let mut image = SharedPixelBuffer::<Rgb8Pixel>::new(120, 60);
        for row in image.make_mut_slice().chunks_mut(120) {
            for (x, c) in row.iter_mut().enumerate() {
                *c = if x < 4 {
                    Rgb8Pixel::new(255, 0, 0)
                } else {
                    Rgb8Pixel::new(0, 0, 255)
                };
            }
        }
        let frame = GlassFrame {
            shape: GlassShape::Edge,
            width: 120.,
            height: 60.,
            pixels: Image::from_rgb8(image),
            phase: 1.,
            ..Default::default()
        };
        let out = render(frame, 1.).to_rgba8().unwrap();
        let rim = out.as_slice()[30 * 120 + 1];
        assert!(rim.b > rim.r && rim.a > 0);
        assert_eq!(out.as_slice()[30 * 120 + 60].a, 0);
    }
}
