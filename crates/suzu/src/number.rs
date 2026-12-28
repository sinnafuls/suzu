//! Number cells: click to type, drag sideways to scrub, scroll to step.

use std::ops::RangeInclusive;

use eframe::egui::{
    Align2, Color32, CursorIcon, Event, Id, Key, Modifiers, MouseWheelUnit, Rect, Response, Sense,
    StrokeKind, TextEdit, Ui, WidgetInfo, text::CCursorRange, vec2,
};
use suzu_core::{FREQ_RANGE, GAIN_RANGE, PREAMP_RANGE, Q_RANGE};

use crate::theme::*;
use crate::widgets::{focus_ring, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Number {
    Freq,
    Gain,
    Q,
    Preamp,
}

impl Number {
    pub fn range(self) -> RangeInclusive<f64> {
        match self {
            Self::Freq => FREQ_RANGE,
            Self::Gain => GAIN_RANGE,
            Self::Q => Q_RANGE,
            Self::Preamp => PREAMP_RANGE,
        }
    }

    pub fn format(self, value: f64) -> String {
        match self {
            Self::Freq => format!("{} Hz", trim(value, 1)),
            Self::Gain if value.abs() < 0.05 => "0.0 dB".into(),
            Self::Gain => format!("{value:+.1} dB").replace('-', "\u{2212}"),
            Self::Preamp if value.abs() < 0.05 => "0.0 dB".into(),
            Self::Preamp => format!("{value:.1} dB").replace('-', "\u{2212}"),
            Self::Q => format!("{value:.2}"),
        }
    }

    /// What the text box starts with: the exact value, without its unit.
    fn edit_text(self, value: f64) -> String {
        match self {
            Self::Freq => trim(value, 3),
            _ => trim(value, 4),
        }
    }

    /// Reads `3k`, `3000`, `-2.5`, `2,5` or `105 Hz`, and clamps to the range.
    pub fn parse(self, text: &str) -> Option<f64> {
        let text = text
            .trim()
            .to_ascii_lowercase()
            .replace('\u{2212}', "-")
            .replace(',', ".");
        let unit = match self {
            Self::Freq => "hz",
            Self::Gain | Self::Preamp => "db",
            Self::Q => "q",
        };
        let text = text.strip_suffix(unit).unwrap_or(&text).trim_end();
        let (text, scale) = match text.strip_suffix('k') {
            Some(text) if self == Self::Freq => (text.trim_end(), 1000.0),
            _ => (text, 1.0),
        };
        let value: f64 = text.parse().ok()?;
        let range = self.range();
        value
            .is_finite()
            .then(|| (value * scale).clamp(*range.start(), *range.end()))
    }

    /// Moves a value by a number of steps, without rounding.
    pub fn step(self, value: f64, steps: f64, fine: bool) -> f64 {
        let steps = if fine { steps * 0.1 } else { steps };
        let moved = match self {
            Self::Freq => value * 2f64.powf(steps / 12.0),
            Self::Gain | Self::Preamp => value + 0.5 * steps,
            Self::Q => value * 1.1f64.powf(steps),
        };
        let range = self.range();
        moved.clamp(*range.start(), *range.end())
    }

    /// Rounds to what the table shows.
    pub fn round(self, value: f64) -> f64 {
        let unit = match self {
            Self::Freq if value < 100.0 => 10.0,
            Self::Freq => 1.0,
            Self::Gain | Self::Preamp => 10.0,
            Self::Q => 100.0,
        };
        let range = self.range();
        ((value * unit).round() / unit).clamp(*range.start(), *range.end())
    }
}

fn trim(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text,
    }
}

/// Wheel notches turned this frame. Shift can turn them sideways.
pub fn wheel_steps(ui: &Ui) -> f64 {
    ui.input(|input| {
        let steps = input.events.iter().map(|event| match event {
            Event::MouseWheel { unit, delta, .. } => {
                let amount = delta.x + delta.y;
                match unit {
                    MouseWheelUnit::Point => amount / 40.0,
                    MouseWheelUnit::Line => amount,
                    MouseWheelUnit::Page => amount * 10.0,
                }
            }
            _ => 0.0,
        });
        f64::from(steps.sum::<f32>())
    })
}

/// Draws and edits one number. The response is marked changed when `value` is.
pub fn number_at(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    number: Number,
    value: &mut f64,
    name: &str,
    color: Color32,
) -> Response {
    let before = *value;
    // Focus and typing share one ID, so Tab goes straight into typing.
    let typing = ui.is_enabled()
        && ui.memory_mut(|memory| {
            memory.interested_in_focus(id, ui.layer_id());
            memory.has_focus(id)
        });
    let mut response = if typing {
        type_number(ui, rect, id, number, value)
    } else {
        finish_typing(ui, id, number, value);
        let response = ui.interact(rect, id, Sense::click_and_drag());
        if response.clicked() {
            response.request_focus();
        }
        let raw_id = id.with("raw");
        if response.drag_started() {
            ui.data_mut(|data| data.insert_temp(raw_id, *value));
        }
        if response.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let raw = ui.data(|data| data.get_temp(raw_id)).unwrap_or(*value);
            let raw = number.step(raw, f64::from(response.drag_delta().x) / 8.0, fine);
            ui.data_mut(|data| data.insert_temp(raw_id, raw));
            if response.drag_delta().x != 0.0 {
                *value = number.round(raw);
            }
        }
        if response.hovered() {
            ui.painter().rect_filled(rect.shrink(1.0), RADIUS, SELECTED);
            let steps = wheel_steps(ui);
            if steps != 0.0 {
                let fine = ui.input(|i| i.modifiers.shift);
                *value = nudge(number, *value, steps, fine);
            }
            // The list must not scroll away under the pointer.
            ui.input_mut(|i| i.smooth_scroll_delta = vec2(0.0, 0.0));
        }
        let shown = number.format(*value);
        text(
            ui,
            rect.shrink2(vec2(8.0, 0.0)),
            Align2::RIGHT_CENTER,
            &shown,
            body(),
            color,
        );
        response.on_hover_cursor(CursorIcon::ResizeHorizontal)
    };
    response.widget_info(|| {
        let mut info = WidgetInfo::drag_value(ui.is_enabled(), *value);
        info.label = Some(name.to_owned());
        info
    });
    if *value != before {
        response.mark_changed();
    }
    response
}

/// Steps and rounds, but always moves by at least the last digit shown.
fn nudge(number: Number, value: f64, steps: f64, fine: bool) -> f64 {
    let next = number.round(number.step(value, steps, fine));
    if next != value {
        return next;
    }
    let digit = match number {
        Number::Freq if value >= 100.0 => 1.0,
        Number::Q => 0.01,
        _ => 0.1,
    };
    number.round(value + digit * steps.signum())
}

fn type_number(ui: &mut Ui, rect: Rect, id: Id, number: Number, value: &mut f64) -> Response {
    let text_id = id.with("text");
    let stored: Option<String> = ui.data(|data| data.get_temp(text_id));
    let fresh = stored.is_none();
    let mut typed = stored.unwrap_or_else(|| number.edit_text(*value));

    let (steps, fine) = ui.input_mut(|input| {
        let mut count = |modifiers| {
            input.count_and_consume_key(modifiers, Key::ArrowUp) as f64
                - input.count_and_consume_key(modifiers, Key::ArrowDown) as f64
        };
        let fine = count(Modifiers::SHIFT);
        (count(Modifiers::NONE) + fine, fine != 0.0)
    });
    if steps != 0.0 {
        let from = number.parse(&typed).unwrap_or(*value);
        *value = nudge(number, from, steps, fine);
        typed = number.edit_text(*value);
    }

    ui.painter().rect_filled(rect.shrink(1.0), RADIUS, BG);
    let mut response = ui.put(
        rect,
        TextEdit::singleline(&mut typed)
            .id(id)
            .font(body())
            .text_color(TEXT)
            .frame(eframe::egui::Frame::NONE.inner_margin(eframe::egui::Margin::symmetric(8, 0)))
            .align(Align2::RIGHT_CENTER)
            .desired_width(rect.width())
            .min_size(rect.size())
            .char_limit(24),
    );
    if fresh || steps != 0.0 {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let all = CCursorRange::select_all_str(&typed);
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
    }
    let wrong = number.parse(&typed).is_none();
    ui.data_mut(|data| data.insert_temp(text_id, typed));

    let cell = rect.shrink(3.0);
    if wrong {
        ui.painter()
            .rect_stroke(cell, RADIUS, line(ERR), StrokeKind::Inside);
        response = response.on_hover_text("Not a number");
    }
    focus_ring(ui, &response, cell, RADIUS);
    if response.lost_focus() {
        finish_typing(ui, id, number, value);
    }
    response
}

/// Takes over what was typed once focus has left. Escape and text that is not a
/// number leave the value as it was.
fn finish_typing(ui: &Ui, id: Id, number: Number, value: &mut f64) {
    let typed = ui.data_mut(|data| data.remove_temp::<String>(id.with("text")));
    if let Some(typed) = typed
        && !ui.input(|i| i.key_pressed(Key::Escape))
        // Leaving without typing must not round an imported value.
        && typed != number.edit_text(*value)
        && let Some(parsed) = number.parse(&typed)
    {
        *value = parsed;
    }
}

#[cfg(test)]
mod tests {
    use super::Number::*;

    #[test]
    fn typed_numbers() {
        assert_eq!(Freq.parse("3k"), Some(3000.0));
        assert_eq!(Freq.parse("3000"), Some(3000.0));
        assert_eq!(Freq.parse(" 1.5 kHz "), Some(1500.0));
        assert_eq!(Freq.parse("105 Hz"), Some(105.0));
        assert_eq!(Gain.parse("-2.5"), Some(-2.5));
        assert_eq!(Gain.parse("\u{2212}2,5 dB"), Some(-2.5));
        assert_eq!(Q.parse(".7"), Some(0.7));
        assert_eq!(Freq.parse("90k"), Some(20_000.0));
        assert_eq!(Gain.parse("99"), Some(24.0));
        for bad in ["", "abc", "nan", "inf", "3k", "1 2", "--1"] {
            assert_eq!(Gain.parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn shown_numbers() {
        assert_eq!(Freq.format(105.0), "105 Hz");
        assert_eq!(Freq.format(20.5), "20.5 Hz");
        assert_eq!(Freq.format(20_000.0), "20000 Hz");
        assert_eq!(Gain.format(5.5), "+5.5 dB");
        assert_eq!(Gain.format(-2.5), "\u{2212}2.5 dB");
        assert_eq!(Gain.format(-0.01), "0.0 dB");
        assert_eq!(Preamp.format(-6.2), "\u{2212}6.2 dB");
        assert_eq!(Q.format(0.7), "0.70");
    }

    #[test]
    fn every_step_moves_and_stays_in_range() {
        for number in [Freq, Gain, Q, Preamp] {
            let range = number.range();
            for fine in [false, true] {
                let mut value = *range.start();
                let mut count = 0;
                while value < *range.end() {
                    let next = super::nudge(number, value, 1.0, fine);
                    assert!(
                        next > value && next <= *range.end(),
                        "{number:?} {value} {next}"
                    );
                    value = next;
                    count += 1;
                    assert!(count < 20_000);
                }
            }
        }
    }
}
