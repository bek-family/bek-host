//! The display list (ADR-4): the laid-out page as things to draw, in the
//! order to draw them — and the same walk run backwards to find what a
//! pointer is over.
//!
//! Everything a renderer should not have to decide is decided here: what is
//! visible, what clips what, how far a scroll container has scrolled, how
//! opacity multiplies down the tree, which control sits where. A renderer
//! (`gui.rs`) turns each `Item` into its own shapes and widgets.

use super::layout::{Approx, Content, Font, Fonts, InlineBox, Layout, Paragraph, Placed, Rect};
use super::style::{self as st, BorderStyle, Gradient, Shadow, Style};
use super::svg::{self, Shape};
use super::transform::{Matrix, Transform};
use super::values::{self, Color, Length};
use super::{Document, Kind, NodeId, NodeMap, ROOT};

/// One thing to draw.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Clip what follows to `rect` — already narrowed by the clip it is in —
    /// until the matching `Unclip`.
    Clip(Rect),
    Unclip,
    Shadow {
        rect: Rect,
        radius: [f32; 4],
        shadow: Shadow,
    },
    Fill {
        rect: Rect,
        radius: [f32; 4],
        color: Color,
    },
    Gradient {
        rect: Rect,
        radius: [f32; 4],
        gradient: Gradient,
    },
    /// top, right, bottom, left.
    Border {
        rect: Rect,
        radius: [f32; 4],
        widths: [f32; 4],
        colors: [Color; 4],
        style: BorderStyle,
    },
    Text {
        rect: Rect,
        paragraph: Paragraph,
    },
    Image {
        rect: Rect,
        handle: u32,
        opacity: f32,
        fit: st::ObjectFit,
        /// Its element's corners, as its `border-radius` rounds them: the
        /// picture is clipped to them.
        radius: [f32; 4],
    },
    /// A text field: the renderer's own editing widget goes here.
    Field {
        rect: Rect,
        node: NodeId,
        value: String,
        placeholder: String,
        font: Font,
        multiline: bool,
        password: bool,
        /// Not to be edited: `disabled`, or `readonly` — which still lets
        /// the text be selected.
        disabled: bool,
        readonly: bool,
        /// `maxlength`.
        max_chars: Option<usize>,
        /// `caret-color`, else its text's.
        caret: Color,
        /// `--bek-hint`, else its text's at half: what its `placeholder` is
        /// drawn in.
        hint: Color,
    },
    /// A `select`, closed: the chosen option and an arrow; its options are
    /// the renderer's to offer when it is tapped.
    Select {
        rect: Rect,
        node: NodeId,
        options: Vec<String>,
        selected: usize,
        font: Font,
        disabled: bool,
    },
    /// A checkbox's tick or a radio's dot, inside its box; a switch's knob
    /// (`switch`), at the right of its track when it is checked.
    Check {
        rect: Rect,
        checked: bool,
        radio: bool,
        switch: bool,
        mark: Color,
    },
    Range {
        rect: Rect,
        node: NodeId,
        fraction: f32,
        min: f32,
        max: f32,
        /// 0 for none.
        step: f32,
        accent: Color,
        track: Color,
        disabled: bool,
    },
    Progress {
        rect: Rect,
        radius: [f32; 4],
        fraction: f32,
        color: Color,
    },
    /// A shape of a drawing (`svg`) whose box is `rect`: its outline is from
    /// the box's top left, and may reach past it, where nothing is drawn.
    Shape {
        rect: Rect,
        shape: Shape,
    },
    /// A list item's bullet or number, left of `rect`, its first line.
    Marker {
        rect: Rect,
        kind: st::ListStyle,
        ordinal: u32,
        font: Font,
        line: f32,
    },
    /// An element drawn elsewhere than it is laid out, larger or turned
    /// (`transform`), with all that is in it: one picture of `items`, faded
    /// as one.
    Layer {
        node: NodeId,
        /// Its box, where it would be without that.
        rect: Rect,
        /// What takes the points of `items`, whose places are from the box's
        /// top left, to where they are drawn, from there too.
        matrix: Matrix,
        opacity: f32,
        items: Vec<Item>,
    },
}

/// Where the walk is: how far scrolling has moved things, what clips them,
/// how faded they are, and whether their container is visible.
#[derive(Clone, Copy)]
struct Walk {
    dx: f32,
    dy: f32,
    /// The same for what is fixed, which no scrolling moves.
    fixed: (f32, f32),
    clip: Option<Rect>,
    /// What takes the walk's places to the page's, within a layer or several,
    /// and what clips those on the page.
    onto: Matrix,
    shown: Option<Rect>,
    /// What a sticky element is kept in sight of, where it is drawn: the
    /// nearest container that clips, within its padding.
    port: Option<Rect>,
    /// The box around, within its padding and where it is drawn: a sticky
    /// element does not leave it.
    within: Rect,
    opacity: f32,
    visible: bool,
}

impl Walk {
    const PAGE: Walk = Walk {
        dx: 0.0,
        dy: 0.0,
        fixed: (0.0, 0.0),
        clip: None,
        onto: Matrix::NONE,
        shown: None,
        port: None,
        within: Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        },
        opacity: 1.0,
        visible: true,
    };

    fn place(&self, r: Rect) -> Rect {
        Rect {
            x: r.x + self.dx,
            y: r.y + self.dy,
            ..r
        }
    }

    /// The walk with all that is from here on moved so far.
    fn moved(self, x: f32, y: f32) -> Walk {
        let by = |r: Rect| Rect {
            x: r.x + x,
            y: r.y + y,
            ..r
        };
        Walk {
            dx: self.dx + x,
            dy: self.dy + y,
            fixed: (self.fixed.0 + x, self.fixed.1 + y),
            port: self.port.map(by),
            within: by(self.within),
            ..self
        }
    }

    /// The walk gone on in a layer: the places in it are from the top left
    /// of `rect`, and `matrix` takes them to where they are drawn, from
    /// there too.
    fn in_layer(self, rect: &Rect, matrix: &Matrix) -> Walk {
        let there = Matrix::moved(rect.x, rect.y).after(matrix);
        Walk {
            clip: None,
            onto: self.onto.after(&there),
            shown: self.clip.map(|clip| self.on_page(&clip)).or(self.shown),
            ..self.moved(-rect.x, -rect.y)
        }
    }

    /// What is seen on the page of a box where the walk is.
    fn on_page(&self, r: &Rect) -> Rect {
        let there = self.onto.around(r);
        self.shown.map_or(there, |shown| shown.intersect(&there))
    }
}

/// Whether an element's content is clipped to it, and whether it scrolls:
/// the root does both when the page scrolls within its viewport.
fn clips(doc: &Document, id: NodeId, s: &Style) -> (bool, bool) {
    let root = id == ROOT && doc.scrolls_root();
    let clip = root || s.overflow.iter().any(|o| *o != st::Overflow::Visible);
    let scroll = root
        || s.overflow
            .iter()
            .any(|o| matches!(o, st::Overflow::Scroll | st::Overflow::Auto));
    (clip, scroll)
}

/// Corner radii in pixels, a percentage taken of the shorter side, none
/// past half of it.
pub fn radii(s: &Style, r: &Rect) -> [f32; 4] {
    let side = r.w.min(r.h).max(0.0);
    // `max` then `min`, not `clamp`: neither panics on a NaN.
    s.radius
        .map(|l| l.resolve(side).unwrap_or(0.0).max(0.0).min(side / 2.0))
}

/// How far a scroll container can scroll, from its layout: only the ways
/// its `overflow` says, so that a strip scrolled sideways does not slip up
/// and down under a finger. The page itself goes up and down only, as a
/// phone's does: what is wider than it does not take it aside.
pub fn max_scroll(layout: &Layout, styles: &NodeMap<Style>, id: NodeId) -> (f32, f32) {
    let (Some(&i), Some(s)) = (layout.by_node.get(&id), styles.get(&id)) else {
        return (0.0, 0.0);
    };
    let b = &layout.boxes[i];
    let p = b.padding_rect();
    let scrolls = |axis: usize| {
        (id == ROOT && axis == 1)
            || matches!(s.overflow[axis], st::Overflow::Scroll | st::Overflow::Auto)
    };
    let far = |axis: usize, past: f32| if scrolls(axis) { past.max(0.0) } else { 0.0 };
    (far(0, b.extent.0 - p.w), far(1, b.extent.1 - p.h))
}

impl Item {
    /// Where it is, to be moved; what ends a clip is nowhere.
    pub fn rect_mut(&mut self) -> Option<&mut Rect> {
        match self {
            Item::Unclip => None,
            Item::Clip(rect)
            | Item::Shadow { rect, .. }
            | Item::Fill { rect, .. }
            | Item::Gradient { rect, .. }
            | Item::Border { rect, .. }
            | Item::Text { rect, .. }
            | Item::Image { rect, .. }
            | Item::Field { rect, .. }
            | Item::Select { rect, .. }
            | Item::Check { rect, .. }
            | Item::Range { rect, .. }
            | Item::Progress { rect, .. }
            | Item::Shape { rect, .. }
            | Item::Marker { rect, .. }
            | Item::Layer { rect, .. } => Some(rect),
        }
    }

    /// Drawn `opacity` (0 to 1) of what it is, for who draws no layers: each
    /// thing of one on its own, which where they lie over one another is not
    /// quite the same.
    pub fn fade(&mut self, opacity: f32) {
        match self {
            Item::Clip(_) | Item::Unclip => {}
            Item::Shadow { shadow, .. } => {
                shadow.color = Some(shadow.color.unwrap_or(Color::BLACK).faded(opacity));
            }
            Item::Fill { color, .. } | Item::Progress { color, .. } => {
                *color = color.faded(opacity);
            }
            Item::Gradient { gradient, .. } => {
                for (color, _) in &mut gradient.stops {
                    *color = color.faded(opacity);
                }
            }
            Item::Border { colors, .. } => *colors = colors.map(|c| c.faded(opacity)),
            Item::Text { paragraph, .. } => *paragraph = faded(paragraph, opacity),
            Item::Image { opacity: own, .. } | Item::Layer { opacity: own, .. } => *own *= opacity,
            Item::Field {
                font, caret, hint, ..
            } => {
                for color in [&mut font.color, caret, hint] {
                    *color = color.faded(opacity);
                }
            }
            Item::Select { font, .. } | Item::Marker { font, .. } => {
                font.color = font.color.faded(opacity);
            }
            Item::Check { mark, .. } => *mark = mark.faded(opacity),
            Item::Range { accent, track, .. } => {
                (*accent, *track) = (accent.faded(opacity), track.faded(opacity));
            }
            Item::Shape { shape, .. } => {
                shape.fill = shape.fill.map(|fill| fill.faded(opacity));
                if let Some(stroke) = &mut shape.stroke {
                    stroke.color = stroke.color.faded(opacity);
                }
            }
        }
    }

    /// One line for the headless runner: what, where, and the detail that
    /// matters; under a layer's, one for each thing in it.
    pub fn describe(&self) -> String {
        use super::css::number as n;
        let at = |r: &Rect| format!("{},{} {}x{}", n(r.x), n(r.y), n(r.w), n(r.h));
        match self {
            Item::Clip(r) => format!("clip {}", at(r)),
            Item::Unclip => "unclip".into(),
            Item::Shadow { rect, shadow, .. } => format!(
                "shadow {} {}px {}",
                at(rect),
                n(shadow.blur),
                shadow.color.map_or(String::new(), |c| c.css())
            ),
            Item::Layer {
                node,
                rect,
                matrix,
                opacity,
                items,
            } => {
                let matrix: Vec<String> = matrix.0.iter().map(|v| n(*v)).collect();
                let faded = if *opacity < 1.0 {
                    format!(" opacity {}", n(*opacity))
                } else {
                    String::new()
                };
                let mut lines =
                    format!("layer #{node} {} by {}{faded}", at(rect), matrix.join(" "));
                for item in items {
                    lines += &format!("\n  {}", item.describe().replace('\n', "\n  "));
                }
                lines
            }
            Item::Fill {
                rect,
                radius,
                color,
            } => format!("fill {} r{} {}", at(rect), n(radius[0]), color.css()),
            Item::Gradient { rect, gradient, .. } => {
                let stops: Vec<String> = gradient.stops.iter().map(|(c, _)| c.css()).collect();
                format!(
                    "gradient {} {}deg {}",
                    at(rect),
                    n(gradient.angle),
                    stops.join(" ")
                )
            }
            Item::Border {
                rect,
                widths,
                colors,
                ..
            } => format!("border {} {}px {}", at(rect), n(widths[0]), colors[0].css()),
            Item::Text { rect, paragraph } => {
                let mut line = format!("text {} {:?}", at(rect), paragraph.text());
                for r in paragraph.runs.iter() {
                    if !r.font.background.is_transparent() {
                        line += &format!(" [{:?} on {}]", r.text, r.font.background.css());
                    }
                }
                line
            }
            Item::Image { rect, handle, .. } => format!("image {} #{handle}", at(rect)),
            Item::Field {
                rect, node, value, ..
            } => format!("field #{node} {} {value:?}", at(rect)),
            Item::Select {
                rect,
                node,
                options,
                selected,
                ..
            } => format!(
                "select #{node} {} {:?}",
                at(rect),
                options.get(*selected).map_or("", String::as_str)
            ),
            Item::Check {
                rect,
                checked,
                radio,
                ..
            } => format!(
                "{} {} {}",
                if *radio { "radio" } else { "check" },
                at(rect),
                if *checked { "on" } else { "off" }
            ),
            Item::Range { rect, fraction, .. } => {
                format!("range {} {}%", at(rect), n(fraction * 100.0))
            }
            Item::Progress { rect, fraction, .. } => {
                format!("progress {} {}%", at(rect), n(fraction * 100.0))
            }
            Item::Shape { rect, shape } => {
                let paint = |c: Option<Color>| c.map_or("none".to_string(), |c| c.css());
                format!(
                    "shape {} {} steps, fill {}, stroke {}",
                    at(rect),
                    shape.outline.len(),
                    paint(shape.fill),
                    paint(shape.stroke.map(|s| s.color))
                )
            }
            Item::Marker {
                rect,
                kind,
                ordinal,
                ..
            } => format!("marker {} {} {ordinal}", at(rect), kind.css()),
        }
    }
}

/// The page, as things to draw.
pub fn display_list(doc: &Document, styles: &NodeMap<Style>, layout: &Layout) -> Vec<Item> {
    let mut out = Vec::new();
    if !layout.boxes.is_empty() {
        paint(doc, styles, layout, 0, Walk::PAGE, &mut out);
    }
    out
}

fn paint(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    i: usize,
    w: Walk,
    out: &mut Vec<Item>,
) {
    let b = &layout.boxes[i];
    let mut w = shifted(doc, &b.content, entered(doc, styles, b, w));
    let style = match &b.content {
        Content::Element(id) => styles.get(id).map(|s| (*id, s)),
        _ => None,
    };
    if let Some((node, s)) = style {
        w.opacity *= s.opacity;
        // What is about to come is told of before any of it is seen: who
        // draws it once has it drawn as it begins, not a frame into it.
        if w.opacity <= 0.0 && !s.lifted {
            return;
        }
        if let Some(matrix) = layered(s, b) {
            // Of no width or no height, nothing of it is seen.
            if matrix.inverse().is_none() {
                return;
            }
            let (rect, opacity) = (w.place(b.rect), w.opacity);
            let mut items = Vec::new();
            let inner = Walk {
                opacity: 1.0,
                ..w.in_layer(&rect, &matrix)
            };
            paint_box(doc, styles, layout, i, inner, &mut items);
            out.push(Item::Layer {
                node,
                rect,
                matrix,
                opacity,
                items,
            });
            return;
        }
    }
    paint_box(doc, styles, layout, i, w, out);
}

/// What takes the places in the box `b`, from its top left, to where its
/// `transform` has them drawn; none when it only moves them, or does
/// nothing, unless it does so by itself now. What fades by itself is a
/// picture of its own as long as it is faded, and not of a sudden otherwise
/// as that ends.
fn layered(s: &Style, b: &Placed) -> Option<Matrix> {
    let fades = || s.motion.as_ref().is_some_and(|motion| motion.fades());
    let lifted = s.lifted || (s.opacity < 1.0 && fades());
    let matrix = transformed(s, b).or(lifted.then_some(Matrix::NONE))?;
    (lifted || matrix.only_moves().is_none()).then_some(matrix)
}

fn transformed(s: &Style, b: &Placed) -> Option<Matrix> {
    let from_corner = Rect {
        x: 0.0,
        y: 0.0,
        ..b.rect
    };
    let some = !s.transform.0.is_empty();
    some.then(|| s.transform.matrix(s.transform_origin, &from_corner))
}

/// The box `i` and what is in it, where the walk is, as faded as it is.
fn paint_box(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    i: usize,
    w: Walk,
    out: &mut Vec<Item>,
) {
    let b = &layout.boxes[i];
    let rect = w.place(b.rect);
    match &b.content {
        Content::Line => {
            for &c in &b.children {
                paint(doc, styles, layout, c, w, out);
            }
        }
        Content::Text(p) => {
            if w.visible {
                out.push(Item::Text {
                    rect: rect.inset(b.padding),
                    paragraph: faded(&recoloured(doc, styles, p), w.opacity),
                });
            }
        }
        Content::Element(id) => {
            let Some(s) = styles.get(id) else {
                return;
            };
            let opacity = w.opacity;
            let visible = s.visibility == st::Visibility::Visible;
            let e = doc.nodes.get(id).and_then(|n| n.element());
            if visible {
                decorate(s, &rect, b.border, opacity, out);
                if e.is_some_and(|e| e.tag == "svg") {
                    let rect = rect.inset(b.border).inset(b.padding);
                    let shapes = svg::shapes(doc, styles, *id, (rect.w, rect.h), opacity);
                    out.extend(shapes.into_iter().map(|shape| Item::Shape { rect, shape }));
                } else if let Some(e) = e {
                    control(doc, *id, e, s, &rect, b, opacity, out);
                }
                if s.display == st::Display::ListItem && s.list_style != st::ListStyle::None {
                    out.push(Item::Marker {
                        rect: rect.inset(b.border).inset(b.padding),
                        kind: s.list_style,
                        ordinal: b.ordinal,
                        font: fade_font(s, opacity),
                        line: s.line_height.px(s.font_size),
                    });
                }
            }
            if b.children.is_empty() {
                return;
            }
            let inner = Walk {
                visible,
                ..inside(doc, styles, layout, i, w)
            };
            let clip = inner.clip.filter(|_| clips(doc, *id, s).0);
            out.extend(clip.map(Item::Clip));
            for &c in &b.children {
                paint(doc, styles, layout, c, inner, out);
            }
            out.extend(clip.map(|_| Item::Unclip));
        }
    }
}

/// The walk come to `b`: at its own place on the page, or where it is kept
/// as what is around it scrolls, moved as its `transform` says when it is
/// only moved.
fn entered(doc: &Document, styles: &NodeMap<Style>, b: &Placed, w: Walk) -> Walk {
    let w = kept(doc, styles, b, w);
    let Content::Element(id) = &b.content else {
        return w;
    };
    let moved = styles.get(id).filter(|s| layered(s, b).is_none());
    let by = moved.and_then(|s| transformed(s, b));
    match by.and_then(|matrix| matrix.only_moves()) {
        Some((x, y)) => w.moved(x, y),
        None => w,
    }
}

/// The walk come to `b`, whatever its `transform`.
fn kept(doc: &Document, styles: &NodeMap<Style>, b: &Placed, w: Walk) -> Walk {
    stuck(styles, b, pinned(doc, styles, &b.content, w))
}

/// The walk come to `b`, and gone on in its layer, if it is one.
fn come_to(doc: &Document, styles: &NodeMap<Style>, b: &Placed, w: Walk) -> Walk {
    let w = entered(doc, styles, b, w);
    let Content::Element(id) = &b.content else {
        return w;
    };
    match styles.get(id).and_then(|s| layered(s, b)) {
        Some(matrix) => w.in_layer(&w.place(b.rect), &matrix),
        None => w,
    }
}

/// The walk gone on from the box `i` to what is in it: clipped to it, and
/// scrolled, as its `overflow` says.
fn inside(doc: &Document, styles: &NodeMap<Style>, layout: &Layout, i: usize, w: Walk) -> Walk {
    let b = &layout.boxes[i];
    let Content::Element(id) = &b.content else {
        return w;
    };
    let Some(s) = styles.get(id) else { return w };
    let (clip, scroll) = clips(doc, *id, s);
    let mut inner = w;
    let mut within = b.content_rect();
    if clip {
        let area = w.place(b.padding_rect());
        inner.clip = Some(w.clip.map_or(area, |c| c.intersect(&area)));
        inner.port = Some(w.place(within));
        // All there is to scroll to is within it.
        let [over, right, under, left] = b.padding;
        within.w = within.w.max(b.extent.0 - left - right);
        within.h = within.h.max(b.extent.1 - over - under);
    }
    if scroll {
        let (sx, sy) = doc.scroll.get(id).copied().unwrap_or((0.0, 0.0));
        let (mx, my) = max_scroll(layout, styles, *id);
        inner.dx -= sx.clamp(0.0, mx);
        inner.dy -= sy.clamp(0.0, my);
    }
    inner.within = inner.place(within);
    inner
}

/// A sticky element moved from its place as far as its `top` (or another
/// side's) asks for to be in sight of what scrolls it, and no further than
/// the end of the box it is in: pushed out with it.
fn stuck(styles: &NodeMap<Style>, b: &Placed, w: Walk) -> Walk {
    let (Content::Element(id), Some(port)) = (&b.content, w.port) else {
        return w;
    };
    let Some(s) = styles.get(id) else { return w };
    if s.position != st::Position::Sticky {
        return w;
    }
    let is = w.place(b.rect);
    // A share of a margin is of the width around, whichever side it is.
    let margin = s.margin.map(|l| l.resolve(w.within.w).unwrap_or(0.0));
    let [top, right, bottom, left] = s.inset;
    let across = Along {
        is: (is.x, is.x + is.w),
        port: (port.x, port.x + port.w),
        within: (w.within.x + margin[3], w.within.x + w.within.w - margin[1]),
    };
    let down = Along {
        is: (is.y, is.y + is.h),
        port: (port.y, port.y + port.h),
        within: (w.within.y + margin[0], w.within.y + w.within.h - margin[2]),
    };
    Walk {
        dx: w.dx + across.kept(left.resolve(port.w), right.resolve(port.w)),
        dy: w.dy + down.kept(top.resolve(port.h), bottom.resolve(port.h)),
        ..w
    }
}

/// Where a sticky element is along one way, from its start to its end; what
/// it is kept in sight of, and what it stays in.
struct Along {
    is: (f32, f32),
    port: (f32, f32),
    within: (f32, f32),
}

impl Along {
    /// How far it is moved to be `start` from the start of what it is kept
    /// in sight of, or `end` from its end: the start's, when both ask.
    fn kept(&self, start: Option<f32>, end: Option<f32>) -> f32 {
        let on = start.map_or(0.0, |start| self.port.0 + start - self.is.0);
        if on > 0.0 {
            return on.min(self.within.1 - self.is.1).max(0.0);
        }
        let back = end.map_or(0.0, |end| self.is.1 - (self.port.1 - end));
        -back.min(self.is.0 - self.within.0).max(0.0)
    }
}

/// An element's border box, or a text node's paragraph, where it is drawn:
/// moved by all that scrolls it, or kept as those scroll; the box around it
/// when it is turned.
pub fn seen_at(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    id: NodeId,
) -> Option<Rect> {
    let &i = layout
        .by_node
        .get(&id)
        .or_else(|| layout.by_text.get(&id))?;
    let b = &layout.boxes[i];
    let w = come_to(doc, styles, b, walk_to(doc, styles, layout, id));
    Some(w.onto.around(&w.place(b.rect)))
}

/// The walk gone in all that `id` is in.
fn walk_to(doc: &Document, styles: &NodeMap<Style>, layout: &Layout, id: NodeId) -> Walk {
    let mut around: Vec<usize> = Vec::new();
    let mut at = doc.parent(id);
    while let Some(parent) = at {
        around.extend(layout.by_node.get(&parent));
        at = doc.parent(parent);
    }
    around.iter().rev().fold(Walk::PAGE, |w, &i| {
        let w = come_to(doc, styles, &layout.boxes[i], w);
        inside(doc, styles, layout, i, w)
    })
}

/// Whether any of `id` is seen on a page as large as `page` (however large,
/// if it does not say), where it is laid out, where it is drawn, and on the
/// way between those and where one of `moves` takes it.
pub(crate) fn in_sight(
    doc: &Document,
    (styles, layout): (&NodeMap<Style>, &Layout),
    (id, moves): (NodeId, &[Transform]),
    page: Option<(f32, f32)>,
) -> bool {
    let mut at = doc.parent(id);
    while let Some(parent) = at {
        if styles.get(&parent).is_none_or(|s| s.opacity <= 0.0) {
            return false;
        }
        at = doc.parent(parent);
    }
    let (Some(&i), Some(s)) = (layout.by_node.get(&id), styles.get(&id)) else {
        // In a line of text, or gone.
        let around = doc.parent(id).filter(|_| styles.contains_key(&id));
        return around.is_some_and(|around| in_sight(doc, (styles, layout), (around, &[]), page));
    };
    let b = &layout.boxes[i];
    let w = kept(doc, styles, b, walk_to(doc, styles, layout, id));
    let (rect, inner) = (w.place(b.rect), w.place(b.padding_rect()));
    let all = around(
        &rect,
        &Rect {
            w: inner.w.max(b.extent.0),
            h: inner.h.max(b.extent.1),
            ..inner
        },
    );
    if all.w <= 0.0 || all.h <= 0.0 {
        // What is in it may be drawn past it.
        return true;
    }
    let takes = moves.iter().chain([&s.transform]);
    let there = takes.map(|to| to.matrix(s.transform_origin, &rect).around(&all));
    let there = there.fold(all, |one, other| around(&one, &other));
    let there = w.clip.map_or(there, |clip| clip.intersect(&there));
    let mut seen = w.on_page(&there);
    if let Some((w, h)) = page {
        let page = Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        seen = seen.intersect(&page);
    }
    seen.w > 0.0 && seen.h > 0.0
}

/// The box around two.
fn around(one: &Rect, other: &Rect) -> Rect {
    let (x, y) = (one.x.min(other.x), one.y.min(other.y));
    Rect {
        x,
        y,
        w: (one.x + one.w).max(other.x + other.w) - x,
        h: (one.y + one.h).max(other.y + other.h) - y,
    }
}

/// A fixed element at its place in the viewport, whatever the page
/// around it has scrolled, when the page scrolls within its viewport.
fn pinned(doc: &Document, styles: &NodeMap<Style>, content: &Content, w: Walk) -> Walk {
    let fixed = match content {
        Content::Element(id) => styles
            .get(id)
            .is_some_and(|s| s.position == st::Position::Fixed),
        _ => false,
    };
    if fixed && doc.scrolls_root() {
        Walk {
            dx: w.fixed.0,
            dy: w.fixed.1,
            ..w
        }
    } else {
        w
    }
}

/// The walk moved sideways at the element a finger is moving
/// (`Document::shift`).
fn shifted(doc: &Document, content: &Content, w: Walk) -> Walk {
    match (content, doc.shift) {
        (Content::Element(id), Some((moving, by))) if *id == moving => Walk { dx: w.dx + by, ..w },
        _ => w,
    }
}

/// An element's shadow, background and border.
fn decorate(s: &Style, rect: &Rect, border: [f32; 4], opacity: f32, out: &mut Vec<Item>) {
    let radius = radii(s, rect);
    if let Some(sh) = s.shadow.filter(|sh| !sh.inset) {
        let color = sh.color.unwrap_or(s.color).faded(opacity);
        if !color.is_transparent() {
            out.push(Item::Shadow {
                rect: *rect,
                radius,
                shadow: Shadow {
                    color: Some(color),
                    ..sh
                },
            });
        }
    }
    if !s.background.is_transparent() {
        out.push(Item::Fill {
            rect: *rect,
            radius,
            color: s.background.faded(opacity),
        });
    }
    if let Some(g) = &s.gradient {
        out.push(Item::Gradient {
            rect: *rect,
            radius,
            gradient: Gradient {
                angle: g.angle,
                stops: clear_as_beside(&g.stops)
                    .into_iter()
                    .map(|(c, at)| (c.faded(opacity), at))
                    .collect(),
            },
        });
    }
    if border.iter().any(|w| *w > 0.0) {
        let colors = s.border_color.map(|c| c.unwrap_or(s.color).faded(opacity));
        out.push(Item::Border {
            rect: *rect,
            radius,
            widths: border,
            colors,
            style: s.border_style[0],
        });
    }
}

/// A gradient's stops with each clear one in the colour of the stop beside
/// it, as clear: a colour fades to `transparent` as itself, not through
/// black, whose clearness that is. One between two colours is one of each.
fn clear_as_beside(stops: &[(Color, Option<f32>)]) -> Vec<(Color, Option<f32>)> {
    let clear = |beside: Option<&(Color, Option<f32>)>| {
        let [r, g, b, _] = beside?.0 .0;
        Some(Color([r, g, b, 0]))
    };
    let mut out = Vec::new();
    for (i, &(color, at)) in stops.iter().enumerate() {
        if !color.is_transparent() {
            out.push((color, at));
            continue;
        }
        let before = i.checked_sub(1).and_then(|before| clear(stops.get(before)));
        let after = clear(stops.get(i + 1));
        // Two of them stand in one place only where it is said.
        let both = at.is_some() || before.is_none();
        out.extend(before.map(|color| (color, at)));
        out.extend(after.filter(|_| both).map(|color| (color, at)));
    }
    out
}

/// What a control draws inside its box, beyond its CSS.
#[allow(clippy::too_many_arguments)]
fn control(
    doc: &Document,
    id: NodeId,
    e: &super::Element,
    s: &Style,
    rect: &Rect,
    b: &super::layout::Placed,
    opacity: f32,
    out: &mut Vec<Item>,
) {
    let content = rect.inset(b.border).inset(b.padding);
    match e.tag.as_str() {
        "input" if e.is_toggle() => out.push(Item::Check {
            rect: rect.inset(b.border),
            checked: e.checked,
            radio: e.is_radio(),
            switch: e.attr("switch").is_some(),
            mark: check_mark(e.attr("switch").is_some(), s).faded(opacity),
        }),
        "input" if e.input_type() == "range" => {
            let num = |k: &str, d: f32| {
                e.attr(k)
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    .unwrap_or(d)
            };
            let (min, max) = (num("min", 0.0), num("max", 100.0));
            let value = e.value.trim().parse::<f32>().unwrap_or((min + max) / 2.0);
            let fraction = if max > min {
                ((value - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            out.push(Item::Range {
                rect: content,
                node: id,
                fraction,
                min,
                max,
                step: num("step", 1.0).max(0.0),
                accent: accent(s).faded(opacity),
                track: s.color.faded(0.25 * opacity),
                disabled: doc.disabled(id),
            });
        }
        "input" | "textarea" => out.push(Item::Field {
            rect: content,
            node: id,
            value: e.value.clone(),
            placeholder: e.attr("placeholder").unwrap_or("").to_string(),
            font: fade_font(s, opacity),
            multiline: e.tag == "textarea",
            password: e.input_type() == "password",
            disabled: doc.disabled(id),
            readonly: e.attr("readonly").is_some(),
            max_chars: e.attr("maxlength").and_then(|m| m.trim().parse().ok()),
            caret: s.caret_color.unwrap_or(s.color).faded(opacity),
            hint: token(s, "--bek-hint")
                .unwrap_or(s.color.faded(0.5))
                .faded(opacity),
        }),
        "select" => out.push(Item::Select {
            rect: content,
            node: id,
            options: doc
                .options(id)
                .into_iter()
                .map(|(_, label)| label)
                .collect(),
            selected: doc.selected(id),
            font: fade_font(s, opacity),
            disabled: doc.disabled(id),
        }),
        "progress" => {
            let num = |k: &str| e.attr(k).and_then(|v| v.trim().parse::<f32>().ok());
            let max = num("max").filter(|m| *m > 0.0).unwrap_or(1.0);
            let fraction = num("value").map_or(0.0, |v| (v / max).clamp(0.0, 1.0));
            out.push(Item::Progress {
                rect: rect.inset(b.border),
                radius: radii(s, rect),
                fraction,
                color: s.color.faded(opacity),
            });
        }
        "img" => {
            if let Some(handle) = e.attr("src").and_then(|v| v.trim().parse::<u32>().ok()) {
                out.push(Item::Image {
                    rect: content,
                    handle,
                    opacity,
                    fit: s.object_fit,
                    radius: radii(s, rect),
                });
            }
        }
        _ => {}
    }
}

/// The host's accent, as the element's variables have it.
fn accent(s: &Style) -> Color {
    token(s, "--bek-accent").unwrap_or(s.color)
}

/// A colour the element's variables have.
fn token(s: &Style, name: &str) -> Option<Color> {
    s.vars.get(name).and_then(|v| values::color(v, s.color))
}

/// Black or white, whichever reads on `c`.
/// What a checkbox's tick or a radio's dot is drawn in, seen on the box; a
/// switch's knob is in its `color`.
fn check_mark(switch: bool, s: &Style) -> Color {
    if switch {
        s.color
    } else if s.background.is_transparent() {
        contrast(s.color)
    } else {
        contrast(s.background)
    }
}

fn contrast(c: Color) -> Color {
    let [r, g, b, _] = c.0;
    let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    if luma > 150.0 {
        Color::rgb(0x202124)
    } else {
        Color::rgb(0xffffff)
    }
}

fn fade_font(s: &Style, opacity: f32) -> Font {
    Font {
        size: s.font_size,
        fixed: s.text_size_adjust == st::TextSizeAdjust::None,
        weight: s.font_weight,
        italic: s.italic,
        mono: s.monospace,
        icons: s.icons,
        color: s.color.faded(opacity),
        decoration: s.text_decoration,
        letter_spacing: s.letter_spacing,
        line: s.line_height.px(s.font_size),
        background: Color::TRANSPARENT,
    }
}

/// A paragraph in its runs' colours and decorations as styled now: the
/// layout may be from before a `:hover` that changed only them.
fn recoloured(doc: &Document, styles: &NodeMap<Style>, p: &Paragraph) -> Paragraph {
    let mut p = p.clone();
    for r in &mut p.runs {
        let element = match doc.nodes.get(&r.node).map(|n| &n.kind) {
            Some(Kind::Text(_)) => doc.parent(r.node),
            _ => Some(r.node),
        };
        if let Some(s) = element.and_then(|e| styles.get(&e)) {
            r.font.color = s.color;
            // A line under text, or through it, is not drawn on past it.
            r.font.decoration = if r.is_room() { 0 } else { s.text_decoration };
        }
        r.font.background = inline_background(doc, styles, element);
    }
    p.boxes.retain_mut(|b| dressed(doc, styles, b));
    p
}

/// An inline element's box given its looks as they are now. Whether there is
/// anything of it to paint.
fn dressed(doc: &Document, styles: &NodeMap<Style>, b: &mut InlineBox) -> bool {
    let Some(s) = styles.get(&b.node) else {
        return false;
    };
    if s.background.is_transparent() || !flows_inline(doc, styles, b.node, s) {
        return false;
    }
    // A share is of the box, whose lines are not known here: about as high
    // as its letters are.
    let px = |l: Length| l.resolve(s.font_size).unwrap_or(0.0).max(0.0);
    b.background = s.background;
    b.radius = s.radius.map(px);
    let around = |side: usize| s.padding[side].resolve(0.0).unwrap_or(0.0).max(0.0);
    (b.over, b.under) = (around(0), around(2));
    true
}

/// The background behind a run: the nearest inline element around it that
/// has one. A block's background is its box's, painted as such.
fn inline_background(doc: &Document, styles: &NodeMap<Style>, mut at: Option<NodeId>) -> Color {
    while let Some(id) = at {
        let Some(s) = styles.get(&id) else { break };
        if !flows_inline(doc, styles, id, s) {
            break;
        }
        if !s.background.is_transparent() {
            return s.background;
        }
        at = doc.parent(id);
    }
    Color::TRANSPARENT
}

/// Whether `id` flows as text in a line. An inline element that floats, is
/// positioned out of flow, or is an item of a flex or grid container is a
/// box of its own instead (CSS blockifies it), with its background on the box.
fn flows_inline(doc: &Document, styles: &NodeMap<Style>, id: NodeId, s: &Style) -> bool {
    if !s.is_inline()
        || s.float != st::Float::None
        || matches!(s.position, st::Position::Absolute | st::Position::Fixed)
    {
        return false;
    }
    let mut at = doc.parent(id);
    while let Some(p) = at {
        match styles.get(&p).map(|ps| ps.display) {
            Some(st::Display::Contents) => at = doc.parent(p),
            Some(
                st::Display::Flex
                | st::Display::InlineFlex
                | st::Display::Grid
                | st::Display::InlineGrid,
            ) => return false,
            _ => return true,
        }
    }
    true
}

fn faded(p: &Paragraph, opacity: f32) -> Paragraph {
    if opacity >= 1.0 {
        return p.clone();
    }
    let mut p = p.clone();
    for r in &mut p.runs {
        r.font.color = r.font.color.faded(opacity);
        r.font.background = r.font.background.faded(opacity);
    }
    for b in &mut p.boxes {
        b.background = b.background.faded(opacity);
    }
    p
}

/// The element under `(x, y)` on the page — the topmost, as drawn — or
/// `None` over nothing that takes a pointer.
pub fn hit(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    fonts: &dyn Fonts,
    x: f32,
    y: f32,
) -> Option<NodeId> {
    if layout.boxes.is_empty() {
        return None;
    }
    hit_box(doc, styles, layout, fonts, 0, Walk::PAGE, x, y)
}

#[allow(clippy::too_many_arguments)]
fn hit_box(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    fonts: &dyn Fonts,
    i: usize,
    w: Walk,
    x: f32,
    y: f32,
) -> Option<NodeId> {
    if w.clip.is_some_and(|c| !c.contains(x, y)) {
        return None;
    }
    let b = &layout.boxes[i];
    let mut w = entered(doc, styles, b, w);
    let (mut x, mut y) = (x, y);
    let style = match &b.content {
        Content::Element(id) => styles.get(id),
        _ => None,
    };
    if let Some(matrix) = style.and_then(|s| layered(s, b)) {
        // Where in it, as it is laid out, that is.
        let rect = w.place(b.rect);
        (x, y) = matrix.inverse()?.apply(x - rect.x, y - rect.y);
        w = w.in_layer(&rect, &matrix);
    }
    let rect = w.place(b.rect);
    match &b.content {
        Content::Line => b
            .children
            .iter()
            .rev()
            .find_map(|&c| hit_box(doc, styles, layout, fonts, c, w, x, y)),
        Content::Text(p) => {
            if !w.visible || !rect.contains(x, y) {
                return None;
            }
            let area = rect.inset(b.padding);
            let run = fonts.run_at(p, area.w, x - area.x, y - area.y)?;
            let node = p.runs[run].node;
            // A run is a text node's; what answers is the element around it.
            match doc.nodes.get(&node).map(|n| &n.kind) {
                Some(Kind::Text(_)) => doc.parent(node),
                _ => Some(node),
            }
        }
        Content::Element(id) => {
            let s = styles.get(id)?;
            if s.opacity * w.opacity <= 0.0 {
                return None;
            }
            let inner = Walk {
                visible: s.visibility == st::Visibility::Visible,
                ..inside(doc, styles, layout, i, w)
            };
            if let Some(h) = b
                .children
                .iter()
                .rev()
                .find_map(|&c| hit_box(doc, styles, layout, fonts, c, inner, x, y))
            {
                return Some(h);
            }
            let takes = s.pointer_events == st::PointerEvents::Auto
                && s.visibility == st::Visibility::Visible;
            (takes && rect.contains(x, y)).then_some(*id)
        }
    }
}

/// The scroll containers that what is under `(x, y)` is in, innermost first,
/// as far out as what is fixed there: a list is not scrolled by a finger on
/// a sheet or a bar that lies over it. Over nothing that takes a pointer,
/// every one shown there.
pub fn scrollers_at(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    x: f32,
    y: f32,
) -> Vec<NodeId> {
    let areas = scroll_areas(doc, styles, layout).into_iter().rev();
    let there: Vec<NodeId> = areas
        .filter(|(_, shown)| shown.contains(x, y))
        .map(|(id, _)| id)
        .collect();
    // Which word it is does not matter here, so any fonts do.
    let Some(top) = hit(doc, styles, layout, &Approx, x, y).filter(|_| !there.is_empty()) else {
        return there;
    };
    let fixed = |id: NodeId| {
        let style = styles.get(&id);
        style.is_some_and(|s| s.position == st::Position::Fixed)
    };
    let mut around = Vec::new();
    let mut at = Some(top);
    while let Some(id) = at {
        if there.contains(&id) {
            around.push(id);
        }
        at = doc.parent(id).filter(|_| !fixed(id));
    }
    around
}

/// Every scroll container, with the part of its padding box that shows.
pub fn scroll_areas(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
) -> Vec<(NodeId, Rect)> {
    let mut out = Vec::new();
    if !layout.boxes.is_empty() {
        areas(doc, styles, layout, 0, Walk::PAGE, &mut out);
    }
    out
}

fn areas(
    doc: &Document,
    styles: &NodeMap<Style>,
    layout: &Layout,
    i: usize,
    w: Walk,
    out: &mut Vec<(NodeId, Rect)>,
) {
    let b = &layout.boxes[i];
    let inner = inside(doc, styles, layout, i, come_to(doc, styles, b, w));
    if let Content::Element(id) = &b.content {
        let scrolls = styles.get(id).is_some_and(|s| clips(doc, *id, s).1);
        let shown = inner.clip.filter(|_| scrolls);
        out.extend(shown.map(|shown| (*id, inner.on_page(&shown))));
    }
    for &c in &b.children {
        areas(doc, styles, layout, c, inner, out);
    }
}
