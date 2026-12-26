//! Preview and customize fur templates for the desktop cat.

use eframe::egui::{self, Color32, Vec2};
use image::RgbaImage;

use crate::term::animation::Frame;
use crate::term::appearance::{Coat, Pattern, presets, save_coat};
use crate::term::poses::{Anim, Node, STAND};
use crate::visit::cat_image::cat_sprite;

/// The standing cat in this coat, trimmed to its visible pixels.
pub fn preview_image(coat: &Coat) -> RgbaImage {
    let frame = Frame::new(STAND, Node::Stand, 0.0, 1.0, Anim::Still);
    let image = cat_sprite(&frame, 96, 64, 2.0, Some(coat));
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if p[3] != 0 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x0 >= x1 {
        return image;
    }
    image::imageops::crop_imm(&image, x0, y0, x1 - x0, y1 - y0).to_image()
}

fn color32(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub struct CoatEditor {
    pub coat: Coat,
    shown: Option<(Coat, egui::TextureHandle)>,
    error: Option<String>,
}

impl CoatEditor {
    pub fn new(coat: Option<Coat>) -> CoatEditor {
        CoatEditor {
            coat: coat.unwrap_or_default(),
            shown: None,
            error: None,
        }
    }

    pub fn preset_name(&self) -> &'static str {
        presets().into_iter().find(|(_, p)| *p == self.coat).map_or("自訂", |(name, _)| name)
    }

    /// `Some(Some(coat))` once applied, `Some(None)` when cancelled.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Option<Coat>> {
        let mut outcome = None;
        let mut open = true;
        egui::Window::new("自訂貓咪外觀")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(248.0, 180.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 8.0, Color32::from_rgb(0x34, 0x31, 0x3b));
                    if self.shown.as_ref().is_none_or(|(c, _)| *c != self.coat) {
                        let image = preview_image(&self.coat);
                        let pixels = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
                        self.shown = Some((self.coat, ctx.load_texture("coat-preview", pixels, egui::TextureOptions::NEAREST)));
                    }
                    let (_, texture) = self.shown.as_ref().unwrap();
                    let size = texture.size_vec2();
                    let scale = (224.0 / size.x).min(156.0 / size.y);
                    ui.painter().image(
                        texture.id(),
                        egui::Rect::from_center_size(rect.center(), size * scale),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    egui::Grid::new("coat").num_columns(2).show(ui, |ui| {
                        ui.label("花色模板");
                        egui::ComboBox::from_id_salt("presets").selected_text(self.preset_name()).show_ui(ui, |ui| {
                            ui.label("自訂");
                            for (name, preset) in presets() {
                                if ui.selectable_label(preset == self.coat, name).clicked() {
                                    self.coat = preset;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("花紋樣式");
                        let current = Pattern::ALL.iter().find(|(p, _)| *p == self.coat.pattern).map_or("", |(_, n)| n);
                        egui::ComboBox::from_id_salt("pattern").selected_text(current).show_ui(ui, |ui| {
                            for (pattern, name) in Pattern::ALL {
                                ui.selectable_value(&mut self.coat.pattern, pattern, name);
                            }
                        });
                        ui.end_row();
                        for (label, solid_disables, value) in [("主要毛色", false, 0), ("花紋色", true, 1)] {
                            ui.label(label);
                            let field = if value == 0 { &mut self.coat.main } else { &mut self.coat.stripe };
                            let mut color = color32(*field);
                            ui.add_enabled_ui(!(solid_disables && self.coat.pattern == Pattern::Solid), |ui| {
                                ui.horizontal(|ui| {
                                    if egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::Opaque).changed() {
                                        *field = (color.r() as u32) << 16 | (color.g() as u32) << 8 | color.b() as u32;
                                    }
                                    ui.label(format!("#{:06X}", *field));
                                });
                            });
                            ui.end_row();
                        }
                        for (label, field) in [
                            ("白胸範圍", &mut self.coat.chest),
                            ("前腳白襪高度", &mut self.coat.front),
                            ("後腳白襪高度", &mut self.coat.rear),
                            ("白尾尖長度", &mut self.coat.tip),
                        ] {
                            ui.label(label);
                            ui.add(egui::Slider::new(field, 0..=100).show_value(false));
                            ui.end_row();
                        }
                    });
                });
                if let Some(error) = &self.error {
                    ui.colored_label(Color32::from_rgb(220, 80, 80), format!("無法儲存外觀：{error}"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("套用外觀").clicked() {
                        match save_coat(&self.coat) {
                            Ok(()) => outcome = Some(Some(self.coat)),
                            Err(e) => self.error = Some(e.to_string()),
                        }
                    }
                    if ui.button("取消").clicked() {
                        outcome = Some(None);
                    }
                });
            });
        if !open {
            outcome = Some(None);
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_recognized_and_previewed() {
        let mut editor = CoatEditor::new(None);
        assert_eq!(editor.preset_name(), "橘虎斑");
        editor.coat.chest = 99;
        assert_eq!(editor.preset_name(), "自訂");
        for (_, preset) in presets() {
            let image = preview_image(&preset);
            assert!(image.width() < 96 && image.height() < 64 && image.pixels().all(|_| true));
        }
    }
}
