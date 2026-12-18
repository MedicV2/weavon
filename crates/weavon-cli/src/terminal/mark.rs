//! A taller version of the folded page in assets/weavon-logo.svg.

use super::reader::Pose;
use weavon::ast::slicing::SliceExt as _;

const QUADRANTS: [char; 16] = [
    ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
];
const HALF_STROKE: f32 = 2.25;
const HALF_WIDTH: f32 = 22.0;
const TOP: f32 = 8.0;
const BOTTOM: f32 = 65.0;
const EAR: f32 = 12.0;
const INK_WIDTH: f32 = 2.0 * (HALF_WIDTH + HALF_STROKE);
const INK_TOP: f32 = TOP - HALF_STROKE;
const INK_HEIGHT: f32 = BOTTOM + HALF_STROKE - INK_TOP;
const CELL_HEIGHT_IN_WIDTHS: f32 = 2.0;
const COS_EYE_TILT: f32 = 0.848;
const SIN_EYE_TILT: f32 = 0.530;
const EYE_X: f32 = 7.5;
const EYE_RX: f32 = 4.55;
const EYE_RY: f32 = 6.6;
const NOSE_RX: f32 = 3.6;
const NOSE_RY: f32 = 2.6;
const CHEEK_X: f32 = 12.12;
const CHEEK_Y: f32 = 52.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ink {
    Paper,
    Fold,
    Nose,
    Crease,
}

struct Page {
    bend: f32,
    arc_stroke: f32,
    eye_x: f32,
    eye_y: f32,
    nose_y: f32,
    detail: bool,
    blush: f32,
    folds: [f32; 2],
    gaze: f32,
    eyes: f32,
    face: f32,
}

fn ear(near: f32, far: f32, fold: f32) -> bool {
    if near <= HALF_STROKE && far >= EAR {
        return true;
    }
    let tip = EAR * fold;
    let dy = tip - EAR;
    let t = ((near * tip + (far - EAR) * dy) / (tip * tip + dy * dy)).clamp(0.0, 1.0);
    let edge = (near - tip * t).powi(2) + (far - EAR - dy * t).powi(2);
    if edge <= HALF_STROKE * HALF_STROKE {
        return true;
    }
    let tip_past_crease = fold > 0.5;
    let underside = near + far >= EAR - HALF_STROKE * std::f32::consts::SQRT_2
        && far <= EAR
        && near * (EAR - tip) <= (EAR - far) * tip;
    tip_past_crease && underside
}

impl Page {
    fn on_sheet(&self, x: f32, y: f32) -> (f32, f32) {
        if self.bend > 0.0 {
            let x = x / (1.0 - 0.5 * self.bend);
            let outer = x.abs() / (INK_WIDTH * 0.5);
            let lift = self.bend * outer * 9.0;
            let bottom = BOTTOM + HALF_STROKE;
            let y = bottom - (bottom - y - lift) / (1.0 - 0.19 * self.bend);
            (x, y)
        } else if self.bend < 0.0 {
            let bottom = BOTTOM + HALF_STROKE;
            let y = bottom - (bottom - y) / (1.0 + 0.34 * self.bend);
            let pleat = (1.0 - ((y - 24.0) / 13.0).abs()).max(0.0);
            (x / (1.0 + 0.26 * self.bend * pleat), y)
        } else {
            (x, y)
        }
    }

    fn crease(&self, x: f32, y: f32) -> bool {
        self.bend > 0.28 && x.abs() < 1.65 && y < TOP + 17.0 * self.bend
            || self.bend < -0.45 && (y - 24.0).abs() < 1.6 && x.abs() > 22.0 + 12.0 * self.bend
    }

    fn ink(&self, x: f32, y: f32) -> bool {
        let (x, y) = self.on_sheet(x, y);
        if x.abs() > INK_WIDTH * 0.5 || !(INK_TOP..=BOTTOM + HALF_STROKE).contains(&y) {
            return false;
        }
        if self.crease(x, y) {
            return true;
        }
        let along = HALF_WIDTH - x.abs();
        let down = y - TOP;
        if along < EAR + HALF_STROKE && down < EAR + HALF_STROKE {
            return ear(
                along.min(down),
                along.max(down),
                self.folds[usize::from(x > 0.0)],
            );
        }
        if along <= HALF_STROKE || down <= HALF_STROKE || y >= BOTTOM - HALF_STROKE {
            return along >= 0.0
                || y <= BOTTOM
                || along * along + (y - BOTTOM).powi(2) <= HALF_STROKE * HALF_STROKE;
        }
        if self.face <= 0.0 {
            return false;
        }
        let dx = self.eye_x - (x - self.gaze * 2.0).abs();
        let dy = y - self.eye_y;
        let eye = if self.eyes < 0.0 {
            dx.abs() <= 5.0 && (dy + self.eyes * (dx * dx * 0.17 - 2.9)).abs() <= self.arc_stroke
        } else {
            let a = COS_EYE_TILT * dx + SIN_EYE_TILT * dy;
            let b = COS_EYE_TILT * dy - SIN_EYE_TILT * dx;
            let h = (self.eyes * EYE_RY).max(1.6);
            let tilted = (a / EYE_RX).powi(2) + (b / h).powi(2);
            let blink = (dx / 5.2).powi(2) + (dy / 1.7).powi(2);
            let open = (self.eyes * 4.0).min(1.0);
            tilted * open + blink * (1.0 - open) <= self.face
        };
        let nose_rx = if self.detail && y > self.nose_y {
            2.38
        } else {
            NOSE_RX
        };
        let nose = ((x - self.gaze) / nose_rx).powi(2) + ((y - self.nose_y) / NOSE_RY).powi(2)
            <= self.face;
        eye || nose || self.cheek(x, y, 2.1 * self.blush, 1.24)
    }

    fn cheek(&self, x: f32, y: f32, rx: f32, ry: f32) -> bool {
        self.blush > 0.0 && (x.abs() - CHEEK_X).abs() < rx && (y - CHEEK_Y).abs() < ry
    }

    fn cell(&self, col: usize, row: usize, width: usize, rows: usize) -> char {
        let mut count = [0; 4];
        let half_width = 3.0 * width as f32;
        let sx = INK_WIDTH / 2.0 / half_width;
        let sy = INK_HEIGHT / (6 * rows) as f32;
        for j in 0..6 {
            let y = INK_TOP + ((row * 6 + j) as f32 + 0.5) * sy;
            for i in 0..6 {
                let x = ((col * 6 + i) as f32 + 0.5 - half_width) * sx;
                count[(j / 3) * 2 + i / 3] += u8::from(self.ink(x, y));
            }
        }
        let mut mask = 0;
        for (bit, samples) in count.into_iter().enumerate() {
            if samples >= 5 {
                mask |= 1 << bit;
            }
        }
        QUADRANTS.copy_at(mask)
    }
}

pub(super) fn height(width: usize) -> usize {
    (width as f32 * INK_HEIGHT / INK_WIDTH / CELL_HEIGHT_IN_WIDTHS) as usize
}

fn page(width: usize, pose: Pose) -> Page {
    let rows = height(width);
    let half_row = INK_HEIGHT / (rows * 2) as f32;
    let align_to_half_rows = |centre: f32, height: f32| {
        let phase = (height / half_row).round() % 2.0 * 0.5;
        INK_TOP + (((centre - INK_TOP) / half_row - phase).round() + phase) * half_row
    };
    let mut eye_y = align_to_half_rows(40.0, 12.2);
    let bend = if width < 20 {
        pose.bend.max(-0.25)
    } else {
        pose.bend
    };
    if width == 12 && bend < 0.0 && pose.eyes < 0.6 {
        let scale = 1.0 + 0.34 * bend;
        let from_base = (BOTTOM + HALF_STROKE - eye_y) * scale;
        let snapped = ((from_base / half_row - 0.5).round() + 0.5) * half_row;
        eye_y = BOTTOM + HALF_STROKE - snapped / scale;
    }
    Page {
        bend,
        arc_stroke: if width <= 12 { 2.4 } else { 1.95 },
        eye_x: if width == 12 { 8.1 } else { EYE_X },
        eye_y,
        nose_y: align_to_half_rows(52.7, 5.0),
        detail: width >= 20,
        blush: if width >= 20 { pose.blush } else { 0.0 },
        folds: [pose.left, pose.right],
        gaze: pose.gaze,
        eyes: pose.eyes,
        face: pose.face,
    }
}

pub(super) fn paint(width: usize, pose: Pose) -> Vec<Vec<Ink>> {
    let rows = height(width);
    let page = page(width, pose);
    (0..rows)
        .map(|row| {
            let y = INK_TOP + (row as f32 + 0.5) * INK_HEIGHT / rows as f32;
            (0..width)
                .map(|col| {
                    let x = ((col as f32 + 0.5) / width as f32 - 0.5) * INK_WIDTH;
                    let (x, y) = page.on_sheet(x, y);
                    if y < TOP + EAR + HALF_STROKE
                        && x.abs() > HALF_WIDTH - EAR - HALF_STROKE
                        && page.folds[usize::from(x > 0.0)] > 0.0
                    {
                        Ink::Fold
                    } else if page.cheek(x, y, 3.1, 2.9)
                        || (y - page.nose_y).abs() < 4.0
                            && (x - page.gaze).abs() < 5.0
                            && page.face > 0.0
                    {
                        Ink::Nose
                    } else if page.bend > 0.28 && x.abs() < 4.2 && y < TOP + 20.0 * page.bend
                        || page.bend < -0.45 && (y - 24.0).abs() < 4.0
                    {
                        Ink::Crease
                    } else {
                        Ink::Paper
                    }
                })
                .collect()
        })
        .collect()
}

pub(super) fn frame(width: usize, pose: Pose) -> Vec<String> {
    let rows = height(width);
    let page = page(width, pose);
    (0..rows)
        .map(|row| {
            (0..width)
                .map(|col| page.cell(col, row, width, rows))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Pose, QUADRANTS};
    fn frame(width: usize, left: f32, right: f32, gaze: f32, eyes: f32, face: f32) -> Vec<String> {
        Pose {
            left,
            right,
            gaze,
            eyes,
            face,
            bend: 0.0,
            blush: 0.0,
        }
        .rows(width)
    }

    fn mirror(c: char) -> char {
        match c {
            '▘' => '▝',
            '▝' => '▘',
            '▖' => '▗',
            '▗' => '▖',
            '▌' => '▐',
            '▐' => '▌',
            '▞' => '▚',
            '▚' => '▞',
            '▛' => '▜',
            '▜' => '▛',
            '▙' => '▟',
            '▟' => '▙',
            other => other,
        }
    }

    #[test]
    fn the_full_page_has_folded_corners_and_solid_eyes() {
        assert_eq!(
            frame(24, 1.0, 1.0, 0.0, 1.0, 1.0),
            [
                "     ▄████████████▄     ",
                "   ▄████▘      ▝████▄   ",
                " ▄██████        ██████▄ ",
                "████████        ████████",
                "██                    ██",
                "██                    ██",
                "██                    ██",
                "██    ▗▟██▙  ▟██▙▖    ██",
                "██   ▗████▛  ▜████▖   ██",
                "██    ▜██▀    ▀██▛    ██",
                "██                    ██",
                "██        ▝██▘        ██",
                "██                    ██",
                "██▖                  ▗██",
                "████████████████████████",
            ]
        );
    }

    #[test]
    fn the_two_ears_and_the_gaze_mirror_each_other() {
        for (width, rows) in [(12, 7), (16, 10), (20, 12), (24, 15)] {
            for step in 0..=12 {
                let fold = step as f32 / 12.0;
                let left = frame(width, fold, 1.0, -1.0, 1.0, 1.0);
                let right = frame(width, 1.0, fold, 1.0, 1.0, 1.0);
                assert_eq!(left.len(), rows);
                for (a, b) in left.iter().zip(right) {
                    assert_eq!(a.chars().count(), width);
                    assert_eq!(a.chars().rev().map(mirror).collect::<String>(), b);
                }
            }
        }
    }

    #[test]
    fn the_ears_and_expressions_are_visible_at_each_size() {
        for width in [12, 16, 20, 24] {
            let poses = [
                (0.0, 0.0, 0.0, 0.0),
                (1.0, 1.0, 0.0, 0.0),
                (1.0, 1.0, 1.0, 1.0),
                (1.0, 1.0, -1.0, 1.0),
                (1.0, 1.0, 0.0, 1.0),
                (1.0, 1.0, 1.35, 1.0),
                (0.0, 1.0, 1.0, 1.0),
                (1.0, 0.0, 1.0, 1.0),
            ];
            let mut seen: Vec<Vec<usize>> = Vec::new();
            for (left, right, eyes, face) in poses {
                let cells = frame(width, left, right, 0.0, eyes, face)
                    .iter()
                    .flat_map(|row| row.chars())
                    .filter_map(|ch| QUADRANTS.iter().position(|tile| *tile == ch))
                    .collect::<Vec<_>>();
                assert_eq!(cells.len(), width * super::height(width));
                for other in &seen {
                    let pixels: u32 = cells
                        .iter()
                        .zip(other)
                        .map(|(a, b)| (a ^ b).count_ones())
                        .sum();
                    assert!(
                        pixels >= 8,
                        "width {width}, eyes {eyes}, changed quadrants {pixels}"
                    );
                }
                seen.push(cells);
            }
        }
    }
}
