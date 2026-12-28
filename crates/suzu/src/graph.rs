//! The response graph.

use eframe::egui::{
    Align2, Color32, CursorIcon, Id, Mesh, Pos2, Rect, Response, Role, Shape, Stroke, Ui,
    WidgetInfo, pos2, remap, vec2,
};
use suzu_core::{Band, BandKind, CurvePoint, Eq, MAX_BANDS, response};

use crate::number::{Number, wheel_steps};
use crate::theme::*;
use crate::widgets::text;
use crate::window::MOUSE_ONLY;

const GRAB_RADIUS: f32 = 12.0;
const LABELS: [(f64, &str); 10] = [
    (20.0, "20"),
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1_000.0, "1k"),
    (2_000.0, "2k"),
    (5_000.0, "5k"),
    (10_000.0, "10k"),
    (20_000.0, "20k"),
];

/// What the graph remembers between frames.
#[derive(Default)]
pub struct GraphState {
    drag: Option<Drag>,
    wide: bool,
}

struct Drag {
    band: usize,
    /// Unrounded, so slow and fine drags still add up.
    freq: f64,
    gain: f64,
}

/// Where the plot is, and how to turn values into positions.
#[derive(Clone, Copy)]
struct Plot {
    rect: Rect,
    top_db: f64,
}

impl Plot {
    fn x(&self, freq: f64) -> f32 {
        let t = (freq / 20.0).ln() / 1000f64.ln();
        self.rect.left() + self.rect.width() * t as f32
    }

    fn y(&self, gain: f64) -> f32 {
        let range = self.top_db as f32;
        remap(
            gain as f32,
            -range..=range,
            self.rect.bottom()..=self.rect.top(),
        )
    }

    fn freq(&self, x: f32) -> f64 {
        20.0 * 1000f64.powf(f64::from((x - self.rect.left()) / self.rect.width()))
    }

    fn gain(&self, y: f32) -> f64 {
        f64::from((self.rect.center().y - y) / self.rect.height()) * 2.0 * self.top_db
    }

    fn at(&self, band: &Band) -> Pos2 {
        pos2(self.x(band.freq_hz), self.y(band.gain_db))
    }
}

/// Draws the EQ, and edits it when `editable`.
pub fn graph(
    ui: &mut Ui,
    area: Rect,
    state: &mut GraphState,
    eq: &mut Eq,
    selected: &mut Option<usize>,
    editable: bool,
    sample_rate: f64,
) -> Response {
    let rect = Rect::from_min_max(area.min + vec2(44.0, 14.0), area.max - vec2(16.0, 26.0));
    let response = ui.interact(area, Id::unique("graph"), MOUSE_ONLY);
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Response graph"));

    let curve = response_or_flat(&eq.bands, sample_rate);
    let highest = curve
        .iter()
        .map(|p| p.gain_db.abs())
        .chain(eq.bands.iter().map(|b| b.gain_db.abs()))
        .fold(0.0, f64::max);
    // Never shrink during a drag: the point would jump away from the pointer.
    state.wide = highest > 12.0 || (state.wide && state.drag.is_some());
    let plot = Plot {
        rect,
        top_db: if state.wide { 24.0 } else { 12.0 },
    };

    let hovered = response.hover_pos().and_then(|at| nearest(&plot, eq, at));
    if editable {
        edit(ui, &response, state, &plot, eq, selected, hovered);
    } else {
        state.drag = None;
        if response.clicked() {
            *selected = hovered;
        }
    }

    // Drawn from the values as they are now, not one frame late.
    let curve = response_or_flat(&eq.bands, sample_rate);
    draw_grid(ui, &plot, area);
    let painter = ui.painter().with_clip_rect(rect.expand2(vec2(1.0, 6.0)));
    let line_of = |points: &[CurvePoint]| -> Vec<Pos2> {
        points
            .iter()
            .map(|p| pos2(plot.x(p.freq_hz), plot.y(p.gain_db)))
            .collect()
    };
    let points = line_of(&curve);
    painter.add(fill(&points, plot.y(0.0)));
    if let Some(band) = selected.and_then(|i| eq.bands.get(i)) {
        let own = response_or_flat(
            &[Band {
                enabled: true,
                ..*band
            }],
            sample_rate,
        );
        painter.add(Shape::line(line_of(&own), line(TEXT3)));
    }
    painter.add(Shape::line(points, Stroke::new(1.5, ACCENT)));

    let painter = ui.painter().with_clip_rect(area);
    for (index, band) in eq.bands.iter().enumerate() {
        let at = plot.at(band);
        let radius = if hovered == Some(index) { 6.0 } else { 5.0 };
        let ring = if band.enabled { ACCENT } else { TEXT3 };
        let fill = if *selected == Some(index) { ring } else { BG };
        painter.circle(at, radius, fill, Stroke::new(1.5, ring));
    }
    response
}

/// No bands is a straight line, and so is anything that cannot be worked out.
fn response_or_flat(bands: &[Band], sample_rate: f64) -> Vec<CurvePoint> {
    response(bands, sample_rate).unwrap_or_else(|_| {
        [20.0, 20_000.0]
            .map(|freq_hz| CurvePoint {
                freq_hz,
                gain_db: 0.0,
            })
            .into()
    })
}

fn nearest(plot: &Plot, eq: &Eq, at: Pos2) -> Option<usize> {
    let distances = eq.bands.iter().map(|b| plot.at(b).distance(at)).enumerate();
    distances
        .filter(|(_, distance)| *distance <= GRAB_RADIUS)
        // The last band is drawn on top, so it wins a tie.
        .min_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(index, _)| index)
}

fn edit(
    ui: &Ui,
    response: &Response,
    state: &mut GraphState,
    plot: &Plot,
    eq: &mut Eq,
    selected: &mut Option<usize>,
    hovered: Option<usize>,
) {
    let fine = ui.input(|i| i.modifiers.shift);
    let pressed_at = ui.input(|i| i.pointer.press_origin());

    if response.drag_started() {
        let band = pressed_at.and_then(|at| nearest(plot, eq, at));
        *selected = band;
        state.drag = band.map(|band| Drag {
            band,
            freq: eq.bands[band].freq_hz,
            gain: eq.bands[band].gain_db,
        });
    }
    if let Some(drag) = &mut state.drag
        && let Some(band) = eq.bands.get_mut(drag.band)
        && response.dragged()
    {
        let delta = response.drag_delta() * if fine { 0.1 } else { 1.0 };
        let octaves = f64::from(delta.x / plot.rect.width()) * 1000f64.log2();
        drag.freq = Number::Freq.step(drag.freq, octaves * 12.0, false);
        let db = f64::from(-delta.y / plot.rect.height()) * 2.0 * plot.top_db;
        drag.gain = Number::Gain.step(drag.gain, db * 2.0, false);
        if delta.x != 0.0 {
            band.freq_hz = Number::Freq.round(drag.freq);
        }
        if delta.y != 0.0 {
            band.gain_db = Number::Gain.round(drag.gain);
        }
    }
    if response.drag_stopped() {
        state.drag = None;
    }

    if response.double_clicked() {
        match hovered {
            Some(index) => eq.bands[index].gain_db = 0.0,
            None => {
                if let Some(at) = response.interact_pointer_pos()
                    && plot.rect.contains(at)
                    && eq.bands.len() < MAX_BANDS
                {
                    *selected = Some(eq.bands.len());
                    eq.bands.push(Band {
                        enabled: true,
                        kind: BandKind::Peak,
                        freq_hz: Number::Freq.round(plot.freq(at.x)),
                        gain_db: Number::Gain.round(plot.gain(at.y)),
                        q: 1.0,
                    });
                }
            }
        }
    } else if response.clicked() {
        *selected = hovered;
    }

    if response.hovered() {
        let steps = wheel_steps(ui);
        let target = hovered.or(*selected);
        if steps != 0.0
            && let Some(index) = target
            && let Some(band) = eq.bands.get_mut(index)
        {
            *selected = Some(index);
            band.q = Number::Q.round(Number::Q.step(band.q, steps, fine));
        }
        if state.drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if hovered.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
    }
}

fn draw_grid(ui: &Ui, plot: &Plot, area: Rect) {
    let painter = ui.painter();
    let step = plot.top_db / 2.0;
    for i in -2..=2 {
        let gain = step * f64::from(i);
        let y = plot.y(gain);
        let color = if i == 0 { BORDER } else { ROW_LINE };
        painter.hline(plot.rect.x_range(), y, line(color));
        let label = match i {
            0 => "0".to_owned(),
            _ => format!("{gain:+}").replace('-', "\u{2212}"),
        };
        let cell = Rect::from_min_max(
            pos2(area.left(), y - 8.0),
            pos2(plot.rect.left() - 8.0, y + 8.0),
        );
        text(ui, cell, Align2::RIGHT_CENTER, &label, small(), TEXT3);
    }
    for (freq, label) in LABELS {
        let x = plot.x(freq);
        painter.vline(x, plot.rect.y_range(), line(ROW_LINE));
        let cell = Rect::from_center_size(pos2(x, plot.rect.bottom() + 14.0), vec2(40.0, 16.0));
        text(ui, cell, Align2::CENTER_CENTER, label, small(), TEXT3);
    }
}

/// The area between the curve and the 0 dB line, at 6% of the accent.
fn fill(points: &[Pos2], zero: f32) -> Shape {
    let color: Color32 = ACCENT.gamma_multiply(0.06);
    let mut mesh = Mesh::default();
    let mut quad = |a: Pos2, b: Pos2| {
        let first = mesh.vertices.len() as u32;
        for at in [a, b, pos2(b.x, zero), pos2(a.x, zero)] {
            mesh.colored_vertex(at, color);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first, first + 2, first + 3);
    };
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if (a.y - zero) * (b.y - zero) < 0.0 {
            let cross = pos2(remap(zero, a.y..=b.y, a.x..=b.x), zero);
            quad(a, cross);
            quad(cross, b);
        } else {
            quad(a, b);
        }
    }
    Shape::mesh(mesh)
}
