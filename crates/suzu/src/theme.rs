//! Colours, fonts and sizes. The same tokens as egui-kit, the template of all
//! our apps (github.com/sinnafuls/egui-template), in its Black theme.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak,
    Margin, Shadow, Stroke, TextStyle, Theme, Visuals, epaint::text::VariationCoords, vec2,
};

// Five colours make the theme. The rest is mixed from them.
pub const BG: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
pub const SURFACE: Color32 = Color32::from_rgb(0x0b, 0x0b, 0x0c);
pub const TEXT: Color32 = Color32::from_rgb(0xf3, 0xf3, 0xf4);
pub const ACCENT: Color32 = TEXT;
pub const BORDER: Color32 = Color32::from_rgb(0x28, 0x28, 0x2b);

pub const ON_ACCENT: Color32 = Color32::BLACK;
pub const TEXT2: Color32 = mix(TEXT, 82);
pub const TEXT3: Color32 = mix(TEXT, 65);
pub const SELECTED: Color32 = mix(TEXT, 12);
pub const HOVER: Color32 = mix(TEXT, 6);
pub const ROW_LINE: Color32 = mix(BORDER, 62);
pub const SUCCESS: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x8a);
pub const WARN: Color32 = Color32::from_rgb(0xf5, 0xb1, 0x4c);
pub const ERR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x7a);
pub const CLOSE_HOVER: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);

pub const TITLE_BAR: f32 = 40.0;
pub const SIDEBAR: f32 = 168.0;
pub const SIDEBAR_COLLAPSED: f32 = 48.0;
/// Below this width the sidebar shows icons only.
pub const NARROW: f32 = 1000.0;
pub const ACTION_BAR: f32 = 48.0;
pub const CONTROL: f32 = 28.0;
pub const GROUP_ROW: f32 = 28.0;
pub const TABLE_ROW: f32 = 32.0;
pub const TABLE_HEADER: f32 = 28.0;
pub const SETTING_ROW: f32 = 40.0;
pub const PAGE_MARGIN: f32 = 16.0;
pub const PAGE_WIDTH: f32 = 720.0;
pub const ICON: f32 = 16.0;
pub const RADIUS: u8 = 6;
pub const CARD_RADIUS: u8 = 8;
pub const DIALOG_RADIUS: u8 = 10;
pub const SWITCH_SECONDS: f32 = 0.1;

pub const DISABLED: f32 = 0.4;

const MEDIUM: &str = "medium";
const SEMIBOLD: &str = "semibold";

/// `percent` of `color` over the background.
const fn mix(color: Color32, percent: u32) -> Color32 {
    const fn channel(from: u8, to: u8, percent: u32) -> u8 {
        ((from as u32 * (100 - percent) + to as u32 * percent + 50) / 100) as u8
    }
    Color32::from_rgb(
        channel(BG.r(), color.r(), percent),
        channel(BG.g(), color.g(), percent),
        channel(BG.b(), color.b(), percent),
    )
}

pub fn line(color: Color32) -> Stroke {
    Stroke::new(1.0, color)
}

pub fn body() -> FontId {
    FontId::new(13.0, FontFamily::Proportional)
}

pub fn small() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}

pub fn medium() -> FontId {
    FontId::new(13.0, FontFamily::Name(MEDIUM.into()))
}

pub fn page_title() -> FontId {
    FontId::new(14.0, FontFamily::Name(SEMIBOLD.into()))
}

pub fn dialog_title() -> FontId {
    FontId::new(15.0, FontFamily::Name(SEMIBOLD.into()))
}

pub fn apply(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, small()),
            (TextStyle::Body, body()),
            (TextStyle::Button, medium()),
            (TextStyle::Heading, dialog_title()),
            (TextStyle::Monospace, body()),
        ]
        .into();
        style.animation_time = 0.0;
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.interact_size.y = CONTROL;
        style.spacing.menu_margin = Margin::same(4);
        style.interaction.selectable_labels = false;
        style.visuals = visuals();
    });
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.weak_text_color = Some(TEXT3);
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = BG;
    v.window_stroke = line(BORDER);
    v.window_corner_radius = CornerRadius::same(DIALOG_RADIUS);
    v.menu_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.selection.bg_fill = mix(ACCENT, 30);
    v.selection.stroke = line(TEXT);
    v.disabled_alpha = DISABLED;
    v.text_cursor.blink = false;
    v.text_cursor.stroke = line(TEXT);
    v
}

fn fonts() -> FontDefinitions {
    // The defaults stay behind ours, for characters Hanken Grotesk lacks.
    let mut fonts = FontDefinitions::default();
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    for (family, name, weight) in [
        (FontFamily::Proportional, "regular", 400.0),
        (FontFamily::Name(MEDIUM.into()), MEDIUM, 500.0),
        (FontFamily::Name(SEMIBOLD.into()), SEMIBOLD, 600.0),
    ] {
        let data = FontData::from_static(include_bytes!(
            "../../../assets/fonts/HankenGrotesk[wght].ttf"
        ))
        .tweak(FontTweak {
            coords: VariationCoords::new([(b"wght", weight)]),
            ..FontTweak::default()
        });
        let key = format!("hanken-{name}");
        fonts.font_data.insert(key.clone(), Arc::new(data));
        let mut list = vec![key];
        list.extend(fallbacks.iter().cloned());
        fonts.families.insert(family, list);
    }
    fonts
}
