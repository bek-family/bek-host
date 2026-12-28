//! `transform`: an element drawn moved, larger or smaller, or turned, with
//! all that is in it. Its place in the page, and that of what is around it,
//! are as they were.

use super::css::{self, Token};
use super::layout::Rect;
use super::values::{self, Ctx, Length};

/// The most steps one `transform` is read to have.
const MAX_STEPS: usize = 16;
/// The most times larger one step makes an element.
const MAX_SCALE: f32 = 100.0;
/// The most degrees one step turns it.
const MAX_TURN: f32 = 1_000_000.0;

/// Where an element is turned and made larger about, unless it says so: its
/// middle.
pub const MIDDLE: [Length; 2] = [Length::Percent(50.0), Length::Percent(50.0)];

/// One function of a `transform`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Right, and down; a percentage is of the element's own box.
    Move(Length, Length),
    /// Across, and up and down.
    Scale(f32, f32),
    /// Clockwise, in degrees.
    Turn(f32),
}

impl Step {
    /// The step of this kind that changes nothing.
    fn nothing(self) -> Step {
        match self {
            Step::Move(..) => Step::Move(Length::ZERO, Length::ZERO),
            Step::Scale(..) => Step::Scale(1.0, 1.0),
            Step::Turn(_) => Step::Turn(0.0),
        }
    }

    /// `at` of the way from this to `to`, one of the same kind.
    fn mixed(self, to: Step, at: f32) -> Option<Step> {
        let mix = |a: f32, b: f32| a + (b - a) * at;
        Some(match (self, to) {
            (Step::Move(x, y), Step::Move(to_x, to_y)) => {
                Step::Move(between(x, to_x, at), between(y, to_y, at))
            }
            (Step::Scale(x, y), Step::Scale(to_x, to_y)) => Step::Scale(mix(x, to_x), mix(y, to_y)),
            (Step::Turn(a), Step::Turn(b)) => Step::Turn(mix(a, b)),
            _ => return None,
        })
    }

    fn matrix(self, (w, h): (f32, f32)) -> Matrix {
        match self {
            Step::Move(x, y) => {
                Matrix::moved(x.resolve(w).unwrap_or(0.0), y.resolve(h).unwrap_or(0.0))
            }
            Step::Scale(x, y) => Matrix([x, 0.0, 0.0, y, 0.0, 0.0]),
            Step::Turn(degrees) => {
                let (sin, cos) = degrees.to_radians().sin_cos();
                Matrix([cos, sin, -sin, cos, 0.0, 0.0])
            }
        }
    }

    fn css(self) -> String {
        let n = css::number;
        match self {
            Step::Move(x, y) => format!("translate({}, {})", x.css(), y.css()),
            Step::Scale(x, y) if x == y => format!("scale({})", n(x)),
            Step::Scale(x, y) => format!("scale({}, {})", n(x), n(y)),
            Step::Turn(degrees) => format!("rotate({}deg)", n(degrees)),
        }
    }
}

/// `at` of the way from one length to another, a percentage and pixels
/// each on their own.
fn between(from: Length, to: Length, at: f32) -> Length {
    let parts = |length: Length| match length {
        Length::Auto => (0.0, 0.0),
        Length::Px(px) => (px, 0.0),
        Length::Percent(percent) => (0.0, percent),
        Length::Calc { px, percent } => (px, percent),
    };
    let ((px, percent), (to_px, to_percent)) = (parts(from), parts(to));
    let (px, percent) = (
        px + (to_px - px) * at,
        percent + (to_percent - percent) * at,
    );
    if percent == 0.0 {
        Length::Px(px)
    } else if px == 0.0 {
        Length::Percent(percent)
    } else {
        Length::Calc { px, percent }
    }
}

/// `transform`'s steps, in the order written; of none, the element is as it
/// is laid out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transform(pub Vec<Step>);

impl Transform {
    /// `none`, or its functions; nothing when one of them is not read here.
    pub fn parse(value: &[Token], cx: &Ctx) -> Option<Transform> {
        if values::keyword(value).as_deref() == Some("none") {
            return Some(Transform::default());
        }
        let words = values::words(value);
        if words.is_empty() || words.len() > MAX_STEPS {
            return None;
        }
        let steps: Option<Vec<Step>> = words.into_iter().map(|word| step(word, cx)).collect();
        steps.map(Transform)
    }

    /// `at` of the way from this to `to`, step by step. Steps one has past
    /// the other's go to nothing; of other kinds, or in another order, there
    /// is no way between them, and it is one or the other.
    pub fn mixed(&self, to: &Transform, at: f32) -> Transform {
        let steps = self.0.len().max(to.0.len());
        let mixed: Option<Vec<Step>> = (0..steps)
            .map(|i| match (self.0.get(i), to.0.get(i)) {
                (Some(from), Some(to)) => from.mixed(*to, at),
                (Some(from), None) => from.mixed(from.nothing(), at),
                (None, Some(to)) => to.nothing().mixed(*to, at),
                (None, None) => None,
            })
            .collect();
        let nearer = if at < 0.5 { self } else { to };
        mixed.map_or_else(|| nearer.clone(), Transform)
    }

    /// Where it takes the points of the page, for an element whose box is
    /// `rect` there, about its `origin`.
    pub fn matrix(&self, origin: [Length; 2], rect: &Rect) -> Matrix {
        if self.0.is_empty() {
            return Matrix::NONE;
        }
        let [x, y] = origin;
        let about = (
            rect.x + x.resolve(rect.w).unwrap_or(0.0),
            rect.y + y.resolve(rect.h).unwrap_or(0.0),
        );
        let start = Matrix::moved(about.0, about.1);
        let steps = self.0.iter();
        let done = steps.fold(start, |done, step| {
            done.after(&step.matrix((rect.w, rect.h)))
        });
        done.after(&Matrix::moved(-about.0, -about.1))
    }

    pub fn css(&self) -> String {
        if self.0.is_empty() {
            return "none".into();
        }
        let steps: Vec<String> = self.0.iter().map(|step| step.css()).collect();
        steps.join(" ")
    }
}

/// One function: `translate()` and its kind, `scale()`, `rotate()`. Of the
/// ones in three dimensions, those of them that stay flat.
fn step(word: &[Token], cx: &Ctx) -> Option<Step> {
    let [Token::Function(name), inner @ .., Token::RParen] = word else {
        return None;
    };
    let args = css::split_top(inner, &Token::Comma);
    let args: Vec<&[Token]> = args.iter().map(|arg| css::trim(arg)).collect();
    let length = |arg: &[Token]| values::length_percent(arg, cx);
    let zero = Length::ZERO;
    Some(
        match (name.to_ascii_lowercase().as_str(), args.as_slice()) {
            ("translate", [x]) | ("translatex", [x]) => Step::Move(length(x)?, zero),
            ("translate", [x, y]) | ("translate3d", [x, y, _]) => {
                Step::Move(length(x)?, length(y)?)
            }
            ("translatey", [y]) => Step::Move(zero, length(y)?),
            ("scale", [both]) => Step::Scale(factor(both)?, factor(both)?),
            ("scale", [x, y]) | ("scale3d", [x, y, _]) => Step::Scale(factor(x)?, factor(y)?),
            ("scalex", [x]) => Step::Scale(factor(x)?, 1.0),
            ("scaley", [y]) => Step::Scale(1.0, factor(y)?),
            ("rotate" | "rotatez", [angle]) => {
                Step::Turn(values::angle(angle)?.clamp(-MAX_TURN, MAX_TURN))
            }
            _ => return None,
        },
    )
}

/// `transform-origin`: how far across the box, and how far down it.
pub fn origin(value: &[Token], cx: &Ctx) -> Option<[Length; 2]> {
    let side = |word: &[Token]| match values::keyword(word)?.as_str() {
        "left" => Some((Some(0), 0.0)),
        "right" => Some((Some(0), 100.0)),
        "top" => Some((Some(1), 0.0)),
        "bottom" => Some((Some(1), 100.0)),
        "center" => Some((None, 50.0)),
        _ => None,
    };
    let words = values::words(value);
    // How deep it is, the third, is of no use on a flat page.
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    let mut at = MIDDLE;
    let mut upright = false;
    for (i, word) in words.iter().take(2).enumerate() {
        let (way, length) = match side(word) {
            Some((way, percent)) => (way, Length::Percent(percent)),
            None => (Some(i), values::length_percent(word, cx)?),
        };
        // `top left` is `left top`.
        upright |= i == 0 && way == Some(1);
        let way = if i == 1 && upright {
            0
        } else {
            way.unwrap_or(i)
        };
        at[way] = length;
    }
    Some(at)
}

fn factor(arg: &[Token]) -> Option<f32> {
    let factor = match arg {
        [Token::Percentage(p)] => p / 100.0,
        _ => values::number(arg)?,
    };
    Some(factor.clamp(-MAX_SCALE, MAX_SCALE))
}

/// Where the points of the page go: `x` to `a x + c y + e`, `y` to
/// `b x + d y + f`, its numbers in that order, as CSS's `matrix()` has them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f32; 6]);

impl Matrix {
    /// Every point where it is.
    pub const NONE: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn moved(x: f32, y: f32) -> Matrix {
        Matrix([1.0, 0.0, 0.0, 1.0, x, y])
    }

    /// `first`, and then this.
    pub fn after(&self, first: &Matrix) -> Matrix {
        let [a, b, c, d, e, f] = self.0;
        let [ia, ib, ic, id, ie, jf] = first.0;
        Matrix([
            a * ia + c * ib,
            b * ia + d * ib,
            a * ic + c * id,
            b * ic + d * id,
            a * ie + c * jf + e,
            b * ie + d * jf + f,
        ])
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// How far it moves everything, when that is all it does.
    pub fn only_moves(&self) -> Option<(f32, f32)> {
        let [a, b, c, d, e, f] = self.0;
        ([a, b, c, d] == [1.0, 0.0, 0.0, 1.0]).then_some((e, f))
    }

    /// The way back; none when it leaves the page no width or no height.
    pub fn inverse(&self) -> Option<Matrix> {
        let [a, b, c, d, e, f] = self.0;
        let area = a * d - b * c;
        if !area.is_normal() {
            return None;
        }
        let back = [d / area, -b / area, -c / area, a / area];
        let [ia, ib, ic, id] = back;
        let there = Matrix([ia, ib, ic, id, -(ia * e + ic * f), -(ib * e + id * f)]);
        there.0.iter().all(|n| n.is_finite()).then_some(there)
    }

    /// The box around where it takes `rect`.
    pub fn around(&self, rect: &Rect) -> Rect {
        if let Some((x, y)) = self.only_moves() {
            return Rect {
                x: rect.x + x,
                y: rect.y + y,
                ..*rect
            };
        }
        let (right, bottom) = (rect.x + rect.w, rect.y + rect.h);
        let corners = [
            self.apply(rect.x, rect.y),
            self.apply(right, rect.y),
            self.apply(rect.x, bottom),
            self.apply(right, bottom),
        ];
        let least = |of: fn(&(f32, f32)) -> f32| corners.iter().map(of).fold(f32::MAX, f32::min);
        let most = |of: fn(&(f32, f32)) -> f32| corners.iter().map(of).fold(f32::MIN, f32::max);
        let (x, y) = (least(|at| at.0), least(|at| at.1));
        Rect {
            x,
            y,
            w: most(|at| at.0) - x,
            h: most(|at| at.1) - y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(css: &str) -> Option<Transform> {
        let cx = Ctx {
            em: 10.0,
            ..Ctx::NONE
        };
        Transform::parse(&css::tokenize(css), &cx)
    }

    const BOX: Rect = Rect {
        x: 100.0,
        y: 50.0,
        w: 40.0,
        h: 20.0,
    };
    #[test]
    fn a_transform_is_read_and_what_is_not_one_is_not() {
        let said = |css: &str| read(css).map(|t| t.css());
        assert_eq!(said("none").as_deref(), Some("none"));
        assert_eq!(
            said("translate(-50%, 2em) scale(.9) rotate(.5turn)").as_deref(),
            Some("translate(-50%, 20px) scale(0.9) rotate(180deg)")
        );
        assert_eq!(
            said("translateY(100%)").as_deref(),
            Some("translate(0px, 100%)")
        );
        assert_eq!(said("scaleX(50%)").as_deref(), Some("scale(0.5, 1)"));
        for wrong in ["", "skew(3deg)", "scale(big)", "rotate(4px)", "move(1px)"] {
            assert_eq!(said(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn it_is_about_the_middle_of_the_box_and_in_the_order_written() {
        let at = |css: &str, x, y| read(css).unwrap().matrix(MIDDLE, &BOX).apply(x, y);
        assert_eq!(at("scale(2)", 100.0, 50.0), (80.0, 40.0));
        assert_eq!(at("translateX(50%)", 100.0, 50.0), (120.0, 50.0));
        let (x, y) = at("rotate(90deg)", 120.0, 50.0);
        assert!(
            (x - 130.0).abs() < 0.001 && (y - 60.0).abs() < 0.001,
            "{x} {y}"
        );
        assert_eq!(at("translateX(10px) scale(2)", 120.0, 60.0), (130.0, 60.0));
        assert_eq!(at("scale(2) translateX(10px)", 120.0, 60.0), (140.0, 60.0));
    }

    #[test]
    fn where_it_is_about_is_read_in_either_order() {
        let read = |css: &str| {
            let at = origin(&css::tokenize(css), &Ctx::NONE);
            at.map(|[x, y]| format!("{} {}", x.css(), y.css()))
        };
        assert_eq!(read("top right").as_deref(), Some("100% 0%"));
        assert_eq!(read("right top").as_deref(), Some("100% 0%"));
        assert_eq!(read("bottom").as_deref(), Some("50% 100%"));
        assert_eq!(read("10px").as_deref(), Some("10px 50%"));
        assert_eq!(read("center 4px 0").as_deref(), Some("50% 4px"));
        assert_eq!(read("above"), None);
    }

    #[test]
    fn the_way_back_is_the_way_there_undone_and_from_nothing_there_is_none() {
        let there = read("translate(7px, 3px) rotate(30deg) scale(2, .5)").unwrap();
        let there = there.matrix(MIDDLE, &BOX);
        let (x, y) = there.apply(111.0, 57.0);
        let (x, y) = there.inverse().unwrap().apply(x, y);
        assert!(
            (x - 111.0).abs() < 0.01 && (y - 57.0).abs() < 0.01,
            "{x} {y}"
        );
        let flat = read("scale(0)").unwrap().matrix(MIDDLE, &BOX);
        assert_eq!(flat.inverse(), None);
    }

    #[test]
    fn between_two_it_is_part_of_the_way() {
        let half = |from: &str, to: &str| {
            let (from, to) = (read(from).unwrap(), read(to).unwrap());
            from.mixed(&to, 0.5).css()
        };
        assert_eq!(half("none", "translateY(40px)"), "translate(0px, 20px)");
        assert_eq!(
            half("scale(.5) rotate(90deg)", "none"),
            "scale(0.75) rotate(45deg)"
        );
        assert_eq!(
            half("translateX(100%)", "translateX(10px)"),
            "translate(calc(50% + 5px), 0px)"
        );
        assert_eq!(
            half("scale(2)", "rotate(9deg)"),
            "rotate(9deg)",
            "no way between"
        );
    }
}
