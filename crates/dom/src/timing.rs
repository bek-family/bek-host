//! `transition` and `animation`: what of an element moves by itself, for how
//! long, and how it gets there. Read here; `motion.rs` runs it.

use super::css::{self, Token};
use super::values;

/// The most of a list that is read.
const MOST: usize = 32;
/// The longest a step is waited for or takes, in seconds.
const LONGEST: f32 = 86_400.0;
/// The most steps `steps()` is read to have.
const MAX_STEPS: f32 = 1000.0;

/// What can move by itself: what is only drawn, never what lays out the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    Opacity,
    Transform,
    Background,
    Color,
}

impl Property {
    pub const ALL: [Property; 4] = [
        Property::Opacity,
        Property::Transform,
        Property::Background,
        Property::Color,
    ];

    /// The property a declaration of `name` sets, if it is one of these.
    pub fn named(name: &str) -> Option<Property> {
        Some(match name {
            "opacity" => Property::Opacity,
            "transform" | "-webkit-transform" => Property::Transform,
            "background" | "background-color" => Property::Background,
            "color" => Property::Color,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Property::Opacity => "opacity",
            Property::Transform => "transform",
            Property::Background => "background-color",
            Property::Color => "color",
        }
    }
}

/// What one part of a `transition` is of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Of {
    All,
    One(Property),
    /// One that does not move here: it changes at once.
    Other,
}

/// How far along a movement is, for how much of its time has gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    Linear,
    /// A curve from 0, 0 to 1, 1 by two points.
    Curve([f32; 4]),
    /// So many jumps; whether there is one at the start, and at the end.
    Steps(u32, bool, bool),
}

impl Easing {
    pub const EASE: Easing = Easing::Curve([0.25, 0.1, 0.25, 1.0]);

    fn parse(word: &[Token]) -> Option<Easing> {
        if let Some(name) = values::keyword(word) {
            return Some(match name.as_str() {
                "linear" => Easing::Linear,
                "ease" => Easing::EASE,
                "ease-in" => Easing::Curve([0.42, 0.0, 1.0, 1.0]),
                "ease-out" => Easing::Curve([0.0, 0.0, 0.58, 1.0]),
                "ease-in-out" => Easing::Curve([0.42, 0.0, 0.58, 1.0]),
                "step-start" => Easing::Steps(1, true, false),
                "step-end" => Easing::Steps(1, false, true),
                _ => return None,
            });
        }
        let [Token::Function(name), inner @ .., Token::RParen] = word else {
            return None;
        };
        let args = css::split_top(inner, &Token::Comma);
        let args: Vec<&[Token]> = args.iter().map(|arg| css::trim(arg)).collect();
        match (name.to_ascii_lowercase().as_str(), args.as_slice()) {
            ("cubic-bezier", [a, b, c, d]) => {
                let number = |arg: &[Token]| values::number(arg).filter(|n| n.is_finite());
                let points = [number(a)?, number(b)?, number(c)?, number(d)?];
                let forward = |x: f32| (0.0..=1.0).contains(&x);
                (forward(points[0]) && forward(points[2])).then_some(Easing::Curve(points))
            }
            ("steps", [count]) => steps(count, None),
            ("steps", [count, at]) => steps(count, Some(at)),
            _ => None,
        }
    }

    /// How far along it is once `time` (0 to 1) of it has gone: 0 at its
    /// start, 1 at its end, and past them in between for a curve that
    /// swings.
    pub fn at(self, time: f32) -> f32 {
        let time = time.clamp(0.0, 1.0);
        match self {
            Easing::Linear => time,
            Easing::Curve([x1, y1, x2, y2]) => {
                if time <= 0.0 || time >= 1.0 {
                    return time;
                }
                curve(y1, y2, along(x1, x2, time))
            }
            Easing::Steps(count, start, end) => {
                let count = count as f32;
                let done = (time * count).floor() + f32::from(u8::from(start));
                (done / jumps(count, start, end)).clamp(0.0, 1.0)
            }
        }
    }

    /// When, of its time, it is next elsewhere than at `time`: at once for
    /// all but steps.
    pub fn next(self, time: f32) -> f32 {
        match self {
            Easing::Steps(count, ..) => {
                let count = count as f32;
                (((time * count).floor() + 1.0) / count).min(1.0)
            }
            _ => time,
        }
    }

    fn css(self) -> String {
        let n = css::number;
        match self {
            Easing::Linear => "linear".into(),
            Easing::Curve([a, b, c, d]) => {
                format!("cubic-bezier({}, {}, {}, {})", n(a), n(b), n(c), n(d))
            }
            Easing::Steps(count, start, end) => {
                let at = match (start, end) {
                    (true, true) => "jump-both",
                    (true, false) => "jump-start",
                    (false, true) => "jump-end",
                    (false, false) => "jump-none",
                };
                format!("steps({count}, {at})")
            }
        }
    }
}

/// Into how many parts its way is cut.
fn jumps(count: f32, start: bool, end: bool) -> f32 {
    count - 1.0 + f32::from(u8::from(start)) + f32::from(u8::from(end))
}

fn steps(count: &[Token], at: Option<&&[Token]>) -> Option<Easing> {
    let count = values::number(count).filter(|n| n.fract() == 0.0)?;
    let (start, end) = match at.map(|at| values::keyword(at)) {
        None => (false, true),
        Some(at) => match at?.as_str() {
            "start" | "jump-start" => (true, false),
            "end" | "jump-end" => (false, true),
            "jump-both" => (true, true),
            "jump-none" => (false, false),
            _ => return None,
        },
    };
    let some = (1.0..=MAX_STEPS).contains(&count) && jumps(count, start, end) >= 1.0;
    some.then_some(Easing::Steps(count as u32, start, end))
}

/// One way of a curve whose points are at `a` and `b` that way, `t` along it.
fn curve(a: f32, b: f32, t: f32) -> f32 {
    let left = 1.0 - t;
    3.0 * left * left * t * a + 3.0 * left * t * t * b + t * t * t
}

/// How far along the curve it is at `x`, by halves: it only goes forward.
fn along(a: f32, b: f32, x: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let middle = (low + high) / 2.0;
        if curve(a, b, middle) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// A `transition`, its parts in lists as its longhands give them; one shorter
/// than the first is gone through again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transitions {
    pub of: Vec<Of>,
    pub durations: Vec<f32>,
    pub delays: Vec<f32>,
    pub easings: Vec<Easing>,
}

/// An `animation`, likewise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Animations {
    pub names: Vec<String>,
    pub durations: Vec<f32>,
    pub delays: Vec<f32>,
    pub easings: Vec<Easing>,
    /// Infinity, when it does not end.
    pub counts: Vec<f32>,
    pub directions: Vec<Direction>,
    pub fills: Vec<Fill>,
}

/// Which way an animation is gone through: back the first time, and turning
/// each time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Direction {
    pub back: bool,
    pub turns: bool,
}

/// Whether its first frame holds while it is waited for, and its last once it
/// is over.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fill {
    pub before: bool,
    pub after: bool,
}

/// How long something waits, takes, and how it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    pub delay: f32,
    pub duration: f32,
    pub easing: Easing,
}

/// What of an element moves by itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    pub transitions: Transitions,
    pub animations: Animations,
}

fn nth<T: Copy>(list: &[T], index: usize) -> Option<T> {
    list.get(index % list.len().max(1)).copied()
}

impl Transitions {
    /// How `property` goes from one value to another; none when it changes
    /// at once.
    pub fn of(&self, property: Property) -> Option<Pace> {
        let is_it = |of: &Of| *of == Of::All || *of == Of::One(property);
        let index = self.of.iter().rposition(is_it)?;
        let pace = Pace {
            delay: nth(&self.delays, index).unwrap_or(0.0),
            duration: nth(&self.durations, index).unwrap_or(0.0).max(0.0),
            easing: nth(&self.easings, index).unwrap_or(Easing::EASE),
        };
        (pace.delay + pace.duration > 0.0).then_some(pace)
    }

    fn read(value: &[Token]) -> Option<Transitions> {
        let mut all = Transitions::default();
        if values::keyword(value).as_deref() == Some("none") {
            return Some(all);
        }
        for part in css::split_top(value, &Token::Comma).iter().take(MOST) {
            let (mut of, mut times, mut easing) = (Of::All, Vec::new(), None);
            for word in values::words(css::trim(part)) {
                if let Some(time) = time(word) {
                    times.push(time);
                } else if let Some(read) = Easing::parse(word) {
                    easing = Some(read);
                } else {
                    of = of_named(word)?;
                }
            }
            all.of.push(of);
            all.durations.push(times.first().copied().unwrap_or(0.0));
            all.delays.push(times.get(1).copied().unwrap_or(0.0));
            all.easings.push(easing.unwrap_or(Easing::EASE));
        }
        Some(all)
    }

    fn css(&self) -> String {
        let parts = self.of.iter().enumerate().map(|(i, of)| {
            let name = match of {
                Of::All => "all",
                Of::One(property) => property.name(),
                Of::Other => "other",
            };
            let (duration, delay) = (nth(&self.durations, i), nth(&self.delays, i));
            let easing = nth(&self.easings, i).unwrap_or(Easing::EASE);
            let n = |time: Option<f32>| css::number(time.unwrap_or(0.0));
            format!("{name} {}s {} {}s", n(duration), easing.css(), n(delay))
        });
        let parts: Vec<String> = parts.collect();
        if parts.is_empty() {
            "none".into()
        } else {
            parts.join(", ")
        }
    }
}

impl Animations {
    /// How often the `index`th is gone through, which way, and what holds
    /// around it.
    pub fn goes(&self, index: usize) -> (f32, Direction, Fill) {
        (
            nth(&self.counts, index).unwrap_or(1.0),
            nth(&self.directions, index).unwrap_or_default(),
            nth(&self.fills, index).unwrap_or_default(),
        )
    }

    pub fn pace(&self, index: usize) -> Pace {
        Pace {
            delay: nth(&self.delays, index).unwrap_or(0.0),
            duration: nth(&self.durations, index).unwrap_or(0.0).max(0.0),
            easing: nth(&self.easings, index).unwrap_or(Easing::EASE),
        }
    }

    fn read(value: &[Token]) -> Option<Animations> {
        let mut all = Animations::default();
        if values::keyword(value).as_deref() == Some("none") {
            return Some(all);
        }
        for part in css::split_top(value, &Token::Comma).iter().take(MOST) {
            let (mut times, mut name) = (Vec::new(), None);
            let (mut easing, mut count, mut direction, mut fill) = (None, None, None, None);
            for word in values::words(css::trim(part)) {
                let (goes, holds) = (way(word), filled(word));
                if let Some(time) = time(word) {
                    times.push(time);
                } else if let Some(read) = Easing::parse(word).filter(|_| easing.is_none()) {
                    easing = Some(read);
                } else if let Some(read) = times_of(word).filter(|_| count.is_none()) {
                    count = Some(read);
                } else if goes.is_some() && direction.is_none() {
                    direction = goes;
                } else if holds.is_some() && fill.is_none() {
                    fill = holds;
                } else {
                    name = Some(name_of(word)?);
                }
            }
            all.names.push(name.unwrap_or_default());
            all.durations.push(times.first().copied().unwrap_or(0.0));
            all.delays.push(times.get(1).copied().unwrap_or(0.0));
            all.easings.push(easing.unwrap_or(Easing::EASE));
            all.counts.push(count.unwrap_or(1.0));
            all.directions.push(direction.unwrap_or_default());
            all.fills.push(fill.unwrap_or_default());
        }
        Some(all)
    }

    fn css(&self) -> String {
        let parts = self.names.iter().enumerate().map(|(i, name)| {
            let (pace, (count, direction, fill)) = (self.pace(i), self.goes(i));
            let count = if count.is_finite() {
                css::number(count)
            } else {
                "infinite".into()
            };
            let direction = match (direction.turns, direction.back) {
                (false, false) => "normal",
                (false, true) => "reverse",
                (true, false) => "alternate",
                (true, true) => "alternate-reverse",
            };
            let fill = match (fill.before, fill.after) {
                (false, false) => "none",
                (false, true) => "forwards",
                (true, false) => "backwards",
                (true, true) => "both",
            };
            format!(
                "{name} {}s {} {}s {count} {direction} {fill}",
                css::number(pace.duration),
                pace.easing.css(),
                css::number(pace.delay)
            )
        });
        let parts: Vec<String> = parts.collect();
        if parts.is_empty() {
            "none".into()
        } else {
            parts.join(", ")
        }
    }
}

impl Motion {
    /// Whether `name` is a property of this.
    pub fn has(name: &str) -> bool {
        let name = name.strip_prefix("-webkit-").unwrap_or(name);
        name.starts_with("transition") || name.starts_with("animation")
    }

    /// Whether it fades the element, by itself or as that changes: such a one
    /// is faded as one picture, as it is while it moves.
    pub fn fades(&self) -> bool {
        !self.animations.names.is_empty() || self.transitions.of(Property::Opacity).is_some()
    }

    /// A declaration of `name` put in; one that cannot be read changes
    /// nothing.
    pub fn set(&mut self, name: &str, value: &[Token]) {
        let (moves, plays) = (&mut self.transitions, &mut self.animations);
        match name.strip_prefix("-webkit-").unwrap_or(name) {
            "transition" => put(moves, Transitions::read(value)),
            "transition-property" => put(&mut moves.of, names(value, of_named)),
            "transition-duration" => put(&mut moves.durations, list(value, time)),
            "transition-delay" => put(&mut moves.delays, list(value, time)),
            "transition-timing-function" => put(&mut moves.easings, list(value, Easing::parse)),
            "animation" => put(plays, Animations::read(value)),
            "animation-name" => put(&mut plays.names, names(value, name_of)),
            "animation-duration" => put(&mut plays.durations, list(value, time)),
            "animation-delay" => put(&mut plays.delays, list(value, time)),
            "animation-timing-function" => put(&mut plays.easings, list(value, Easing::parse)),
            "animation-iteration-count" => put(&mut plays.counts, list(value, times_of)),
            "animation-direction" => put(&mut plays.directions, list(value, way)),
            "animation-fill-mode" => put(&mut plays.fills, list(value, filled)),
            _ => {}
        }
    }

    /// `name` as `from` has it (`inherit`, `initial`).
    pub fn copy(&mut self, from: &Motion, name: &str) {
        if name.contains("transition") {
            self.transitions.clone_from(&from.transitions);
        } else {
            self.animations.clone_from(&from.animations);
        }
    }

    /// Each of the two as CSS.
    pub fn css(&self) -> [(&'static str, String); 2] {
        [
            ("transition", self.transitions.css()),
            ("animation", self.animations.css()),
        ]
    }
}

fn put<T>(field: &mut T, read: Option<T>) {
    if let Some(read) = read {
        *field = read;
    }
}

/// A frame's own `animation-timing-function`: how it goes on from there.
pub fn easing(value: &[Token]) -> Option<Easing> {
    Easing::parse(value)
}

/// The values of a list, all of them read.
fn list<T>(value: &[Token], read: impl Fn(&[Token]) -> Option<T>) -> Option<Vec<T>> {
    let parts = css::split_top(value, &Token::Comma);
    let parts = parts.iter().take(MOST);
    parts.map(|part| read(css::trim(part))).collect()
}

/// The same of names; `none` is a list of none.
fn names<T>(value: &[Token], read: impl Fn(&[Token]) -> Option<T>) -> Option<Vec<T>> {
    if values::keyword(value).as_deref() == Some("none") {
        return Some(Vec::new());
    }
    list(value, read)
}

/// Seconds.
fn time(word: &[Token]) -> Option<f32> {
    let [Token::Dimension(n, unit)] = word else {
        return None;
    };
    let seconds = match unit.as_str() {
        "s" => *n,
        "ms" => n / 1000.0,
        _ => return None,
    };
    let some = seconds.is_finite();
    some.then(|| seconds.clamp(-LONGEST, LONGEST))
}

fn of_named(word: &[Token]) -> Option<Of> {
    let name = values::keyword(word)?;
    Some(match Property::named(&name) {
        Some(property) => Of::One(property),
        None if name == "all" => Of::All,
        None => Of::Other,
    })
}

fn name_of(word: &[Token]) -> Option<String> {
    match word {
        [Token::Ident(name) | Token::Str(name)] => Some(name.clone()),
        _ => None,
    }
}

/// How often: a number, or `infinite`.
fn times_of(word: &[Token]) -> Option<f32> {
    if values::keyword(word).as_deref() == Some("infinite") {
        return Some(f32::INFINITY);
    }
    values::number(word).filter(|n| *n >= 0.0)
}

fn way(word: &[Token]) -> Option<Direction> {
    let (back, turns) = match values::keyword(word)?.as_str() {
        "normal" => (false, false),
        "reverse" => (true, false),
        "alternate" => (false, true),
        "alternate-reverse" => (true, true),
        _ => return None,
    };
    Some(Direction { back, turns })
}

fn filled(word: &[Token]) -> Option<Fill> {
    let (before, after) = match values::keyword(word)?.as_str() {
        "none" => (false, false),
        "forwards" => (false, true),
        "backwards" => (true, false),
        "both" => (true, true),
        _ => return None,
    };
    Some(Fill { before, after })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str, value: &str) -> Motion {
        let mut motion = Motion::default();
        motion.set(name, &css::tokenize(value));
        motion
    }

    #[test]
    fn a_transition_is_read_and_its_lists_are_gone_through_again() {
        let motion = read(
            "transition",
            "transform .25s ease-out, opacity 100ms linear 2s",
        );
        let pace = motion.transitions.of(Property::Opacity).unwrap();
        assert_eq!(
            (pace.duration, pace.delay, pace.easing),
            (0.1, 2.0, Easing::Linear)
        );
        assert_eq!(motion.transitions.of(Property::Color), None);
        let mut motion = read("transition-property", "opacity, width, color");
        assert_eq!(
            motion.transitions.of(Property::Color),
            None,
            "it takes no time"
        );
        motion.set("transition-duration", &css::tokenize("1s, 2s"));
        let duration = |of| motion.transitions.of(of).map(|pace| pace.duration);
        assert_eq!(
            (duration(Property::Opacity), duration(Property::Color)),
            (Some(1.0), Some(1.0))
        );
        assert_eq!(
            read("transition", "none").transitions.of(Property::Opacity),
            None
        );
        assert!(read("transition", ".2s")
            .transitions
            .of(Property::Background)
            .is_some());
        assert!(!read("transition", "width .2s").fades());
    }

    #[test]
    fn an_animation_is_read_in_whatever_order_and_one_that_is_not_one_is_not() {
        let said = |value: &str| read("animation", value).css()[1].1.clone();
        assert_eq!(
            said("1.2s infinite spin linear"),
            "spin 1.2s linear 0s infinite normal none"
        );
        assert_eq!(
            said("in .3s cubic-bezier(.2,0,0,1) 50ms 2 alternate both"),
            "in 0.3s cubic-bezier(0.2, 0, 0, 1) 0.05s 2 alternate both"
        );
        assert_eq!(said("none"), "none");
        assert_eq!(
            said("a 1s, b 2s steps(3)")
                .matches("steps(3, jump-end)")
                .count(),
            1
        );
        assert_eq!(said("spin 1s 4px"), "none", "a length has no place in it");
    }

    #[test]
    fn a_curve_starts_and_ends_where_it_should_and_goes_as_browsers_have_it() {
        for easing in [
            Easing::Linear,
            Easing::EASE,
            Easing::Curve([0.3, 1.5, 0.6, 1.0]),
        ] {
            assert_eq!((easing.at(0.0), easing.at(1.0)), (0.0, 1.0), "{easing:?}");
        }
        assert!((Easing::EASE.at(0.5) - 0.8024).abs() < 0.001);
        assert!((Easing::Curve([0.42, 0.0, 0.58, 1.0]).at(0.5) - 0.5).abs() < 0.001);
        assert!(
            Easing::Curve([0.3, 1.8, 0.6, 1.0]).at(0.6) > 1.0,
            "it swings past"
        );
    }

    #[test]
    fn steps_jump_and_say_when_they_do_next() {
        let of = |css: &str| easing(&css::tokenize(css)).unwrap();
        let three = of("steps(3)");
        let at = [0.0, 0.3, 0.4, 0.99, 1.0].map(|time| (three.at(time) * 3.0).round());
        assert_eq!(at, [0.0, 0.0, 1.0, 2.0, 3.0]);
        assert_eq!(three.next(0.1), 1.0 / 3.0);
        assert_eq!(three.next(0.9), 1.0);
        assert_eq!(Easing::EASE.next(0.4), 0.4);
        assert_eq!(of("steps(2, jump-none)").at(0.6), 1.0);
        assert_eq!(of("step-start").at(0.0), 1.0);
        for wrong in [
            "steps(0)",
            "steps(1, jump-none)",
            "cubic-bezier(2, 0, 0, 1)",
            "fast",
        ] {
            assert_eq!(easing(&css::tokenize(wrong)), None, "{wrong}");
        }
    }
}
