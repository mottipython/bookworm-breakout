//! Colours, fonts and the sticker-style widgets.
use eframe::egui;

pub const PLUM: egui::Color32 = egui::Color32::from_rgb(0x1c, 0x15, 0x30);
pub const CARD: egui::Color32 = egui::Color32::from_rgb(0x2b, 0x21, 0x47);
pub const RAISED: egui::Color32 = egui::Color32::from_rgb(0x41, 0x32, 0x69);
pub const ORANGE: egui::Color32 = egui::Color32::from_rgb(0xff, 0x9f, 0x43);
pub const TEAL: egui::Color32 = egui::Color32::from_rgb(0x2b, 0xd4, 0xc4);
pub const PINK: egui::Color32 = egui::Color32::from_rgb(0xff, 0x5c, 0x7a);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(0xf3, 0xee, 0xff);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(0xad, 0xa2, 0xc9);
pub const ICON: &[u8] = include_bytes!("../../../assets/icon.png");

pub fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let comfortaa = egui::FontData::from_static(include_bytes!("../../../assets/Comfortaa-Bold.otf"));
    fonts.font_data.insert("comfortaa".into(), comfortaa.into());
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "comfortaa".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        for (name, size) in [
            (TextStyle::Body, 15.0),
            (TextStyle::Button, 15.0),
            (TextStyle::Heading, 22.0),
            (TextStyle::Small, 12.5),
        ] {
            style.text_styles.insert(name, FontId::new(size, Proportional));
        }
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 8.0);
        style.spacing.interact_size.y = 34.0;
        style.spacing.icon_width = 18.0;
        let v = &mut style.visuals;
        v.panel_fill = PLUM;
        v.window_fill = CARD;
        v.extreme_bg_color = egui::Color32::from_rgb(0x14, 0x0f, 0x24);
        v.selection.bg_fill = ORANGE;
        v.selection.stroke.color = PLUM;
        v.hyperlink_color = TEAL;
        let w = &mut v.widgets;
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            state.corner_radius = 17.into();
            state.fg_stroke.color = TEXT;
        }
        w.noninteractive.bg_stroke.color = RAISED;
        for (state, fill) in [
            (&mut w.inactive, RAISED),
            (&mut w.hovered, egui::Color32::from_rgb(0x55, 0x42, 0x88)),
            (&mut w.active, RAISED),
            (&mut w.open, RAISED),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
        }
        w.hovered.bg_stroke.color = TEAL;
    });
}

/// The one orange button on each screen.
pub fn primary(ui: &mut egui::Ui, text: &str) -> bool {
    let text = egui::RichText::new(text).color(PLUM).strong();
    let button = egui::Button::new(text.size(17.0))
        .fill(ORANGE)
        .stroke((3.0, PINK))
        .min_size(egui::vec2(0.0, 42.0));
    ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A sticker: thick outline and a hard drop shadow.
pub fn card(ui: &mut egui::Ui, edge: egui::Color32, body: impl FnOnce(&mut egui::Ui)) {
    let color = edge.gamma_multiply(0.35);
    let shadow = egui::Shadow {
        offset: [5, 5],
        blur: 0,
        spread: 0,
        color,
    };
    let sticker = egui::Frame::new()
        .fill(CARD)
        .stroke((3.0, edge))
        .shadow(shadow)
        .corner_radius(18)
        .inner_margin(16);
    sticker.show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

pub fn step(ui: &mut egui::Ui, number: u8, title: &str, done: bool) {
    let (mark, color) = if done { ("nailed it", TEAL) } else { ("your move", PINK) };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("{number}.  {title}")).heading());
        ui.label(egui::RichText::new(mark).small().color(color));
    });
}

pub fn folder_row(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized([100.0, 34.0], egui::Label::new(egui::RichText::new(label).color(MUTED)));
        let width = (ui.available_width() - 100.0).max(120.0);
        if ui
            .add(egui::TextEdit::singleline(value).desired_width(width).margin(8))
            .lost_focus()
        {
            changed = true;
        }
        if ui.button("Browse").clicked()
            && let Some(dir) = rfd::FileDialog::new().set_directory(&*value).pick_folder()
        {
            *value = dir.display().to_string();
            changed = true;
        }
    });
    changed
}
