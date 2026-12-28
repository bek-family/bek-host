//! What of a page moves by itself: a `transition` from what an element was to
//! what it is styled now, an `animation` through its `@keyframes`.
//!
//! The styles are those the page ends at. As it is drawn, what moves is put
//! over them as it is at that moment, and taken off again before the page is
//! styled anew: only what is drawn moves, so a page is neither styled nor
//! laid out for it. The time is the renderer's (`Document::set_clock`); a page
//! that is given none is drawn as it ends.

use std::time::Duration;

use super::css::{self, Declaration, Env};
use super::layout::Rect;
use super::style::{framed, Display, Style};
use super::timing::{easing, Animations, Direction, Easing, Fill, Motion, Pace, Property};
use super::transform::{Transform, MIDDLE};
use super::values::Color;
use super::{Document, NodeId, NodeMap, ROOT};

/// The time a page moves by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    /// Since whenever, always the same.
    pub now: Duration,
    /// How many times longer than its sheet says each movement takes: the
    /// person's choice.
    pub pace: f32,
}

/// How far along an animation that takes its element to the right is, as it
/// has moved it so far (`Document::turned`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turned {
    /// When it began, when it is that far, and when it ends, by the clock.
    pub began: Duration,
    pub now: Duration,
    pub ends: Duration,
    /// How far it moves its element in all.
    pub far: f32,
}

/// The last moment a finger takes an animation to, of the time from 0 to 1:
/// it ends once it is let go.
const NEARLY: f32 = 0.9999;

/// What something that moves is, at a moment.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Opacity(f32),
    Transform(Transform),
    Color(Color),
}

impl Value {
    fn of(style: &Style, property: Property) -> Value {
        match property {
            Property::Opacity => Value::Opacity(style.opacity),
            Property::Transform => Value::Transform(style.transform.clone()),
            Property::Background => Value::Color(style.background),
            Property::Color => Value::Color(style.color),
        }
    }

    fn put(self, style: &mut Style, property: Property) {
        match (self, property) {
            (Value::Opacity(opacity), _) => style.opacity = opacity,
            (Value::Transform(transform), _) => style.transform = transform,
            (Value::Color(color), Property::Color) => style.color = color,
            (Value::Color(color), _) => style.background = color,
        }
    }

    /// `at` of the way from this to `to`; before the one and past the other
    /// too, when it swings.
    fn mixed(&self, to: &Value, at: f32) -> Value {
        match (self, to) {
            (Value::Opacity(a), Value::Opacity(b)) => {
                Value::Opacity((a + (b - a) * at).clamp(0.0, 1.0))
            }
            (Value::Transform(a), Value::Transform(b)) => Value::Transform(a.mixed(b, at)),
            (Value::Color(a), Value::Color(b)) => Value::Color(between(*a, *b, at)),
            _ => to.clone(),
        }
    }
}

/// A colour between two: a clear one takes the other's, as clear as it is.
fn between(from: Color, to: Color, at: f32) -> Color {
    let [.., from_alpha] = from.0.map(f32::from);
    let [.., to_alpha] = to.0.map(f32::from);
    let alpha = (from_alpha + (to_alpha - from_alpha) * at).clamp(0.0, 255.0);
    if alpha <= 0.0 {
        return Color::TRANSPARENT;
    }
    let mut mixed = [0, 0, 0, alpha.round() as u8];
    for (i, channel) in mixed.iter_mut().take(3).enumerate() {
        let (a, b) = (
            f32::from(from.0[i]) * from_alpha,
            f32::from(to.0[i]) * to_alpha,
        );
        *channel = ((a + (b - a) * at) / alpha).round().clamp(0.0, 255.0) as u8;
    }
    Color(mixed)
}

/// Where in its time something is.
enum Phase {
    /// It has not begun.
    Waiting,
    /// How far through its time, 0 to 1.
    Going(f32),
    Over,
}

/// A sheet's seconds to the microsecond: a tenth is a tenth.
fn fine(seconds: f32) -> f64 {
    (f64::from(seconds) * 1e6).round() / 1e6
}

/// Seconds from one moment of the clock to another, less those waited; none
/// back. As fine after days as at first; to the nanosecond, as the clock is,
/// so that what is to end now has.
fn since(began: Duration, now: Duration, delay: f32) -> f64 {
    let gone = now.saturating_sub(began).as_secs_f64() - fine(delay);
    (gone * 1e9).round() / 1e9
}

/// The moment so many seconds after another.
fn after(began: Duration, seconds: f64) -> Duration {
    began + Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::ZERO)
}

/// A property on its way to what its element is styled now.
#[derive(Clone, Debug)]
struct Change {
    property: Property,
    from: Value,
    to: Value,
    began: Duration,
    pace: Pace,
    /// Where it came from, for the way back; and how much of the whole way
    /// this one is: turned round halfway, it takes half as long.
    back: Value,
    part: f32,
}

impl Change {
    fn phase(&self, now: Duration) -> Phase {
        let gone = since(self.began, now, self.pace.delay);
        let long = fine(self.pace.duration);
        if gone < 0.0 {
            Phase::Waiting
        } else if gone >= long {
            Phase::Over
        } else {
            Phase::Going((gone / long) as f32)
        }
    }

    /// How much of its way is behind it.
    fn way(&self, now: Duration) -> f32 {
        match self.phase(now) {
            Phase::Waiting => 0.0,
            Phase::Going(time) => self.pace.easing.at(time),
            Phase::Over => 1.0,
        }
    }

    fn value(&self, now: Duration) -> Value {
        self.from.mixed(&self.to, self.way(now))
    }

    /// When it is next otherwise than now.
    fn next(&self, now: Duration) -> Duration {
        let pace = self.pace;
        match self.phase(now) {
            Phase::Waiting => after(self.began, fine(pace.delay)),
            Phase::Going(time) if pace.easing.next(time) > time => {
                let next =
                    fine(pace.delay) + f64::from(pace.easing.next(time)) * fine(pace.duration);
                after(self.began, next).max(now)
            }
            _ => now,
        }
    }
}

/// What an animation has one property go through.
#[derive(Clone, Debug)]
struct Track {
    property: Property,
    /// When, from 0 to 1, from the first to the last; what it is then, none
    /// being what its element is styled; and how it goes on to the next.
    frames: Vec<(f32, Option<Value>, Easing)>,
}

impl Track {
    /// The two frames that `time` is between, and how far from the one to
    /// the other.
    fn around(&self, time: f32) -> (usize, f32) {
        let last = self.frames.len().saturating_sub(2);
        let before = self.frames.iter().rposition(|(at, ..)| *at <= time);
        let first = before.unwrap_or(0).min(last);
        let (from, to) = (self.frames[first].0, self.frames[first + 1].0);
        let part = if to > from {
            (time - from) / (to - from)
        } else {
            1.0
        };
        (first, part.clamp(0.0, 1.0))
    }

    fn value(&self, time: f32, styled: &Value) -> Value {
        let (first, part) = self.around(time);
        let (_, from, easing) = &self.frames[first];
        let (_, to, _) = &self.frames[first + 1];
        let (from, to) = (
            from.as_ref().unwrap_or(styled),
            to.as_ref().unwrap_or(styled),
        );
        from.mixed(to, easing.at(part))
    }

    /// When it is next otherwise than at `time`.
    fn next(&self, time: f32) -> f32 {
        let (first, part) = self.around(time);
        let ((from, one, easing), (to, other, _)) = (&self.frames[first], &self.frames[first + 1]);
        let next = if one == other { 1.0 } else { easing.next(part) };
        if next > part {
            from + next * (to - from)
        } else {
            time
        }
    }
}

/// An animation of an element.
#[derive(Clone, Debug)]
struct Play {
    name: String,
    began: Duration,
    pace: Pace,
    count: f32,
    direction: Direction,
    fill: Fill,
    tracks: Vec<Track>,
    /// Whether it has ended, and that is told.
    over: bool,
}

impl Play {
    /// How long it goes on, in seconds; forever, maybe.
    fn long(&self) -> f64 {
        if self.pace.duration > 0.0 {
            fine(self.pace.duration) * f64::from(self.count)
        } else {
            0.0
        }
    }

    /// How often it has been gone through, and how far through this time.
    fn turn(&self, now: Duration) -> (f32, f32) {
        let gone = since(self.began, now, self.pace.delay);
        let turns = gone / fine(self.pace.duration);
        (turns.floor() as f32, turns.fract() as f32)
    }

    fn phase(&self, now: Duration) -> Phase {
        let gone = since(self.began, now, self.pace.delay);
        if self.over || (gone >= 0.0 && gone >= self.long()) {
            Phase::Over
        } else if gone < 0.0 {
            Phase::Waiting
        } else {
            Phase::Going(self.turned(self.turn(now)))
        }
    }

    /// Where in its frames it is, as it goes there and back.
    fn turned(&self, (turns, time): (f32, f32)) -> f32 {
        let odd = self.direction.turns && turns % 2.0 == 1.0;
        if self.direction.back != odd {
            1.0 - time
        } else {
            time
        }
    }

    /// Where in its frames it is, if anything of them is seen.
    fn time(&self, now: Duration) -> Option<f32> {
        match self.phase(now) {
            Phase::Waiting => self.fill.before.then(|| self.turned((0.0, 0.0))),
            Phase::Going(time) => Some(time),
            Phase::Over if self.fill.after => Some(self.last()),
            Phase::Over => None,
        }
    }

    fn last(&self) -> f32 {
        if !self.count.is_finite() {
            return self.turned((0.0, 0.0));
        }
        let whole = self.count > 0.0 && self.count.fract() == 0.0;
        self.turned(if whole {
            (self.count - 1.0, 1.0)
        } else {
            (self.count.floor(), self.count.fract())
        })
    }

    /// When it is next otherwise than now, if ever.
    fn next(&self, now: Duration) -> Option<Duration> {
        let time = match self.phase(now) {
            Phase::Over => return None,
            Phase::Waiting => return Some(after(self.began, fine(self.pace.delay))),
            Phase::Going(time) => time,
        };
        let (turns, gone) = self.turn(now);
        if self.turned((turns, gone)) != gone {
            return Some(now);
        }
        let next = self.tracks.iter().map(|track| track.next(time));
        let next = next.fold(1.0, f32::min);
        if next <= time {
            return Some(now);
        }
        let turns = f64::from(turns) + f64::from(next);
        let next = fine(self.pace.delay) + turns * fine(self.pace.duration);
        Some(after(self.began, next).max(now))
    }

    /// As it has moved its element, of a box `rect` and a `transform` of its
    /// own, by `by` to the right from where it began; none when it takes it
    /// nowhere there, once.
    fn moved(&self, (own, rect): (&Transform, &Rect), by: f32) -> Option<Turned> {
        let moves = |track: &&Track| track.property == Property::Transform;
        let track = self.tracks.iter().find(moves)?;
        let own = Value::Transform(own.clone());
        let x = |time: f32| match track.value(self.turned((0.0, time)), &own) {
            Value::Transform(is) => is.matrix(MIDDLE, rect).apply(rect.x, rect.y).0,
            _ => rect.x,
        };
        let (start, far) = (x(0.0), x(1.0) - x(0.0));
        if self.over || self.count != 1.0 || self.pace.duration <= 0.0 || far < 1.0 {
            return None;
        }
        // Halved until it is as fine as a pixel, and finer.
        let (mut before, mut there) = (0.0, NEARLY);
        for _ in 0..20 {
            let half = f32::midpoint(before, there);
            if x(half) - start < by {
                before = half;
            } else {
                there = half;
            }
        }
        let when = |time: f32| {
            let gone = f64::from(time) * fine(self.pace.duration);
            after(self.began, fine(self.pace.delay) + gone)
        };
        Some(Turned {
            began: when(0.0),
            now: when(if by > 0.0 { there } else { 0.0 }),
            ends: when(1.0),
            far,
        })
    }

    /// When it ends, if it does and has not.
    fn end(&self) -> Option<Duration> {
        let some = !self.over && self.long().is_finite();
        some.then(|| after(self.began, fine(self.pace.delay) + self.long()))
    }
}

/// An element that moves, or has.
#[derive(Clone, Debug)]
struct Moving {
    node: NodeId,
    changes: Vec<Change>,
    plays: Vec<Play>,
}

/// What of an element's style was put aside for what is seen of it now.
struct Aside {
    node: NodeId,
    opacity: f32,
    transform: Transform,
    background: Color,
    color: Color,
    border_color: [Option<Color>; 4],
    lifted: bool,
}

impl Aside {
    fn of(node: NodeId, style: &Style) -> Aside {
        Aside {
            node,
            opacity: style.opacity,
            transform: style.transform.clone(),
            background: style.background,
            color: style.color,
            border_color: style.border_color,
            lifted: style.lifted,
        }
    }

    fn put_back(self, style: &mut Style) {
        style.opacity = self.opacity;
        style.transform = self.transform;
        style.background = self.background;
        style.color = self.color;
        style.border_color = self.border_color;
        style.lifted = self.lifted;
    }
}

/// The end of a movement, for its element to be told of: which, and the name
/// of what moved.
pub(crate) type Ended = (NodeId, &'static str, String);

/// A page newly styled: how it was, those looked at, and whether they move
/// from what they were (a page on another screen does not).
pub(crate) struct Styled<'a> {
    pub env: &'a Env,
    pub is: &'a NodeMap<Style>,
    pub was: &'a NodeMap<Style>,
    pub of: Vec<NodeId>,
    pub moves: bool,
}

/// All that moves on a page.
#[derive(Default)]
pub(crate) struct Motions {
    pub clock: Option<Clock>,
    moving: Vec<Moving>,
    aside: Vec<Aside>,
}

impl Motions {
    /// Whether nothing moves, nor holds where it moved to.
    pub fn none(&self) -> bool {
        self.moving.is_empty() && self.aside.is_empty()
    }

    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.moving.iter().map(|moving| moving.node)
    }

    /// The styles as they are without what moves.
    pub fn put_back(&mut self, styles: &mut NodeMap<Style>) {
        // The last first: an element may have been put aside twice.
        while let Some(aside) = self.aside.pop() {
            if let Some(style) = styles.get_mut(&aside.node) {
                aside.put_back(style);
            }
        }
    }

    /// The page styled anew, what moves put back: what goes from what it was
    /// to what it is, and what begins or is no more. Those changes there is
    /// no clock for are over, and told.
    pub fn follow(&mut self, doc: &Document, styled: &Styled) -> Vec<Ended> {
        let mut ended = Vec::new();
        let had = std::mem::take(&mut self.moving).into_iter();
        let mut had: NodeMap<Moving> = had.map(|moving| (moving.node, moving)).collect();
        for &node in &styled.of {
            let moving = had.remove(&node);
            let shown = |style: &&Style| style.display != Display::None;
            let Some(is) = styled.is.get(&node).filter(shown) else {
                continue;
            };
            let was = styled.was.get(&node).filter(shown);
            let mut moving = moving.filter(|_| was.is_some()).unwrap_or(Moving {
                node,
                changes: Vec::new(),
                plays: Vec::new(),
            });
            let motion = is.motion.clone().unwrap_or_default();
            let was = was.filter(|_| styled.moves);
            self.change(&mut moving, (was, is), &motion, &mut ended);
            self.play(&mut moving, (doc, styled), &motion.animations);
            if !moving.changes.is_empty() || !moving.plays.is_empty() {
                self.moving.push(moving);
            }
        }
        had.retain(|node, _| styled.is.contains_key(node));
        self.moving.extend(had.into_values());
        self.moving.sort_unstable_by_key(|moving| moving.node);
        ended
    }

    fn change(
        &self,
        moving: &mut Moving,
        (was, is): (Option<&Style>, &Style),
        motion: &Motion,
        ended: &mut Vec<Ended>,
    ) {
        for property in Property::ALL {
            let running = moving.changes.iter().position(|c| c.property == property);
            let running = running.map(|at| moving.changes.remove(at));
            let (to, pace) = (Value::of(is, property), motion.transitions.of(property));
            let Some(pace) = pace else { continue };
            if running.as_ref().is_some_and(|change| change.to == to) {
                moving.changes.extend(running);
                continue;
            }
            let Some(was) = was else { continue };
            let Some(clock) = self.clock else {
                if Value::of(was, property) != to {
                    ended.push((moving.node, "transitionend", property.name().into()));
                }
                continue;
            };
            let now = clock.now;
            let from = running.as_ref().map(|change| change.value(now));
            let from = from.unwrap_or_else(|| Value::of(was, property));
            if from == to {
                continue;
            }
            // Back before it was there: as much less time as it is less far.
            let turned = running.filter(|change| change.back == to);
            let (back, part) = turned.map_or((from.clone(), 1.0), |change| {
                let part = change.way(now) * change.part + 1.0 - change.part;
                (change.to, part.abs().clamp(0.0, 1.0))
            });
            let delay = if pace.delay < 0.0 {
                pace.delay * part
            } else {
                pace.delay
            };
            moving.changes.push(Change {
                property,
                from,
                to,
                began: now,
                pace: Pace {
                    delay: delay * clock.pace,
                    duration: pace.duration * part * clock.pace,
                    ..pace
                },
                back,
                part,
            });
        }
    }

    /// The animations of an element: those it had go on, with their frames as
    /// its style makes them now.
    fn play(&self, moving: &mut Moving, (doc, styled): (&Document, &Styled), all: &Animations) {
        let mut had = std::mem::take(&mut moving.plays);
        for (index, name) in all.names.iter().enumerate() {
            let (pace, (count, direction, fill)) = (all.pace(index), all.goes(index));
            let at = had.iter().position(|play| play.name == *name);
            let had = at.map(|at| had.remove(at));
            let over = had.as_ref().is_some_and(|had| had.over);
            let tracks = if over && !fill.after {
                Vec::new()
            } else if let Some(tracks) = tracks((doc, styled), moving.node, (name, pace.easing)) {
                tracks
            } else {
                continue;
            };
            let times = self.clock.map_or(1.0, |clock| clock.pace);
            moving.plays.push(Play {
                name: name.clone(),
                began: had.as_ref().map_or_else(
                    || self.clock.map_or(Duration::ZERO, |clock| clock.now),
                    |had| had.began,
                ),
                pace: Pace {
                    delay: pace.delay * times,
                    duration: pace.duration * times,
                    ..pace
                },
                count,
                direction,
                fill,
                tracks,
                over,
            });
        }
    }

    /// `styles`, as the page ends, made as it is now; and what has ended.
    pub fn show(&mut self, doc: &Document, styles: &mut NodeMap<Style>) -> Vec<Ended> {
        self.put_back(styles);
        let mut ended = Vec::new();
        for moving in self.moving.iter_mut().filter(|moving| !moving.is_past()) {
            let node = moving.node;
            let Some(style) = styles.get(&node) else {
                continue;
            };
            let mut seen = moving.seen(style, self.clock);
            seen.told(moving, &mut ended);
            if seen.values.is_empty() && !seen.lifted {
                continue;
            }
            let style = styles.get_mut(&node).expect("just found");
            self.aside.push(Aside::of(node, style));
            style.lifted |= seen.lifted;
            for (property, value) in std::mem::take(&mut seen.values) {
                if let (Property::Color, Value::Color(shown)) = (property, &value) {
                    color(doc, styles, (node, *shown), &mut self.aside);
                } else if let Some(style) = styles.get_mut(&node) {
                    value.put(style, property);
                }
            }
        }
        self.moving
            .retain(|moving| !moving.changes.is_empty() || !moving.plays.is_empty());
        ended
    }

    /// The animation that takes `node`, of that style and that box, to the
    /// right, as it has moved it by `by`.
    pub fn turned(&self, node: NodeId, (is, rect): (&Style, &Rect), by: f32) -> Option<Turned> {
        let aside = self.aside.iter().find(|aside| aside.node == node);
        let own = aside.map_or(&is.transform, |aside| &aside.transform);
        let moving = self.moving.iter().find(|moving| moving.node == node)?;
        let mut plays = moving.plays.iter().rev();
        plays.find_map(|play| play.moved((own, rect), by))
    }

    /// When the page is next to be drawn for what moves on it: now, for
    /// something in sight; later, for what is waited for, or is out of sight
    /// and ends; never, when nothing moves.
    pub fn next(&self, doc: &Document) -> Option<Duration> {
        let now = self.clock?.now;
        let times = self.moving.iter().filter_map(|moving| {
            // What ends is soon over, wherever it is; what goes on forever
            // is drawn only where it is seen.
            let changes = moving.changes.iter().map(|change| change.next(now));
            let ends = |play: &&Play| play.long().is_finite();
            let plays = moving.plays.iter().filter(ends);
            let plays = plays.filter_map(|play| Some(play.next(now)?.min(play.end()?)));
            let soon = changes.chain(plays).min();
            if soon == Some(now) || !moving.plays.iter().any(|play| !play.long().is_finite()) {
                return soon;
            }
            let forever = moving.plays.iter().filter(|play| !ends(play));
            let forever = forever.filter_map(|play| play.next(now)).min();
            let forever = forever.filter(|_| moving.in_sight(doc));
            soon.into_iter().chain(forever).min()
        });
        times.min()
    }
}

/// What is seen of an element that moves, over its style.
#[derive(Default)]
struct Seen {
    values: Vec<(Property, Value)>,
    lifted: bool,
    /// Those of its changes and its animations that are over.
    changed: Vec<Property>,
    played: Vec<usize>,
}

impl Seen {
    fn put(&mut self, property: Property, value: Value) {
        self.values.retain(|(other, _)| *other != property);
        self.values.push((property, value));
    }

    /// What is over told of, once, and let go: but an animation, whose name
    /// its element still has, and which may hold its last frame.
    fn told(&self, moving: &mut Moving, ended: &mut Vec<Ended>) {
        let node = moving.node;
        for property in &self.changed {
            moving.changes.retain(|change| change.property != *property);
            ended.push((node, "transitionend", property.name().into()));
        }
        for play in &self.played {
            moving.plays[*play].over = true;
            ended.push((node, "animationend", moving.plays[*play].name.clone()));
        }
    }
}

/// Whether what moves it takes a picture of the element.
fn lifts(property: Property) -> bool {
    matches!(property, Property::Opacity | Property::Transform)
}

impl Moving {
    /// Whether all of it is over, and nothing of it is left to be seen.
    fn is_past(&self) -> bool {
        let past = |play: &Play| play.over && !play.fill.after;
        self.changes.is_empty() && self.plays.iter().all(past)
    }

    fn seen(&self, style: &Style, clock: Option<Clock>) -> Seen {
        let mut seen = Seen::default();
        for (index, play) in self.plays.iter().enumerate() {
            // With no clock, what ends has, and what does not is not begun.
            let over = clock.is_none() && play.long().is_finite();
            if clock.is_none() && !over {
                continue;
            }
            let now = clock.map_or(Duration::ZERO, |clock| clock.now);
            let over = over || matches!(play.phase(now), Phase::Over);
            if over && !play.over {
                seen.played.push(index);
            }
            let time = if over {
                play.fill.after.then(|| play.last())
            } else {
                play.time(now)
            };
            for track in &play.tracks {
                seen.lifted |= !over && lifts(track.property);
                if let Some(time) = time {
                    let styled = Value::of(style, track.property);
                    seen.put(track.property, track.value(time, &styled));
                }
            }
        }
        for change in &self.changes {
            match clock.map(|clock| (clock.now, change.phase(clock.now))) {
                None | Some((_, Phase::Over)) => seen.changed.push(change.property),
                Some((now, _)) => {
                    seen.lifted |= lifts(change.property);
                    seen.put(change.property, change.value(now));
                }
            }
        }
        seen
    }

    /// Whether any of it may be seen where it is, or goes.
    fn in_sight(&self, doc: &Document) -> bool {
        let tracks = self.plays.iter().flat_map(|play| &play.tracks);
        let mut moves: Vec<Transform> = Vec::new();
        let mut fades = false;
        for track in tracks {
            fades |= track.property == Property::Opacity;
            let to = track.frames.iter().filter_map(|frame| frame.1.as_ref());
            moves.extend(to.filter_map(|value| match value {
                Value::Transform(transform) => Some(transform.clone()),
                _ => None,
            }));
        }
        let style = doc.computed(self.node);
        let clear = style.is_none_or(|style| style.opacity <= 0.0) && !fades;
        !clear && doc.in_sight(self.node, &moves)
    }
}

/// What an element's animation of that name goes through, each of what can
/// move that a frame of it says something of; none when no sheet has it.
fn tracks(
    (doc, styled): (&Document, &Styled),
    node: NodeId,
    (name, pace): (&str, Easing),
) -> Option<Vec<Track>> {
    let keyframes = doc.rules().keyframes(name, styled.env)?;
    let style = styled.is.get(&node)?;
    let initial = Style::initial();
    let parent = doc.parent(node).and_then(|parent| styled.is.get(&parent));
    let parent = parent.unwrap_or(&initial);
    let rem = styled.is.get(&ROOT).map_or(16.0, |root| root.font_size);
    let frames = keyframes.frames.iter().map(|frame| {
        let own = |d: &&Declaration| d.name.ends_with("animation-timing-function");
        let own = frame.declarations.iter().rev().find(own);
        let own = own.and_then(|d| easing(css::trim(&d.value)));
        let framed = framed((style, parent), &frame.declarations, (styled.env, rem));
        (frame, own.unwrap_or(pace), framed)
    });
    let frames: Vec<_> = frames.collect();
    let track = |property: Property| {
        let mut all: Vec<(f32, Option<Value>, Easing)> = Vec::new();
        for (frame, easing, framed) in &frames {
            let names = frame.declarations.iter().map(|d| Property::named(&d.name));
            if names.into_iter().any(|named| named == Some(property)) {
                // The last said of one moment.
                all.retain(|(at, ..)| *at != frame.at);
                all.push((frame.at, Some(Value::of(framed, property)), *easing));
            }
        }
        // From what it is styled, and to that, where no frame says.
        let (first, last) = (all.first()?.0, all.last()?.0);
        if first > 0.0 {
            all.insert(0, (0.0, None, pace));
        }
        if last < 1.0 {
            all.push((1.0, None, pace));
        }
        Some(Track {
            property,
            frames: all,
        })
    };
    Some(Property::ALL.into_iter().filter_map(track).collect())
}

/// An element's text `shown` in a colour, and that of all in it that has it
/// from it, with the borders in it: those of the same.
fn color(
    doc: &Document,
    styles: &mut NodeMap<Style>,
    (node, shown): (NodeId, Color),
    aside: &mut Vec<Aside>,
) {
    let Some(end) = styles.get(&node).map(|style| style.color) else {
        return;
    };
    let mut left = vec![node];
    while let Some(id) = left.pop() {
        let Some(style) = styles.get_mut(&id).filter(|style| style.color == end) else {
            continue;
        };
        if id != node {
            aside.push(Aside::of(id, style));
        }
        style.color = shown;
        for border in style.border_color.iter_mut().filter(|c| **c == Some(end)) {
            *border = Some(shown);
        }
        left.extend(doc.children(id));
    }
}
