//! Build the owner's small view with an explicit per-visit capture switch.

use image::{Rgb, RgbImage, Rgba, RgbaImage};

use crate::fmt::round_int;

pub type Rect = (i64, i64, u32, u32);

/// Independent screen positions for the host's and visitor's cats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CatPositions {
    pub local: f64,
    pub visitor: f64,
}

impl Default for CatPositions {
    fn default() -> Self {
        CatPositions { local: 0.5, visitor: 0.5 }
    }
}

impl CatPositions {
    pub fn local_screen_x(&self, screen_width: u32) -> i64 {
        round_int(self.local * screen_width as f64) as i64
    }

    pub fn visitor_screen_x(&self, screen_width: u32) -> i64 {
        round_int(self.visitor * screen_width as f64) as i64
    }
}

/// Rejects frames from a sharing mode that the host has already revoked.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PreviewReceipt {
    pub revision: i64,
    pub sharing: bool,
}

impl PreviewReceipt {
    pub fn change_mode(&mut self, revision: i64, sharing: bool) {
        if revision > self.revision {
            self.revision = revision;
            self.sharing = sharing;
        }
    }

    pub fn accept_frame(&self, revision: i64, sharing: bool) -> bool {
        revision == self.revision && sharing == self.sharing
    }
}

/// Draw `sprite` over `image` with its top-left corner at (x, y), clipping at the edges.
pub fn composite(image: &mut RgbaImage, sprite: &RgbaImage, x: i64, y: i64) {
    for (sx, sy, src) in sprite.enumerate_pixels() {
        let (tx, ty) = (x + sx as i64, y + sy as i64);
        if tx < 0 || ty < 0 || tx >= image.width() as i64 || ty >= image.height() as i64 {
            continue;
        }
        let dst = image.get_pixel_mut(tx as u32, ty as u32);
        *dst = over(*src, *dst);
    }
}

/// Porter–Duff "over", rounded like Pillow's `alpha_composite`.
fn over(src: Rgba<u8>, dst: Rgba<u8>) -> Rgba<u8> {
    let sa = src[3] as u32;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = dst[3] as u32;
    let blend = 255 * 255 - (255 - sa) * (255 - da);
    let out_a = (blend + 127) / 255;
    let mut out = [0u8; 4];
    for i in 0..3 {
        let num = src[i] as u32 * sa * 255 + dst[i] as u32 * da * (255 - sa);
        out[i] = ((num + blend / 2) / blend).min(255) as u8;
    }
    out[3] = out_a as u8;
    Rgba(out)
}

pub fn rgb(image: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let p = image.get_pixel(x, y);
        Rgb([p[0], p[1], p[2]])
    })
}

pub struct VisitPreview {
    pub width: u32,
    pub height: u32,
    pub applications_shared: bool,
}

impl VisitPreview {
    pub fn new(width: u32, height: u32) -> Result<VisitPreview, String> {
        if width == 0 || height == 0 {
            return Err("小視窗尺寸必須大於零".into());
        }
        Ok(VisitPreview {
            width,
            height,
            applications_shared: false,
        })
    }

    pub fn share_applications(&mut self) {
        self.applications_shared = true;
    }

    pub fn stop_sharing(&mut self) {
        self.applications_shared = false;
    }

    pub fn end_visit(&mut self) {
        self.stop_sharing();
    }

    pub fn frame(
        &self,
        wallpaper: &RgbaImage,
        visitor_position: (i64, i64),
        sprites: &[(&RgbaImage, i64, i64)],
        capture: impl FnOnce(Rect) -> Result<RgbaImage, String>,
    ) -> Result<RgbImage, String> {
        let (w, h) = (self.width as i64, self.height as i64);
        let left = 0.max((visitor_position.0 - w.div_euclid(2)).min(wallpaper.width() as i64 - w));
        let top = 0.max((visitor_position.1 - h.div_euclid(2)).min(wallpaper.height() as i64 - h));
        if self.applications_shared {
            // Desktop capture includes the overlay where the compositor supports it.
            let image = capture((left, top, self.width, self.height))?;
            if image.dimensions() != (self.width, self.height) {
                return Err("擷取畫面尺寸不正確".into());
            }
            return Ok(rgb(&image));
        }
        // Like Pillow's crop, areas outside the wallpaper are black.
        let mut image = RgbaImage::from_fn(self.width, self.height, |x, y| {
            let (sx, sy) = (left + x as i64, top + y as i64);
            if sx < wallpaper.width() as i64 && sy < wallpaper.height() as i64 {
                let p = wallpaper.get_pixel(sx as u32, sy as u32);
                Rgba([p[0], p[1], p[2], 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        for &(sprite, x, y) in sprites {
            composite(&mut image, sprite, x - left, y - top);
        }
        Ok(rgb(&image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
    const ORANGE: Rgba<u8> = Rgba([255, 165, 0, 255]);

    fn fill(w: u32, h: u32, c: Rgba<u8>) -> RgbaImage {
        RgbaImage::from_pixel(w, h, c)
    }

    #[test]
    fn actual_applications_are_only_captured_during_explicit_sharing() {
        let wallpaper = fill(100, 80, BLUE);
        let calls = RefCell::new(Vec::new());
        let capture = |rect: Rect| {
            calls.borrow_mut().push(rect);
            Ok(fill(rect.2, rect.3, Rgba([255, 0, 0, 255])))
        };
        let mut preview = VisitPreview::new(40, 30).unwrap();
        assert_eq!(preview.frame(&wallpaper, (50, 40), &[], capture).unwrap().get_pixel(0, 0).0, [0, 0, 255]);
        assert!(calls.borrow().is_empty());
        preview.share_applications();
        assert_eq!(preview.frame(&wallpaper, (50, 40), &[], capture).unwrap().get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(*calls.borrow(), [(30, 25, 40, 30)]);
        preview.end_visit();
        assert_eq!(preview.frame(&wallpaper, (50, 40), &[], capture).unwrap().get_pixel(0, 0).0, [0, 0, 255]);
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn host_cat_moves_independently_of_visitor() {
        let mut positions = CatPositions { local: 0.25, visitor: 0.5 };
        assert_eq!(positions.local_screen_x(1000), 250);
        positions.visitor = 0.8;
        assert_eq!(positions.visitor_screen_x(1000), 800);
        assert_eq!(positions.local_screen_x(1000), 250);
        positions.local = 0.4;
        assert_eq!(positions.local_screen_x(1000), 400);
    }

    #[test]
    fn host_cat_appears_in_preview_only_when_near_visitor() {
        let wallpaper = fill(1000, 80, BLUE);
        let host_cat = fill(10, 10, ORANGE);
        let mut positions = CatPositions { local: 0.2, visitor: 0.5 };
        let preview = VisitPreview::new(100, 80).unwrap();
        let frame = |p: &CatPositions| {
            preview
                .frame(
                    &wallpaper,
                    (p.visitor_screen_x(1000), 40),
                    &[(&host_cat, p.local_screen_x(1000) - 5, 30)],
                    |_| Err("x".into()),
                )
                .unwrap()
        };
        assert_eq!(frame(&positions).get_pixel(65, 35).0, [0, 0, 255]);
        positions.local = 0.52;
        assert_eq!(frame(&positions).get_pixel(65, 35).0, [255, 165, 0]);
    }

    #[test]
    fn cat_at_screen_edge_is_visible_without_leaking_apps() {
        let wallpaper = fill(100, 80, BLUE);
        let cat = fill(20, 20, ORANGE);
        let preview = VisitPreview::new(40, 30).unwrap();
        let frame = preview
            .frame(&wallpaper, (0, 79), &[(&cat, -10, 60)], |_| panic!("預設模式不得擷取應用程式"))
            .unwrap();
        assert_eq!(frame.get_pixel(0, 10).0, [255, 165, 0]);
    }

    #[test]
    fn stop_sharing_rejects_older_captured_frames() {
        let mut receipt = PreviewReceipt::default();
        assert!(receipt.accept_frame(0, false));
        receipt.change_mode(1, true);
        assert!(receipt.accept_frame(1, true));
        receipt.change_mode(2, false);
        assert!(!receipt.accept_frame(1, true));
        assert!(receipt.accept_frame(2, false));
    }

    #[test]
    fn half_transparent_sprites_blend() {
        let mut base = fill(1, 1, Rgba([0, 0, 0, 255]));
        composite(&mut base, &fill(1, 1, Rgba([255, 255, 255, 128])), 0, 0);
        assert_eq!(base.get_pixel(0, 0).0, [128, 128, 128, 255]);
    }
}
