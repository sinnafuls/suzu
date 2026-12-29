//! The design's 16 px line icons, drawn from its own SVG paths.

use std::f32::consts::{PI, TAU};

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Check,
    ChevronDown,
    ChevronRight,
    Close,
    Done,
    Error,
    External,
    Folder,
    Headphones,
    Minimise,
    Plus,
    Power,
    Refresh,
    Search,
    Settings,
    Warning,
}

impl Icon {
    const fn path(self) -> &'static str {
        match self {
            Self::Check => "M3 8.5L6.5 12 13 4.5",
            Self::ChevronDown => "M4 6l4 4 4-4",
            Self::ChevronRight => "M6 4l4 4-4 4",
            Self::Close => "M4 4l8 8M12 4l-8 8",
            Self::Done => "M8 14A6 6 0 1 0 8 2a6 6 0 0 0 0 12zM5.4 8.2l1.8 1.8 3.4-3.8",
            Self::Error => "M8 14A6 6 0 1 0 8 2a6 6 0 0 0 0 12zM6 6l4 4M10 6l-4 4",
            Self::External => "M9 3h4v4M13 3L7.5 8.5M11 9.5V13H3V5h3.5",
            Self::Headphones => "M3 10V8a5 5 0 0 1 10 0v2M3 9.5h2v4H3zM11 9.5h2v4h-2z",
            Self::Refresh => "M13 8a5 5 0 1 1-1.6-3.7M13 2.5v2.6h-2.6",
            Self::Folder => "M2 4h4.5L8 5.5h6V13H2z",
            Self::Minimise => "M3.5 12h9",
            Self::Plus => "M8 3v10M3 8h10",
            Self::Power => "M8 2.5v5M4.8 4.2a5 5 0 1 0 6.4 0",
            Self::Search => "M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM10.3 10.3L13.5 13.5",
            Self::Settings => {
                "M6.8 1.67h2.4l0.4 1.93 1.33 0.73 1.87-0.6 1.2 2.07-1.47 1.33v1.73l1.47 1.33-1.2 2.07-1.87-0.6-1.33 0.73-0.4 1.93h-2.4l-0.4-1.93-1.33-0.73-1.870.6L2 10.2l1.47-1.33v-1.73L2 5.8l1.2-2.07 1.870.6 1.33-0.73zM8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4z"
            }
            Self::Warning => "M8 2.5l6.2 11H1.8zM8 6.5v3.2M8 11.5v.2",
        }
    }

    /// Draws the icon centred at `center`, `size` points wide.
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let scale = size / 16.0;
        let rect = Rect::from_center_size(center, Vec2::splat(size));
        let stroke = Stroke::new(1.4 * scale.max(0.85), color);
        for (mut points, closed) in parse(self.path()) {
            for point in &mut points {
                *point = rect.min + point.to_vec2() * scale;
            }
            painter.add(if closed {
                Shape::closed_line(points, stroke)
            } else {
                Shape::line(points, stroke)
            });
        }
    }
}

/// The part of SVG path syntax the icons use: M, L, H, V, A and Z, with
/// circular arcs only. Each result is a line and whether it is closed.
fn parse(path: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut lines: Vec<(Vec<Pos2>, bool)> = Vec::new();
    let mut at = Pos2::ZERO;
    let mut command = 'M';
    let mut rest = path;
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let Some(first) = rest.chars().next() else {
            return lines;
        };
        if first.is_ascii_alphabetic() {
            command = first;
            rest = &rest[1..];
            if command.eq_ignore_ascii_case(&'z')
                && let Some((points, closed)) = lines.last_mut()
            {
                *closed = true;
                at = points[0];
            }
            continue;
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative { at.to_vec2() } else { Vec2::ZERO };
        let mut number = || take_number(&mut rest);
        let target = match command.to_ascii_uppercase() {
            'H' => pos2(number() + base.x, at.y),
            'V' => pos2(at.x, number() + base.y),
            'A' => {
                let radius = number();
                let (_, _) = (number(), number());
                let (large, sweep) = (number() != 0.0, number() != 0.0);
                let end = pos2(number(), number()) + base;
                if let Some((points, _)) = lines.last_mut() {
                    arc(points, at, end, radius, large, sweep);
                }
                end
            }
            _ => pos2(number(), number()) + base,
        };
        if command.eq_ignore_ascii_case(&'m') {
            lines.push((vec![target], false));
            // More pairs after a move are lines.
            command = if relative { 'l' } else { 'L' };
        } else if !command.eq_ignore_ascii_case(&'a')
            && let Some((points, _)) = lines.last_mut()
        {
            points.push(target);
        }
        at = target;
    }
}

/// Takes one number. `1.870.6` is two of them, as SVG allows.
fn take_number(text: &mut &str) -> f32 {
    *text = text.trim_start_matches([' ', ',']);
    let mut dot = false;
    let end = text
        .char_indices()
        .find(|&(i, c)| match c {
            '-' => i > 0,
            '.' => std::mem::replace(&mut dot, true),
            _ => !c.is_ascii_digit(),
        })
        .map_or(text.len(), |(i, _)| i);
    let (number, rest) = text.split_at(end);
    // Always moves on, so a bad path cannot loop for ever.
    *text = if end == 0 {
        text.get(1..).unwrap_or("")
    } else {
        rest
    };
    number.parse().unwrap_or(0.0)
}

fn arc(points: &mut Vec<Pos2>, from: Pos2, to: Pos2, radius: f32, large: bool, sweep: bool) {
    let half = (to - from) / 2.0;
    let radius = radius.max(half.length());
    let height = (radius * radius - half.length_sq()).max(0.0).sqrt();
    let side = if large == sweep { -1.0 } else { 1.0 };
    let normal = vec2(-half.y, half.x).normalized();
    let center = from + half + normal * height * side;
    let start = (from - center).angle();
    let mut turn = (to - center).angle() - start;
    if sweep && turn <= 0.0 {
        turn += TAU;
    } else if !sweep && turn >= 0.0 {
        turn -= TAU;
    }
    let steps = (turn.abs() / (PI / 12.0)).ceil().max(1.0) as usize;
    points.extend(
        (1..=steps).map(|i| center + radius * Vec2::angled(start + turn * i as f32 / steps as f32)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_stays_inside_its_box() {
        for icon in [
            Icon::Check,
            Icon::ChevronDown,
            Icon::ChevronRight,
            Icon::Close,
            Icon::Done,
            Icon::Error,
            Icon::Minimise,
            Icon::External,
            Icon::Folder,
            Icon::Headphones,
            Icon::Refresh,
            Icon::Plus,
            Icon::Power,
            Icon::Search,
            Icon::Settings,
            Icon::Warning,
        ] {
            let lines = parse(icon.path());
            assert!(!lines.is_empty());
            for point in lines.iter().flat_map(|(points, _)| points) {
                assert!(
                    (0.0..=16.0).contains(&point.x) && (0.0..=16.0).contains(&point.y),
                    "{icon:?} {point:?}"
                );
            }
        }
    }

    #[test]
    fn arcs_go_the_right_way_round() {
        // Two half circles around (8, 8): the hole in the settings icon.
        let lines = parse("M8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4z");
        let (points, closed) = &lines[0];
        assert!(*closed && points.len() > 20);
        assert!(
            points
                .iter()
                .all(|p| (p.distance(pos2(8.0, 8.0)) - 2.0).abs() < 1e-3)
        );
        assert!(points.iter().any(|p| p.x > 9.9) && points.iter().any(|p| p.x < 6.1));
    }

    #[test]
    fn large_arcs_go_the_long_way() {
        // Most of a circle around (8, 8): the refresh icon.
        let lines = parse("M13 8a5 5 0 1 1-1.464-3.536");
        let points = &lines[0].0;
        assert!(
            points
                .iter()
                .all(|p| (p.distance(pos2(8.0, 8.0)) - 5.0).abs() < 0.01)
        );
        assert!(points.iter().any(|p| p.x < 3.1) && points.iter().any(|p| p.y > 12.9));
    }
}
