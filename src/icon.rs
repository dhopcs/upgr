//! upgr's icon, drawn in code so every size is sharp and no image decoder is
//! needed: a box with its lid lifted, in the Midnight theme's accent. The
//! shapes are those of `assets/icons/upgr.svg`.
//!
//! The window and the tray draw it here. The packaging uses copies in
//! `assets/`, which a test keeps in step with this code.

// Pixel arithmetic: sizes are at most a few thousand and channels 0 to 255.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

/// Which variant of the icon to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// The full-color application icon, with a dot in the corner when
    /// `badge` is set (updates are waiting).
    App {
        /// Whether to draw the "updates waiting" dot.
        badge: bool,
    },
    /// For a tray or menu bar: the glyph alone, in `color`, with a dot in the
    /// corner when `badge` is set (updates are waiting).
    // Only the macOS menu bar wants a single-color icon.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Glyph {
        /// RGB of the glyph.
        color: u32,
        /// Whether to draw the "updates waiting" dot.
        badge: bool,
    },
}

/// The SVG's square, in its own units.
pub(crate) const VIEWBOX: f32 = 512.0;
/// The box's faces, as in the SVG. The right one is in shade.
pub(crate) const LEFT: [(f32, f32); 4] = [
    (106.0, 195.0),
    (256.0, 281.0),
    (256.0, 451.0),
    (106.0, 365.0),
];
pub(crate) const RIGHT: [(f32, f32); 4] = [
    (406.0, 195.0),
    (256.0, 281.0),
    (256.0, 451.0),
    (406.0, 365.0),
];
pub(crate) const LID: [(f32, f32); 4] = [
    (256.0, 61.0),
    (406.0, 147.0),
    (256.0, 233.0),
    (106.0, 147.0),
];

const LIT: u32 = 0xe7_85_ff;
const SHADE: u32 = 0xb9_5f_d0;
/// The "updates waiting" dot.
const BADGE: u32 = 0xf0_b8_60;

/// A square image of `size` pixels as straight (not premultiplied) RGBA rows.
pub(crate) fn rgba(size: u32, style: Style) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let px = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            // Pixel centre in 0..1, y pointing down.
            let p = ((x as f32 + 0.5) * px, (y as f32 + 0.5) * px);
            let color = match style {
                Style::App { badge } => app_pixel(p, px, badge),
                Style::Glyph { color, badge } => glyph_pixel(p, px, color, badge),
            };
            out.extend_from_slice(&color);
        }
    }
    out
}

/// The icon at `size` pixels as a PNG file.
#[cfg(any(windows, test))]
pub(crate) fn png(size: u32, style: Style) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgba(size, style)))
        .expect("writing to memory");
    out
}

fn app_pixel(p: (f32, f32), px: f32, badge: bool) -> [u8; 4] {
    let (lit, shaded) = faces(p, px, 1.0);
    let mut alpha = (lit + shaded).min(1.0);
    // Where the two sides meet, each covers part of the pixel.
    let mut rgb = mix(LIT, SHADE, shaded / (lit + shaded).max(f32::EPSILON));
    if badge {
        // A dot over the corner, with a transparent ring separating it.
        let dot = circle(p, (0.82, 0.18), 0.17);
        alpha = alpha.min(1.0 - coverage(dot - 0.06, px));
        let cover = coverage(dot, px);
        rgb = mix(rgb, BADGE, cover);
        alpha = alpha.max(cover);
    }
    rgba_of(rgb, alpha)
}

fn glyph_pixel(p: (f32, f32), px: f32, color: u32, badge: bool) -> [u8; 4] {
    // Larger than in the app icon: a tray has no room to spare.
    let (lit, shaded) = faces(p, px, 1.2);
    let mut cover = (lit + shaded).min(1.0);
    if badge {
        let dot = circle(p, (0.82, 0.18), 0.16);
        // Cut a ring around the dot so it reads on any panel color.
        cover = cover.min(1.0 - coverage(dot - 0.07, px));
        let dot_cover = coverage(dot, px);
        if dot_cover > 0.0 {
            let rgb = mix(
                color,
                BADGE,
                dot_cover / (dot_cover + cover).max(f32::EPSILON),
            );
            return rgba_of(rgb, (dot_cover + cover).min(1.0));
        }
    }
    rgba_of(color, cover)
}

/// How much of the pixel at `p` the lit faces and the shaded face cover,
/// with the box `scale` times its size in the SVG.
fn faces(p: (f32, f32), px: f32, scale: f32) -> (f32, f32) {
    // Into the SVG's units, around the centre.
    let q = (
        ((p.0 - 0.5) / scale + 0.5) * VIEWBOX,
        ((p.1 - 0.5) / scale + 0.5) * VIEWBOX,
    );
    let cover = |face: &[(f32, f32); 4]| coverage(quad(q, face) / VIEWBOX * scale, px);
    // The lid and the left side never touch, so their coverage adds up.
    ((cover(&LEFT) + cover(&LID)).min(1.0), cover(&RIGHT))
}

/// Signed distance to a convex quadrilateral. Negative inside.
fn quad(p: (f32, f32), points: &[(f32, f32); 4]) -> f32 {
    let mut distance = f32::MAX;
    let (mut left_of_all, mut right_of_all) = (true, true);
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        distance = distance.min(segment(p, a, b));
        let cross = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
        left_of_all &= cross >= 0.0;
        right_of_all &= cross <= 0.0;
    }
    if left_of_all || right_of_all {
        -distance
    } else {
        distance
    }
}

/// Distance from `p` to the segment `a`–`b`.
fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (pa, ba) = ((p.0 - a.0, p.1 - a.1), (b.0 - a.0, b.1 - a.1));
    let h = ((pa.0 * ba.0 + pa.1 * ba.1) / (ba.0 * ba.0 + ba.1 * ba.1)).clamp(0.0, 1.0);
    (pa.0 - ba.0 * h).hypot(pa.1 - ba.1 * h)
}

fn circle(p: (f32, f32), c: (f32, f32), r: f32) -> f32 {
    (p.0 - c.0).hypot(p.1 - c.1) - r
}

/// How much of a pixel `px` wide a shape covers, from its signed distance.
fn coverage(distance: f32, px: f32) -> f32 {
    (0.5 - distance / px).clamp(0.0, 1.0)
}

/// `from` blended `amount` of the way to `to`.
fn mix(from: u32, to: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let start = ((from >> shift) & 0xff) as f32;
        let end = ((to >> shift) & 0xff) as f32;
        ((start + (end - start) * amount).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

fn rgba_of(rgb: u32, alpha: f32) -> [u8; 4] {
    let [_, r, g, b] = rgb.to_be_bytes();
    [r, g, b, (alpha * 255.0).round() as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(image: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [image[i], image[i + 1], image[i + 2], image[i + 3]]
    }

    #[test]
    fn app_icon_is_the_box_on_nothing() {
        let size = 64;
        let image = rgba(size, Style::App { badge: false });
        assert_eq!(image.len(), (size * size * 4) as usize);
        assert_eq!(pixel(&image, size, 0, 0)[3], 0, "corner is transparent");
        assert_eq!(
            pixel(&image, size, 22, 40),
            [0xe7, 0x85, 0xff, 255],
            "left side"
        );
        assert_eq!(
            pixel(&image, size, 41, 40),
            [0xb9, 0x5f, 0xd0, 255],
            "right side"
        );
        assert_eq!(pixel(&image, size, 32, 18), [0xe7, 0x85, 0xff, 255], "lid");
        assert_eq!(pixel(&image, size, 32, 32)[3], 0, "gap under the lid");
    }

    /// The pixels of a PNG file, and its size.
    fn decode(file: &[u8]) -> (u32, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(file))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        pixels.truncate(info.buffer_size());
        (info.width, pixels)
    }

    /// The PNG images in a Windows `.ico`.
    fn ico_images(file: &[u8]) -> Vec<&[u8]> {
        assert_eq!(&file[..4], &[0, 0, 1, 0], "an icon file");
        let count = usize::from(u16::from_le_bytes([file[4], file[5]]));
        (0..count)
            .map(|i| {
                let entry = &file[6 + 16 * i..6 + 16 * (i + 1)];
                let number =
                    |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
                &file[number(12)..number(12) + number(8)]
            })
            .collect()
    }

    #[test]
    fn png_round_trips() {
        let style = Style::Glyph {
            color: 0x12_34_56,
            badge: true,
        };
        assert_eq!(decode(&png(24, style)), (24, rgba(24, style)));
    }

    #[test]
    fn badge_sits_on_the_app_icon() {
        let size = 64;
        let plain = rgba(size, Style::App { badge: false });
        let badged = rgba(size, Style::App { badge: true });
        let corner = |image: &[u8]| pixel(image, size, 54, 10);
        assert_ne!(corner(&plain), corner(&badged));
        assert_eq!(corner(&badged)[3], 255);
        assert_eq!(
            pixel(&plain, size, 22, 40),
            pixel(&badged, size, 22, 40),
            "box untouched"
        );
    }

    const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

    /// The installers' icons are files, made from these pixels: the Windows
    /// `.ico` and the PNG the macOS `.icns` is made from. After changing the
    /// icon, write them again with `cargo test icon -- --ignored`.
    #[test]
    fn packaged_icons_match_the_code() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let app = Style::App { badge: false };
        let ico = std::fs::read(assets.join("windows/upgr.ico")).unwrap();
        let sizes: Vec<u32> = ico_images(&ico)
            .into_iter()
            .map(|image| {
                let (size, pixels) = decode(image);
                assert!(pixels == rgba(size, app), "upgr.ico differs at {size}px");
                size
            })
            .collect();
        assert_eq!(sizes, ICO_SIZES);
        let large = std::fs::read(assets.join("icons/upgr.png")).unwrap();
        assert!(
            decode(&large) == (1024, rgba(1024, app)),
            "upgr.png differs"
        );
    }

    #[test]
    #[ignore = "writes the icons in assets/"]
    fn write_packaged_icons() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let app = Style::App { badge: false };
        std::fs::write(assets.join("icons/upgr.png"), png(1024, app)).unwrap();

        let images = ICO_SIZES.map(|size| png(size, app));
        let mut ico = vec![0, 0, 1, 0];
        ico.extend_from_slice(&(images.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * images.len();
        for (size, image) in ICO_SIZES.iter().zip(&images) {
            // A width and height of 0 mean 256.
            let side = if *size == 256 { 0 } else { *size as u8 };
            ico.extend_from_slice(&[side, side, 0, 0]);
            ico.extend_from_slice(&1u16.to_le_bytes()); // planes
            ico.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
            ico.extend_from_slice(&(image.len() as u32).to_le_bytes());
            ico.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += image.len();
        }
        for image in &images {
            ico.extend_from_slice(image);
        }
        std::fs::write(assets.join("windows/upgr.ico"), ico).unwrap();
    }

    #[test]
    fn glyph_is_one_color_and_badge_adds_a_dot() {
        let size = 32;
        let plain = rgba(
            size,
            Style::Glyph {
                color: 0,
                badge: false,
            },
        );
        assert!(plain.chunks(4).all(|p| p[..3] == [0, 0, 0]));
        assert_eq!(pixel(&plain, size, 26, 5)[3], 0, "no dot without updates");
        let badged = rgba(
            size,
            Style::Glyph {
                color: 0,
                badge: true,
            },
        );
        assert_eq!(pixel(&badged, size, 26, 5)[3], 255, "dot when updates wait");
    }
}
