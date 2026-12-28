//! A drawing on the page: `<svg>`, the part of it a phone's page needs —
//! rings, a clock's hands, a line of a chart, a small figure. Its shapes
//! (`path`, `circle`, `ellipse`, `line`, `rect`, `polyline`, `polygon`,
//! and `g` round them) are read from the tree and become outlines of moves,
//! lines and curves, in the page's pixels from the drawing's corner; a
//! renderer fills them, or draws along them.
//!
//! A shape's `fill` and `stroke` are a colour, `none`, or `currentColor`,
//! which is its CSS `color`: so a sheet colours a drawing by its classes, in
//! both looks. `viewBox` is fitted into the element's box and centred, as
//! `preserveAspectRatio` has it when nothing is said.

use super::css;
use super::layout::Rect;
use super::style::Style;
use super::values::{self, Color};
use super::{Document, Element, NodeId, NodeMap};

/// The most steps an outline may have: a path is an app's, and may be any
/// length.
const MAX_STEPS: usize = 20_000;
/// How far a quarter of a circle's control points are from its ends, of its
/// radius.
const KAPPA: f32 = 0.552_284_8;

/// A step of an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move((f32, f32)),
    Line((f32, f32)),
    /// A cubic curve by its two control points to its end.
    Curve((f32, f32), (f32, f32), (f32, f32)),
    Close,
}

/// How a shape is drawn along its outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub color: Color,
    pub width: f32,
    /// `stroke-linecap` or `stroke-linejoin` is `round`.
    pub round: bool,
}

/// A shape, its outline in the page's pixels from the drawing's top left.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub outline: Vec<Step>,
    pub fill: Option<Color>,
    pub stroke: Option<Stroke>,
}

/// What a group hands down to its shapes.
#[derive(Clone, Copy)]
struct Hand<'a> {
    fill: Option<&'a str>,
    stroke: Option<&'a str>,
    width: Option<&'a str>,
    round: bool,
    opacity: f32,
}

impl<'a> Hand<'a> {
    /// What `e` says itself, and of the rest what was handed to it.
    fn of(self, e: &'a Element, style: Option<&Style>) -> Self {
        let round = |name| e.attr(name).is_some_and(|v| v.trim() == "round");
        Hand {
            fill: e.attr("fill").or(self.fill),
            stroke: e.attr("stroke").or(self.stroke),
            width: e.attr("stroke-width").or(self.width),
            round: self.round || round("stroke-linecap") || round("stroke-linejoin"),
            opacity: self.opacity * style.map_or(1.0, |s| s.opacity),
        }
    }
}

/// The size a drawing says it has: its `width` and `height`, else its
/// `viewBox`'s, else a browser's.
pub fn natural_size(e: &Element) -> (f32, f32) {
    let said = |name| e.attr(name).and_then(number);
    let of_view = view_box(e).map_or((300.0, 150.0), |view| (view.w, view.h));
    match (said("width"), said("height")) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * of_view.1 / of_view.0),
        (None, Some(h)) => (h * of_view.0 / of_view.1, h),
        (None, None) => of_view,
    }
}

/// The shapes of the drawing `id` in a box of `size`, `opacity` over it.
pub fn shapes(
    doc: &Document,
    styles: &NodeMap<Style>,
    id: NodeId,
    size: (f32, f32),
    opacity: f32,
) -> Vec<Shape> {
    let Some(e) = doc.nodes.get(&id).and_then(|n| n.element()) else {
        return Vec::new();
    };
    let view = view_box(e).unwrap_or(Rect {
        x: 0.0,
        y: 0.0,
        w: size.0,
        h: size.1,
    });
    let scale = (size.0 / view.w).min(size.1 / view.h);
    if !scale.is_finite() || scale <= 0.0 {
        return Vec::new();
    }
    let place = Place {
        scale,
        dx: (size.0 - view.w * scale) / 2.0 - view.x * scale,
        dy: (size.1 - view.h * scale) / 2.0 - view.y * scale,
    };
    let nothing = Hand {
        fill: None,
        stroke: None,
        width: None,
        round: false,
        opacity,
    };
    let hand = nothing.of(e, None);
    let mut found = Vec::new();
    collect(doc, styles, id, hand, &place, &mut found);
    found
}

/// Where the drawing's own units are in its box.
struct Place {
    scale: f32,
    dx: f32,
    dy: f32,
}

impl Place {
    fn at(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.scale + self.dx, y * self.scale + self.dy)
    }

    fn step(&self, step: Step) -> Step {
        match step {
            Step::Move(to) => Step::Move(self.at(to)),
            Step::Line(to) => Step::Line(self.at(to)),
            Step::Curve(a, b, to) => Step::Curve(self.at(a), self.at(b), self.at(to)),
            Step::Close => Step::Close,
        }
    }
}

/// The shapes under `parent`, in order, into `found`.
fn collect(
    doc: &Document,
    styles: &NodeMap<Style>,
    parent: NodeId,
    hand: Hand<'_>,
    place: &Place,
    found: &mut Vec<Shape>,
) {
    let Some(node) = doc.nodes.get(&parent) else {
        return;
    };
    for &id in &node.children {
        let Some(e) = doc.nodes.get(&id).and_then(|n| n.element()) else {
            continue;
        };
        let style = styles.get(&id);
        let hand = hand.of(e, style);
        if e.tag == "g" {
            collect(doc, styles, id, hand, place, found);
            continue;
        }
        let outline = outline(e);
        if outline.len() > 1 {
            let color = style.map_or(Color::rgb(0), |s| s.color);
            found.push(shape(outline, hand, color, place));
        }
    }
}

fn shape(outline: Vec<Step>, hand: Hand<'_>, current: Color, place: &Place) -> Shape {
    let paint = |said: &str| {
        let color = values::color(&css::tokenize(said), current)?.faded(hand.opacity);
        (!color.is_transparent()).then_some(color)
    };
    let width = hand.width.and_then(number).unwrap_or(1.0) * place.scale;
    Shape {
        outline: outline.into_iter().map(|step| place.step(step)).collect(),
        // Black when nothing is said, as in a browser.
        fill: paint(hand.fill.unwrap_or("black")),
        stroke: hand
            .stroke
            .and_then(paint)
            .filter(|_| width > 0.0)
            .map(|color| Stroke {
                color,
                width,
                round: hand.round,
            }),
    }
}

/// The outline of a shape's element, in the drawing's own units; empty for
/// what is no shape.
fn outline(e: &Element) -> Vec<Step> {
    let n = |name| e.attr(name).and_then(number).unwrap_or(0.0);
    match e.tag.as_str() {
        "path" => path(e.attr("d").unwrap_or("")),
        "circle" => oval((n("cx"), n("cy")), (n("r"), n("r"))),
        "ellipse" => oval((n("cx"), n("cy")), (n("rx"), n("ry"))),
        "line" => vec![
            Step::Move((n("x1"), n("y1"))),
            Step::Line((n("x2"), n("y2"))),
        ],
        "rect" => {
            let radius = e.attr("rx").or(e.attr("ry")).and_then(number);
            rounded(
                (n("x"), n("y")),
                (n("width"), n("height")),
                radius.unwrap_or(0.0),
            )
        }
        "polyline" => points(e.attr("points").unwrap_or(""), false),
        "polygon" => points(e.attr("points").unwrap_or(""), true),
        _ => Vec::new(),
    }
}

fn oval((x, y): (f32, f32), (rx, ry): (f32, f32)) -> Vec<Step> {
    if rx <= 0.0 || ry <= 0.0 {
        return Vec::new();
    }
    let mut steps = vec![Step::Move((x + rx, y))];
    // From three o'clock on, a quarter at a time, the way the hands go.
    let ends = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0), (1.0, 0.0)];
    for pair in ends.windows(2) {
        let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
        steps.push(Step::Curve(
            (x + (ax + bx * KAPPA) * rx, y + (ay + by * KAPPA) * ry),
            (x + (bx + ax * KAPPA) * rx, y + (by + ay * KAPPA) * ry),
            (x + bx * rx, y + by * ry),
        ));
    }
    steps.push(Step::Close);
    steps
}

fn rounded((x, y): (f32, f32), (w, h): (f32, f32), radius: f32) -> Vec<Step> {
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    let (right, foot, k) = (x + w, y + h, r * (1.0 - KAPPA));
    vec![
        Step::Move((x + r, y)),
        Step::Line((right - r, y)),
        Step::Curve((right - k, y), (right, y + k), (right, y + r)),
        Step::Line((right, foot - r)),
        Step::Curve((right, foot - k), (right - k, foot), (right - r, foot)),
        Step::Line((x + r, foot)),
        Step::Curve((x + k, foot), (x, foot - k), (x, foot - r)),
        Step::Line((x, y + r)),
        Step::Curve((x, y + k), (x + k, y), (x + r, y)),
        Step::Close,
    ]
}

fn points(text: &str, close: bool) -> Vec<Step> {
    let mut read = Reader::new(text);
    let mut steps = Vec::new();
    while let Some(at) = read.pair().filter(|_| steps.len() < MAX_STEPS) {
        steps.push(if steps.is_empty() {
            Step::Move(at)
        } else {
            Step::Line(at)
        });
    }
    if close && !steps.is_empty() {
        steps.push(Step::Close);
    }
    steps
}

/// A `d`'s outline: up to what cannot be read, as a browser draws it.
fn path(d: &str) -> Vec<Step> {
    let mut pen = Pen::default();
    let mut read = Reader::new(d);
    let mut command = None;
    while pen.steps.len() < MAX_STEPS {
        if let Some(next) = read.letter() {
            command = Some(next);
        } else if read.at_end() {
            break;
        }
        let Some(letter) = command else {
            break;
        };
        if pen.draw(letter, &mut read).is_none() {
            break;
        }
        // Pairs after a move are lines; nothing follows a close.
        command = match letter {
            'M' => Some('L'),
            'm' => Some('l'),
            'Z' | 'z' => None,
            other => Some(other),
        };
    }
    pen.steps
}

/// Where a path has come to.
#[derive(Default)]
struct Pen {
    steps: Vec<Step>,
    at: (f32, f32),
    /// Where the figure began, to which a close goes back.
    from: (f32, f32),
    /// The last curve's second control point, which a smooth one mirrors.
    hinge: Option<(f32, f32)>,
}

impl Pen {
    /// `letter` done with the numbers after it; none when they are not
    /// there.
    fn draw(&mut self, letter: char, read: &mut Reader<'_>) -> Option<()> {
        let base = if letter.is_ascii_lowercase() {
            self.at
        } else {
            (0.0, 0.0)
        };
        let on = |(x, y): (f32, f32)| (base.0 + x, base.1 + y);
        let hinge = self.hinge.take();
        match letter.to_ascii_uppercase() {
            'M' => {
                self.at = on(read.pair()?);
                self.from = self.at;
                self.steps.push(Step::Move(self.at));
            }
            'L' => self.line(on(read.pair()?)),
            'H' => self.line((base.0 + read.number()?, self.at.1)),
            'V' => self.line((self.at.0, base.1 + read.number()?)),
            'C' => self.curve(on(read.pair()?), on(read.pair()?), on(read.pair()?)),
            'S' => {
                let first = hinge.map_or(self.at, |h| mirrored(h, self.at));
                self.curve(first, on(read.pair()?), on(read.pair()?));
            }
            'Q' => {
                let (bend, to) = (on(read.pair()?), on(read.pair()?));
                self.curve(
                    toward(self.at, bend, 2.0 / 3.0),
                    toward(to, bend, 2.0 / 3.0),
                    to,
                );
            }
            'A' => {
                let radii = read.pair()?;
                let tilt = read.number()?;
                let (large, sweep) = (read.flag()?, read.flag()?);
                let to = on(read.pair()?);
                self.arc(radii, tilt, (large, sweep), to);
            }
            'Z' => {
                self.at = self.from;
                self.steps.push(Step::Close);
            }
            _ => return None,
        }
        Some(())
    }

    fn line(&mut self, to: (f32, f32)) {
        self.at = to;
        self.steps.push(Step::Line(to));
    }

    fn curve(&mut self, a: (f32, f32), b: (f32, f32), to: (f32, f32)) {
        self.at = to;
        self.hinge = Some(b);
        self.steps.push(Step::Curve(a, b, to));
    }

    /// An arc of an ellipse, as curves of an eighth of it at most: SVG's
    /// own way from its ends to its middle (its appendix B.2.4).
    fn arc(&mut self, radii: (f32, f32), tilt: f32, (large, sweep): (bool, bool), to: (f32, f32)) {
        let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
        let from = self.at;
        if rx == 0.0 || ry == 0.0 || from == to {
            return self.line(to);
        }
        let (sin, cos) = tilt.to_radians().sin_cos();
        let half = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
        let (x, y) = (
            cos * half.0 + sin * half.1,
            cos.mul_add(half.1, -sin * half.0),
        );
        // Too small to reach from one end to the other: as large as it must.
        let reach = (x / rx).powi(2) + (y / ry).powi(2);
        if reach > 1.0 {
            (rx, ry) = (rx * reach.sqrt(), ry * reach.sqrt());
        }
        let over = (rx * y).powi(2) + (ry * x).powi(2);
        let off = (((rx * ry).powi(2) - over) / over).max(0.0).sqrt();
        let off = if large == sweep { -off } else { off };
        let (mx, my) = (off * rx * y / ry, -off * ry * x / rx);
        let middle = (
            cos * mx - sin * my + (from.0 + to.0) / 2.0,
            sin * mx + cos * my + (from.1 + to.1) / 2.0,
        );
        let first = ((y - my) / ry).atan2((x - mx) / rx);
        let last = ((-y - my) / ry).atan2((-x - mx) / rx);
        let turn = std::f32::consts::TAU;
        let mut swept = (last - first) % turn;
        if sweep && swept < 0.0 {
            swept += turn;
        } else if !sweep && swept > 0.0 {
            swept -= turn;
        }
        let parts = (swept.abs() / std::f32::consts::FRAC_PI_4).ceil().max(1.0);
        let step = swept / parts;
        let bend = 4.0 / 3.0 * (step / 4.0).tan();
        let place = |x: f32, y: f32| {
            let (x, y) = (x * rx, y * ry);
            (middle.0 + cos * x - sin * y, middle.1 + sin * x + cos * y)
        };
        for part in 0..parts as usize {
            let (a, b) = (first + step * part as f32, first + step * (part + 1) as f32);
            let ((sa, ca), (sb, cb)) = (a.sin_cos(), b.sin_cos());
            self.steps.push(Step::Curve(
                place(ca - bend * sa, sa + bend * ca),
                place(cb + bend * sb, sb - bend * cb),
                place(cb, sb),
            ));
        }
        self.at = to;
    }
}

fn mirrored(of: (f32, f32), about: (f32, f32)) -> (f32, f32) {
    (2.0 * about.0 - of.0, 2.0 * about.1 - of.1)
}

fn toward(from: (f32, f32), to: (f32, f32), part: f32) -> (f32, f32) {
    (
        from.0 + (to.0 - from.0) * part,
        from.1 + (to.1 - from.1) * part,
    )
}

fn view_box(e: &Element) -> Option<Rect> {
    let mut read = Reader::new(e.attr("viewbox").or(e.attr("viewBox"))?);
    let ((x, y), (w, h)) = (read.pair()?, read.pair()?);
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

/// A number, with a `px` after it or not.
fn number(text: &str) -> Option<f32> {
    let text = text.trim();
    let number: f32 = text.strip_suffix("px").unwrap_or(text).parse().ok()?;
    number.is_finite().then_some(number)
}

/// The numbers and letters of a path or a list of points: `M10-5.5.5` is
/// `M`, 10, -5.5, .5.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Self {
        Self { rest: text }
    }

    fn skip(&mut self) {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
    }

    fn at_end(&mut self) -> bool {
        self.skip();
        self.rest.is_empty()
    }

    fn letter(&mut self) -> Option<char> {
        self.skip();
        let first = self.rest.chars().next().filter(char::is_ascii_alphabetic)?;
        self.rest = &self.rest[1..];
        Some(first)
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let (mut dot, mut power, mut last) = (false, false, '\0');
        let end = self
            .rest
            .find(|c: char| {
                let goes_on = match c {
                    '0'..='9' => true,
                    '+' | '-' => last == '\0' || last == 'e',
                    '.' => !dot && !power,
                    'e' | 'E' => !power && last != '\0',
                    _ => false,
                };
                dot |= c == '.';
                power |= matches!(c, 'e' | 'E');
                last = c.to_ascii_lowercase();
                !goes_on
            })
            .unwrap_or(self.rest.len());
        let (number, rest) = self.rest.split_at(end);
        let number: f32 = number.parse().ok()?;
        self.rest = rest;
        number.is_finite().then_some(number)
    }

    fn pair(&mut self) -> Option<(f32, f32)> {
        Some((self.number()?, self.number()?))
    }

    /// An arc's flag, one digit, which may stand against what follows it.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let flag = match self.rest.as_bytes().first()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        Some(flag)
    }
}

#[cfg(test)]
mod tests {
    use super::super::css::Env;
    use super::super::layout::{Fonts, Paragraph};
    use super::super::paint::Item;
    use super::*;

    /// A page without words.
    struct NoText;

    impl Fonts for NoText {
        fn measure(&self, _: &Paragraph, _: Option<f32>) -> (f32, f32) {
            (0.0, 0.0)
        }
        fn min_width(&self, _: &Paragraph) -> f32 {
            0.0
        }
        fn run_at(&self, _: &Paragraph, _: f32, _: f32, _: f32) -> Option<usize> {
            None
        }
    }

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn a_path_is_read_with_its_letters_left_out_and_its_numbers_run_together() {
        let steps = path("M10-5.5.5.5h4v-2l1 1z");
        assert_eq!(
            steps,
            [
                Step::Move((10.0, -5.5)),
                Step::Line((0.5, 0.5)),
                Step::Line((4.5, 0.5)),
                Step::Line((4.5, -1.5)),
                Step::Line((5.5, -0.5)),
                Step::Close,
            ]
        );
        assert_eq!(path("M1 1 L2 x").len(), 1, "up to what cannot be read");
        assert!(path("nonsense").is_empty());
    }

    #[test]
    fn an_arc_goes_round_its_middle_the_way_it_is_told() {
        // From noon to three o'clock round (0, 0), the short way.
        let steps = path("M0-10A10 10 0 0 1 10 0");
        let Step::Curve(_, _, half) = steps[1] else {
            panic!("{steps:?}");
        };
        let side = 10.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!(near(half, (side, -side)), "{half:?}");
        let Some(Step::Curve(_, _, end)) = steps.last() else {
            panic!("{steps:?}");
        };
        assert!(near(*end, (10.0, 0.0)));
        assert_eq!(steps.len(), 3, "two eighths");
        assert_eq!(path("M0-10A10 10 0 1 0 10 0").len(), 7, "the long way: six");
    }

    /// The drawing `markup`, as `sheet` colours it, on a page of 100 x 100.
    fn drawn(sheet: &str, markup: &str) -> Vec<Shape> {
        let mut doc = Document::new();
        doc.add_stylesheet(sheet).unwrap();
        doc.set_markup(super::super::ROOT, markup).unwrap().unwrap();
        let env = Env {
            width: 100.0,
            height: 100.0,
            ..Env::default()
        };
        doc.layout(&env, &NoText, &|_| None);
        let shape = |item| match item {
            Item::Shape { shape, .. } => Some(shape),
            _ => None,
        };
        doc.display_list().into_iter().filter_map(shape).collect()
    }

    #[test]
    fn a_drawing_is_fitted_into_its_box_and_coloured_by_its_sheet() {
        let shapes = drawn(
            ".hand { color: #ff0000 }",
            r#"<svg viewBox="0 0 10 10" width="40" height="20" fill="none">
                <g stroke="currentColor" stroke-width="2" stroke-linecap="round">
                    <line class="hand" x1="5" y1="5" x2="5" y2="0"/>
                </g>
                <circle cx="5" cy="5" r="5" fill="blue"/>
            </svg>"#,
        );
        let [hand, disc] = &shapes[..] else {
            panic!("{shapes:?}");
        };
        // Two pixels a unit, in the middle of a box twice as wide.
        assert_eq!(
            hand.outline,
            [Step::Move((20.0, 10.0)), Step::Line((20.0, 0.0))]
        );
        let red = Stroke {
            color: Color::rgb(0x00ff_0000),
            width: 4.0,
            round: true,
        };
        assert_eq!((hand.fill, hand.stroke), (None, Some(red)));
        let blue = Color::rgb(0x0000_00ff);
        assert_eq!((disc.fill, disc.stroke), (Some(blue), None));
    }

    #[test]
    fn a_drawing_hands_its_own_lines_ends_down_to_its_shapes() {
        let shapes = drawn(
            "",
            r#"<svg viewBox="0 0 10 10" width="10" height="10" stroke="red" stroke-linecap="round">
                <line x1="5" y1="5" x2="5" y2="0"/>
            </svg>"#,
        );
        assert!(shapes[0].stroke.is_some_and(|stroke| stroke.round));
    }
}
