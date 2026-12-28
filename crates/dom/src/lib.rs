//! The native element tree (ADR-4): what `interface dom` builds and edits.
//!
//! The guest creates elements and text, nests them and sets their attributes;
//! the host keeps the tree between frames, so only the edits cross the
//! boundary. Nothing here knows about a renderer: styling, layout and the
//! display list are computed from this tree, and a renderer — the host's
//! `gui.rs`, Bek OS's `page` — paints what they produce.
//!
//! The tree outlives every frame, so it is bounded as a whole rather than per
//! frame: `MAX_NODES`, `MAX_BYTES`, `MAX_DEPTH`. Going past one is a `Limit`,
//! which `host.rs` turns into a trap with a sentence, like overspending a
//! frame. Anything else a guest gets wrong — a number that is not a node, a
//! node put inside itself — is ignored: a stale number is a bug in the guest,
//! not worth stopping it for.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::time::Duration;

pub mod a11y;
pub mod css;
pub mod layout;
pub mod markup;
pub mod motion;
pub mod paint;
pub mod select;
pub mod style;
pub mod svg;
pub mod timing;
pub mod transform;
pub mod values;

use css::{Env, Selector, Sheet};
use motion::Motions;
pub use motion::{Clock, Turned};
use select::{Matcher, State};
use style::{Display, Style};
use transform::Transform;

pub type NodeId = u32;

/// A map keyed by node number. The host hands numbers out in order, so no
/// guest can pick them to collide: a multiply is hash enough, and far
/// cheaper than the default on every lookup styling and layout make.
pub type NodeMap<V> = HashMap<NodeId, V, BuildHasherDefault<NodeHasher>>;

#[derive(Default)]
pub struct NodeHasher(u64);

impl Hasher for NodeHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ b as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.0 = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// The page: a `body` the host makes, always there, never removed.
pub const ROOT: NodeId = 1;

/// The most nodes one document may hold: 65 536, as many as a frame's widgets.
pub const MAX_NODES: usize = 1 << 16;

/// The most text, attributes and styles one document may hold: 32 MiB. Each
/// node also counts `NODE_COST` for itself, so a million empty ones are not
/// free.
pub const MAX_BYTES: usize = 32 << 20;

/// How deep the tree may go: 256 levels. Styling and layout walk it
/// recursively, and a guest is not trusted with the depth of the host's stack.
pub const MAX_DEPTH: usize = 256;

/// The most events waiting for the guest: past it the oldest are dropped. A
/// guest that never reads them should not grow the host.
pub const MAX_EVENTS: usize = 1024;

/// What a node costs against `MAX_BYTES` before its strings.
const NODE_COST: usize = 64;

/// Which of the document's limits a guest went past.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Limit {
    Nodes,
    Bytes,
    Depth,
}

impl Limit {
    /// What went wrong, for a person: `host::explain` puts it after "it".
    pub fn sentence(self) -> String {
        match self {
            Limit::Nodes => format!("built a page of more than {MAX_NODES} nodes"),
            Limit::Bytes => format!(
                "built a page holding more than {} MiB of text, attributes and styles",
                MAX_BYTES >> 20
            ),
            Limit::Depth => format!("nested its page more than {MAX_DEPTH} levels deep"),
        }
    }
}

/// Something the user did, waiting for the guest's `events()`.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: String,
    pub target: NodeId,
    pub current: NodeId,
    pub value: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Element(Element),
    Text(String),
}

#[derive(Clone, Debug, Default)]
pub struct Element {
    /// Lowercase. One the host has no meaning for is kept as written — a
    /// selector may still name it — and behaves as a `div`.
    pub tag: String,
    /// In the order first set; names lowercase.
    pub attrs: Vec<(String, String)>,
    /// From the `class` attribute, kept split for selector matching.
    pub classes: Vec<String>,
    /// Inline style, one property at a time, in the order set. The `style`
    /// attribute replaces all of it.
    pub style: Vec<(String, String)>,
    /// `style`, read as CSS once when it changes rather than at every styling.
    pub inline: Arc<Vec<css::Declaration>>,
    /// The event kinds asked for on this node.
    pub listeners: Vec<String>,
    /// A control's value as the user has left it: a field's text.
    pub value: String,
    /// A checkbox's or radio's state as the user has left it.
    pub checked: bool,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub kind: Kind,
}

impl Node {
    pub fn element(&self) -> Option<&Element> {
        match &self.kind {
            Kind::Element(e) => Some(e),
            Kind::Text(_) => None,
        }
    }

    fn element_mut(&mut self) -> Option<&mut Element> {
        match &mut self.kind {
            Kind::Element(e) => Some(e),
            Kind::Text(_) => None,
        }
    }

    /// What this node counts against `MAX_BYTES`.
    fn cost(&self) -> usize {
        NODE_COST
            + match &self.kind {
                Kind::Text(t) => t.len(),
                Kind::Element(e) => {
                    e.tag.len()
                        + e.value.len()
                        + pairs(&e.attrs)
                        + pairs(&e.style)
                        + e.listeners.iter().map(String::len).sum::<usize>()
                }
            }
    }
}

fn element_of(kind: &mut Kind) -> Option<&mut Element> {
    match kind {
        Kind::Element(e) => Some(e),
        Kind::Text(_) => None,
    }
}

fn pairs(p: &[(String, String)]) -> usize {
    p.iter().map(|(k, v)| k.len() + v.len()).sum()
}

/// An element that a finger turns away to the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub element: NodeId,
    /// How far the finger has gone with it, in the page's pixels.
    pub moved: f32,
    /// The finger lifted: whether it goes on away, or back.
    pub lifted: Option<bool>,
}

/// The tree, its events, and what the user is doing to it.
pub struct Document {
    nodes: NodeMap<Node>,
    /// The elements that have each `id`, in the tree or out of it: an app
    /// finds its elements by them, hundreds as it starts.
    ids: HashMap<String, Vec<NodeId>>,
    next_id: NodeId,
    bytes: usize,
    events: VecDeque<Event>,
    /// The control that has the keyboard.
    pub focused: Option<NodeId>,
    /// Where a link the user followed points: the shell takes it after the
    /// next frame, as it takes an `open-app`.
    pending_open: Option<String>,
    /// Bumped by every change that could change how the page looks, so a
    /// renderer knows when what it computed is stale.
    generation: u64,
    /// Bumped by those a selector may see: all but another text in place of
    /// a text.
    matching: u64,
    /// Bumped by those of them that may style something shown otherwise.
    styling: u64,
    /// Bumped only by changes of something shown that can lay the page out
    /// differently whatever the styles say: the tree's shape, its text,
    /// attributes that size a box. A class, a `hidden`, a field's value lay
    /// out again only if the styles they make do.
    structure: u64,
    /// The app's stylesheets, by number, in the order added — read when
    /// added, with what each cost against `MAX_BYTES`.
    sheets: Vec<(u32, usize, Arc<Sheet>)>,
    next_sheet: u32,
    /// Their rules and the user agent's, filed by what they can match; made
    /// at the first styling after a sheet is added or taken away.
    rules: OnceCell<style::Index>,
    /// The element under the pointer, for `:hover`.
    pub hovered: Option<NodeId>,
    /// The element being pressed, for `:active`.
    pub pressed: Option<NodeId>,
    /// The last styling, and what it was computed for.
    styled: Option<Styled>,
    /// The last layout, and what it was computed for.
    laid_out: Option<LaidOut>,
    /// Whether a styling since the last layout changed anything that lays
    /// out differently. One that only repaints — `:hover` turning a card
    /// blue — leaves the layout standing.
    layout_dirty: bool,
    /// How far each scroll container has been scrolled, x and y. Clamped
    /// to what its content allows when drawn; drawing alone depends on it.
    pub scroll: NodeMap<(f32, f32)>,
    /// The element a finger is moving sideways (a row being swiped), and
    /// how far: drawn moved by that, with all in it; its box, and what a
    /// tap finds, stay where they were.
    pub shift: Option<(NodeId, f32)>,
    /// The element a finger turns away to the right (a page turned back to
    /// the one under it), for who gives the page its clock: what takes it
    /// there is an animation of its own, as far on as the finger is.
    pub turn: Option<Turn>,
    /// What each element was last told of itself ([`Document::tell`]), by
    /// the kind of event.
    told: NodeMap<Vec<(&'static str, bool)>>,
    /// Whether the page scrolls within its viewport, as a browser's does:
    /// its root as tall as the viewport, what its content holds beyond
    /// that scrolled to. Off, the root is as tall as its content, for a
    /// host that scrolls the whole page itself.
    scroll_root: bool,
    /// What was found by the selectors looked for since the last change.
    asked: RefCell<Asked>,
    /// What moves by itself.
    motions: Motions,
}

/// The most selectors whose elements are kept between changes.
const MOST_ASKED: usize = 32;

/// What `query_all` found in the tree as it is, by scope and selector: a
/// host that draws a page looks for the same few in it at every frame, and
/// a frame scrolled changes nothing of the tree.
#[derive(Default)]
struct Asked {
    matching: u64,
    found: HashMap<(NodeId, String), Found>,
}

/// What a selector found; and, when it asks for that, with the user doing
/// what: most do not, and a finger put down makes nothing of theirs stale.
struct Found {
    state: Option<State>,
    elements: Vec<NodeId>,
}

/// What a change may make stale of what is computed of a page.
#[derive(Clone, Copy, PartialEq)]
enum Stale {
    /// The styles, and the layout if they lay out otherwise.
    Style,
    /// Both.
    Shape,
    /// The layout alone: a text is another.
    Text,
}

struct LaidOut {
    structure: u64,
    env: Env,
    layout: layout::Layout,
}

/// The computed styles of what can show, and the document, page and pointer it
/// was computed for — any of which changing makes it stale.
struct Styled {
    styling: u64,
    env: Env,
    state: State,
    styles: NodeMap<Style>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        let mut doc = Document {
            nodes: NodeMap::default(),
            ids: HashMap::new(),
            next_id: ROOT,
            bytes: 0,
            events: VecDeque::new(),
            focused: None,
            pending_open: None,
            generation: 0,
            matching: 0,
            styling: 0,
            structure: 0,
            sheets: Vec::new(),
            next_sheet: 1,
            rules: OnceCell::new(),
            hovered: None,
            pressed: None,
            styled: None,
            laid_out: None,
            layout_dirty: true,
            scroll: NodeMap::default(),
            shift: None,
            turn: None,
            told: NodeMap::default(),
            scroll_root: false,
            asked: RefCell::default(),
            motions: Motions::default(),
        };
        let root = doc
            .create_element("body")
            .expect("an empty document has room for its root");
        debug_assert_eq!(root, ROOT);
        doc
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the page has anything to show.
    pub fn is_empty(&self) -> bool {
        self.nodes.get(&ROOT).is_none_or(|r| r.children.is_empty())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Something changed of the element `id`, or of its children: what of it
    /// may be stale. Nothing is that is computed, when `id` is in what is not
    /// shown: a page of many, all but one hidden, has the ones not looked at
    /// kept up to date for nothing.
    fn changed(&mut self, id: NodeId, stale: Stale) {
        self.generation += 1;
        self.matching += u64::from(stale != Stale::Text);
        if !self.is_out_of_sight(id) {
            self.styling += u64::from(stale != Stale::Text);
            self.structure += u64::from(stale != Stale::Style);
        }
    }

    /// Whether the element `id` is out of the tree, or in something of
    /// `display: none` as the page was styled last: nothing about it, or
    /// about its children, is seen in what is shown. Shown since, it is
    /// styled for the first time, and the page laid out for that.
    fn is_out_of_sight(&self, id: NodeId) -> bool {
        let Some(styled) = &self.styled else {
            return false;
        };
        // What the pointer or the focus is in is told by that, shown itself
        // or not (`:active`, `:focus-within`).
        let State {
            hovered,
            pressed,
            focused,
        } = self.state();
        let mut touched = [hovered, pressed, focused].into_iter().flatten();
        if touched.any(|element| !styled.styles.contains_key(&element)) {
            return false;
        }
        let mut at = id;
        while !styled.styles.contains_key(&at) {
            match self.nodes.get(&at).and_then(|n| n.parent) {
                Some(parent) => at = parent,
                None => return at != ROOT,
            }
        }
        // A `select` shows what its options say, which have no box.
        let options = |e: &Element| matches!(&*e.tag, "option" | "optgroup");
        at != id
            && styled.styles[&at].display == Display::None
            && !self.nodes[&at].element().is_some_and(options)
    }

    /// The page made to scroll within its viewport, or not
    /// ([`Document::scrolls_root`]); laid out again when it changes.
    pub fn set_scroll_root(&mut self, on: bool) {
        if self.scroll_root != on {
            self.scroll_root = on;
            self.changed(ROOT, Stale::Shape);
        }
    }

    /// Whether the page scrolls within its viewport.
    pub fn scrolls_root(&self) -> bool {
        self.scroll_root
    }

    /// Attribute `name` of `id` changed: styling sees every attribute, through
    /// selectors; layout only those that size a box beyond what styles say.
    fn mark(&mut self, id: NodeId, name: &str) {
        let styles_only = matches!(
            name,
            "class"
                | "id"
                | "style"
                | "hidden"
                | "checked"
                | "disabled"
                | "value"
                | "placeholder"
                | "href"
                | "alt"
                | "title"
                | "lang"
                | "name"
                | "for"
                | "readonly"
                | "maxlength"
                | "min"
                | "max"
                | "step"
                | "selected"
        ) || name.starts_with("data-")
            || name.starts_with("aria-");
        let stale = if matches!(name, "value" | "placeholder") {
            self.stale_of_value(id)
        } else if styles_only {
            Stale::Style
        } else {
            Stale::Shape
        };
        self.changed(id, stale);
    }

    /// Charge `add` bytes against the document, refunding `sub`, or say
    /// which limit that would pass. Called before the change it pays for.
    fn charge(&mut self, add: usize, sub: usize) -> Result<(), Limit> {
        let after = (self.bytes + add).saturating_sub(sub);
        if after > MAX_BYTES {
            return Err(Limit::Bytes);
        }
        self.bytes = after;
        Ok(())
    }

    /// Change one node, paying for whatever it grows by — or, if that would
    /// pass `MAX_BYTES`, leaving it as it was.
    fn edit<R>(&mut self, id: NodeId, f: impl FnOnce(&mut Kind) -> R) -> Result<Option<R>, Limit> {
        let Some(node) = self.nodes.get_mut(&id) else {
            return Ok(None);
        };
        let before = node.cost();
        let saved = node.kind.clone();
        let out = f(&mut node.kind);
        let after = node.cost();
        if let Err(limit) = self.charge(after, before) {
            self.nodes.get_mut(&id).expect("just edited").kind = saved;
            return Err(limit);
        }
        Ok(Some(out))
    }

    fn insert(&mut self, kind: Kind) -> Result<NodeId, Limit> {
        if self.nodes.len() >= MAX_NODES {
            return Err(Limit::Nodes);
        }
        let node = Node {
            parent: None,
            children: Vec::new(),
            kind,
        };
        self.charge(node.cost(), 0)?;
        let id = self.next_id;
        // Four billion nodes made in one run: the numbers are spent, and a
        // reused one would point the guest's old handle at someone else.
        self.next_id = self.next_id.checked_add(1).ok_or(Limit::Nodes)?;
        self.nodes.insert(id, node);
        Ok(id)
    }

    pub fn create_element(&mut self, tag: &str) -> Result<NodeId, Limit> {
        self.insert(Kind::Element(Element {
            tag: tag.trim().to_ascii_lowercase(),
            ..Element::default()
        }))
    }

    pub fn create_text(&mut self, text: &str) -> Result<NodeId, Limit> {
        self.insert(Kind::Text(text.to_string()))
    }

    /// How many levels down from its tree's top `id` is: 0 for a top.
    fn depth(&self, mut id: NodeId) -> usize {
        let mut d = 0;
        while let Some(p) = self.nodes.get(&id).and_then(|n| n.parent) {
            d += 1;
            id = p;
        }
        d
    }

    /// How many levels `id` and what is under it span: 1 for a leaf.
    fn height(&self, id: NodeId) -> usize {
        let mut deepest = 0;
        let mut stack = vec![(id, 1usize)];
        while let Some((n, h)) = stack.pop() {
            deepest = deepest.max(h);
            if let Some(node) = self.nodes.get(&n) {
                stack.extend(node.children.iter().map(|&c| (c, h + 1)));
            }
        }
        deepest
    }

    fn is_ancestor_or_self(&self, ancestor: NodeId, mut id: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.nodes.get(&id).and_then(|n| n.parent) {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Take `id` from under its parent, if it has one.
    fn detach(&mut self, id: NodeId) {
        let Some(parent) = self.nodes.get(&id).and_then(|n| n.parent) else {
            return;
        };
        if let Some(p) = self.nodes.get_mut(&parent) {
            p.children.retain(|&c| c != id);
        }
        if let Some(n) = self.nodes.get_mut(&id) {
            n.parent = None;
        }
        if self
            .focused
            .is_some_and(|f| self.is_ancestor_or_self(id, f))
        {
            self.focused = None;
        }
        self.changed(parent, Stale::Shape);
    }

    /// Put `child` under `parent`, before `before` if that is one of
    /// `parent`'s children, last otherwise. Ignored for numbers that are not
    /// nodes, a parent that is text, the root, and a node put inside itself.
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        before: Option<NodeId>,
    ) -> Result<(), Limit> {
        let parent_ok = self
            .nodes
            .get(&parent)
            .is_some_and(|p| p.element().is_some());
        if !parent_ok
            || child == ROOT
            || !self.nodes.contains_key(&child)
            || self.is_ancestor_or_self(child, parent)
        {
            return Ok(());
        }
        if self.depth(parent) + self.height(child) >= MAX_DEPTH {
            return Err(Limit::Depth);
        }
        self.detach(child);
        let siblings = &mut self.nodes.get_mut(&parent).expect("checked above").children;
        let at = before
            .filter(|&b| b != child)
            .and_then(|b| siblings.iter().position(|&c| c == b))
            .unwrap_or(siblings.len());
        siblings.insert(at, child);
        self.nodes.get_mut(&child).expect("checked above").parent = Some(parent);
        self.changed(parent, Stale::Shape);
        Ok(())
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), Limit> {
        self.insert_before(parent, child, None)
    }

    /// Out of the tree, kept.
    pub fn remove(&mut self, id: NodeId) {
        if id != ROOT {
            self.detach(id);
        }
    }

    /// Out of the tree and forgotten, with everything under it.
    pub fn release(&mut self, id: NodeId) {
        if id == ROOT || !self.nodes.contains_key(&id) {
            return;
        }
        self.detach(id);
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if let Some(node) = self.nodes.remove(&n) {
                self.bytes = self.bytes.saturating_sub(node.cost());
                self.told.remove(&n);
                if let Some(was) = node.element().and_then(|e| e.attr("id")) {
                    self.forget_id(was, n);
                }
                stack.extend(node.children);
            }
        }
        self.events
            .retain(|e| self.nodes.contains_key(&e.target) && self.nodes.contains_key(&e.current));
    }

    /// Whether `id` is that text, or an element of nothing but it.
    fn says(&self, id: NodeId, text: &str) -> bool {
        let is = |node: &Node| matches!(&node.kind, Kind::Text(own) if own == text);
        self.nodes
            .get(&id)
            .is_some_and(|node| match &node.children[..] {
                [only] => self.nodes.get(only).is_some_and(is),
                [] => is(node) || (text.is_empty() && node.element().is_some()),
                _ => false,
            })
    }

    /// A text node's text; an element's children replaced by this text. One
    /// that says it already stays as it is.
    pub fn set_text(&mut self, id: NodeId, text: &str) -> Result<(), Limit> {
        if self.says(id, text) {
            return Ok(());
        }
        // What changes: a text, or an element's only one, for another; else
        // what is in an element.
        let is_text =
            |id: NodeId| matches!(self.nodes.get(&id).map(|n| &n.kind), Some(Kind::Text(_)));
        let only = match self.children(id)[..] {
            [only] if is_text(only) && !text.is_empty() => Some(only),
            _ => is_text(id).then_some(id),
        };
        if let Some(only) = only {
            let was = self.edit(only, |k| std::mem::replace(k, Kind::Text(text.to_string())))?;
            if let Some(parent) = self.nodes[&only].parent {
                let filled =
                    matches!(was, Some(Kind::Text(was)) if was.is_empty() != text.is_empty());
                let stale = if filled { Stale::Shape } else { Stale::Text };
                self.changed(parent, stale);
            }
        } else if self.nodes.contains_key(&id) {
            for c in self.children(id) {
                self.release(c);
            }
            if !text.is_empty() {
                let t = self.create_text(text)?;
                self.append_child(id, t)?;
            }
        }
        Ok(())
    }

    /// An element's children replaced by what `src` describes. Markup that
    /// cannot be read is the inner `Err`, and changes nothing; going past
    /// the document's limits while building it is the outer one.
    pub fn set_markup(&mut self, id: NodeId, src: &str) -> Result<Result<(), String>, Limit> {
        if !self.nodes.get(&id).is_some_and(|n| n.element().is_some()) {
            return Ok(Err(format!("#{id} is not an element")));
        }
        let parsed = match markup::parse(src) {
            Ok(p) => p,
            Err(why) => return Ok(Err(why)),
        };
        for c in self.children(id) {
            self.release(c);
        }
        // Built from a stack, children in order: a parent's are pushed
        // reversed, so the first is taken — and its own built — first.
        let mut work: Vec<(NodeId, markup::Markup)> =
            parsed.into_iter().rev().map(|m| (id, m)).collect();
        while let Some((parent, m)) = work.pop() {
            match m {
                markup::Markup::Text(t) => {
                    let n = self.create_text(&t)?;
                    self.append_child(parent, n)?;
                }
                markup::Markup::Element {
                    tag,
                    attrs,
                    children,
                } => {
                    let n = self.create_element(&tag)?;
                    for (k, v) in &attrs {
                        self.set_attribute(n, k, v)?;
                    }
                    self.append_child(parent, n)?;
                    work.extend(children.into_iter().rev().map(|c| (n, c)));
                }
            }
        }
        self.changed(id, Stale::Shape);
        Ok(Ok(()))
    }

    /// The element `id`, known by the `was` of its `id` attribute, is no more.
    fn forget_id(&mut self, was: &str, id: NodeId) {
        if let Some(known) = self.ids.get_mut(was) {
            known.retain(|&each| each != id);
            if known.is_empty() {
                self.ids.remove(was);
            }
        }
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) -> Result<(), Limit> {
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() || self.is_set(id, &name, value) {
            return Ok(());
        }
        let was = (name == "id").then(|| self.get_attribute(id, "id"));
        let radio_group = self.edit(id, |k| {
            let e = element_of(k)?;
            match e.attrs.iter_mut().find(|(k, _)| *k == name) {
                Some((_, v)) => *v = value.to_string(),
                None => e.attrs.push((name.clone(), value.to_string())),
            }
            match name.as_str() {
                "class" => e.classes = split_classes(value),
                "style" => {
                    e.style = parse_inline_style(value);
                    e.inline = Arc::new(css::inline(value));
                }
                "value" => e.value = value.to_string(),
                "checked" => {
                    e.checked = truthy(value);
                    if e.checked && e.is_radio() {
                        return e.attr("name").map(str::to_string);
                    }
                }
                _ => {}
            }
            None
        })?;
        if let Some(was) = was {
            if let Some(was) = was {
                self.forget_id(&was, id);
            }
            if self.nodes.get(&id).is_some_and(|n| n.element().is_some()) {
                self.ids.entry(value.to_string()).or_default().push(id);
            }
        }
        self.mark(id, &name);
        if let Some(Some(group)) = radio_group {
            self.uncheck_radios(&group, id);
        }
        Ok(())
    }

    /// Whether attribute `name` says `value` already, and what the user may
    /// have changed since it was set is as it says: setting it changes
    /// nothing then, and a guest that writes all its page shows at every
    /// update has the page styled and laid out only for what is new.
    fn is_set(&self, id: NodeId, name: &str, value: &str) -> bool {
        let e = self.nodes.get(&id).and_then(Node::element);
        e.is_some_and(|e| {
            e.attr(name) == Some(value)
                && match name {
                    "value" => e.value == value,
                    "checked" => e.checked == truthy(value),
                    _ => true,
                }
        })
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> Result<(), Limit> {
        let name = name.trim().to_ascii_lowercase();
        // One not there leaves nothing of it: but what the user typed or
        // ticked, which goes with it.
        let e = self.nodes.get(&id).and_then(Node::element);
        if e.is_none_or(|e| e.attr(&name).is_none() && !matches!(&*name, "value" | "checked")) {
            return Ok(());
        }
        let was = self.get_attribute(id, "id").filter(|_| name == "id");
        self.edit(id, |k| {
            if let Some(e) = element_of(k) {
                e.attrs.retain(|(k, _)| *k != name);
                match name.as_str() {
                    "class" => e.classes.clear(),
                    "style" => {
                        e.style.clear();
                        e.inline = Arc::default();
                    }
                    "value" => e.value.clear(),
                    "checked" => e.checked = false,
                    _ => {}
                }
            }
        })?;
        if let Some(was) = was {
            self.forget_id(&was, id);
        }
        self.mark(id, &name);
        Ok(())
    }

    pub fn get_attribute(&self, id: NodeId, name: &str) -> Option<String> {
        let name = name.trim().to_ascii_lowercase();
        self.nodes
            .get(&id)?
            .element()?
            .attr(&name)
            .map(str::to_string)
    }

    /// Kept in step with the `class` attribute, as on the web.
    pub fn toggle_class(&mut self, id: NodeId, name: &str, on: bool) -> Result<(), Limit> {
        let name = name.trim();
        let Some(e) = self.nodes.get(&id).and_then(Node::element) else {
            return Ok(());
        };
        if name.is_empty() || name.contains(char::is_whitespace) || e.has_class(name) == on {
            return Ok(());
        }
        let mut classes = e.classes.clone();
        if on {
            classes.push(name.to_string());
        } else {
            classes.retain(|c| c != name);
        }
        self.set_attribute(id, "class", &classes.join(" "))
    }

    /// One inline property; an empty value removes it.
    pub fn set_style(&mut self, id: NodeId, property: &str, value: &str) -> Result<(), Limit> {
        let property = property.trim().to_ascii_lowercase();
        let value = value.trim();
        if property.is_empty() {
            return Ok(());
        }
        self.edit(id, |k| {
            if let Some(e) = element_of(k) {
                e.style.retain(|(k, _)| *k != property);
                if !value.is_empty() {
                    e.style.push((property.clone(), value.to_string()));
                }
                let css = e
                    .style
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                e.inline = Arc::new(css::inline(&css));
                match e.attrs.iter_mut().find(|(k, _)| k == "style") {
                    Some((_, v)) => *v = css,
                    None => e.attrs.push(("style".into(), css)),
                }
            }
        })?;
        self.changed(id, Stale::Style);
        Ok(())
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(&id)?.parent
    }

    pub fn children(&self, id: NodeId) -> Vec<NodeId> {
        self.nodes
            .get(&id)
            .map(|n| n.children.clone())
            .unwrap_or_default()
    }

    /// A control's value, a checkbox's state, any other node's text.
    pub fn value(&self, id: NodeId) -> String {
        match self.nodes.get(&id).map(|n| &n.kind) {
            Some(Kind::Element(e)) if e.is_toggle() => e.checked.to_string(),
            Some(Kind::Element(e)) if e.is_field() => e.value.clone(),
            Some(Kind::Element(e)) if e.is_select() => self
                .options(id)
                .get(self.selected(id))
                .map(|(v, _)| v.clone())
                .unwrap_or_default(),
            Some(_) => self.text_content(id),
            None => String::new(),
        }
    }

    /// The text of `id` and everything under it, in document order.
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            match self.nodes.get(&n) {
                Some(Node {
                    kind: Kind::Text(t),
                    ..
                }) => out.push_str(t),
                Some(node) => stack.extend(node.children.iter().rev()),
                None => {}
            }
        }
        out
    }

    /// The user put the keyboard in `id`: the control that had it is told
    /// `blur`, and `id` is told `focus`.
    pub fn user_focus(&mut self, id: NodeId) {
        if self.focused == Some(id) {
            return;
        }
        if let Some(old) = self.focused.take() {
            self.dispatch("blur", old, "", 0.0, 0.0);
        }
        self.focused = Some(id);
        self.dispatch("focus", id, "", 0.0, 0.0);
    }

    /// The user took the keyboard out of `id`.
    pub fn user_blur(&mut self, id: NodeId) {
        if self.focused == Some(id) {
            self.focused = None;
            self.dispatch("blur", id, "", 0.0, 0.0);
        }
    }

    /// The scroll containers on the page, each with the part of its padding
    /// box that shows, by the last layout.
    pub fn scroll_areas(&self) -> Vec<(NodeId, layout::Rect)> {
        match (&self.styled, &self.laid_out) {
            (Some(s), Some(l)) => paint::scroll_areas(self, &s.styles, &l.layout),
            _ => Vec::new(),
        }
    }

    /// The keyboard goes to a control in the tree; anything else is ignored.
    pub fn focus(&mut self, id: NodeId) {
        let focusable = self
            .nodes
            .get(&id)
            .and_then(Node::element)
            .is_some_and(|e| e.is_focusable())
            && self.is_ancestor_or_self(ROOT, id);
        if focusable && self.focused != Some(id) {
            self.focused = Some(id);
        }
    }

    pub fn listen(&mut self, id: NodeId, kind: &str) -> Result<(), Limit> {
        let kind = kind.trim().to_ascii_lowercase();
        if kind.is_empty() {
            return Ok(());
        }
        self.edit(id, |k| {
            if let Some(e) = element_of(k) {
                if !e.listeners.contains(&kind) {
                    e.listeners.push(kind);
                }
            }
        })?;
        Ok(())
    }

    pub fn unlisten(&mut self, id: NodeId, kind: &str) -> Result<(), Limit> {
        let kind = kind.trim().to_ascii_lowercase();
        self.edit(id, |k| {
            if let Some(e) = element_of(k) {
                e.listeners.retain(|k| *k != kind);
            }
        })?;
        if let Some(told) = self.told.get_mut(&id) {
            told.retain(|(k, _)| *k != kind);
        }
        Ok(())
    }

    /// Something that `is` so of the element `id`, or is not, said to it as
    /// an event of `kind` whose value is `true` or `false`, if it listens
    /// for that itself and was not told the same last: what a host looks at
    /// in every frame (whether a list is at its end), an app hears once.
    pub fn tell(&mut self, kind: &'static str, id: NodeId, is: bool) {
        let element = self.nodes.get(&id).and_then(Node::element);
        let listens = element.is_some_and(|e| e.listeners.iter().any(|k| k == kind));
        // With no room for it, it is told in another frame.
        if !listens || self.told(kind, id) == Some(is) || self.events.len() >= MAX_EVENTS {
            return;
        }
        let told = self.told.entry(id).or_default();
        told.retain(|(k, _)| *k != kind);
        told.push((kind, is));
        self.dispatch(kind, id, if is { "true" } else { "false" }, 0.0, 0.0);
    }

    /// What the element `id` was last told by [`Document::tell`].
    pub fn told(&self, kind: &str, id: NodeId) -> Option<bool> {
        let told = self.told.get(&id)?;
        told.iter().find(|(k, _)| *k == kind).map(|(_, is)| *is)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    pub fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    pub fn take_pending_open(&mut self) -> Option<String> {
        self.pending_open.take()
    }

    /// Whether a link the user followed is waiting for the next frame.
    pub fn wants_navigation(&self) -> bool {
        self.pending_open.is_some()
    }

    /// An element's computed style, from the last styling; none for one
    /// inside an element of `display: none`.
    pub fn computed(&self, id: NodeId) -> Option<&Style> {
        self.styled.as_ref()?.styles.get(&id)
    }

    /// Queue `kind` for the nearest of `target` and its ancestors that
    /// listens for it; nothing, if none does.
    pub fn dispatch(&mut self, kind: &str, target: NodeId, value: &str, x: f32, y: f32) {
        let mut at = Some(target);
        while let Some(id) = at {
            let Some(node) = self.nodes.get(&id) else {
                return;
            };
            if node
                .element()
                .is_some_and(|e| e.listeners.iter().any(|k| k == kind))
            {
                if self.events.len() >= MAX_EVENTS {
                    self.events.pop_front();
                }
                self.events.push_back(Event {
                    kind: kind.to_string(),
                    target,
                    current: id,
                    value: value.to_string(),
                    x,
                    y,
                });
                return;
            }
            at = node.parent;
        }
    }

    /// Whether `id` is disabled, itself or by something around it.
    pub fn disabled(&self, id: NodeId) -> bool {
        self.live_element(id).is_none()
    }

    /// The nearest element at or above `id`, or `None` for a node that is
    /// gone or inside something disabled.
    fn live_element(&self, id: NodeId) -> Option<NodeId> {
        let mut at = Some(id);
        let mut element = None;
        while let Some(n) = at {
            let node = self.nodes.get(&n)?;
            if let Some(e) = node.element() {
                if e.attr("disabled").is_some() {
                    return None;
                }
                element.get_or_insert(n);
            }
            at = node.parent;
        }
        element
    }

    /// The user tapped `id`: the click, and what a click on that element
    /// does by itself — a checkbox flips, a radio is picked, a link is
    /// followed, a field takes the keyboard.
    pub fn click(&mut self, id: NodeId, x: f32, y: f32) {
        let Some(id) = self.live_element(id) else {
            return;
        };
        self.dispatch("click", id, "", x, y);
        // The element that does something about a click: this one, or the
        // nearest link or control around it.
        let mut at = Some(id);
        while let Some(n) = at {
            let Some(e) = self.nodes.get(&n).and_then(Node::element).cloned() else {
                break;
            };
            if e.is_checkbox() {
                self.toggle(n, !e.checked);
                return;
            }
            if e.is_radio() {
                if !e.checked {
                    self.toggle(n, true);
                }
                return;
            }
            if e.is_field() || e.is_select() {
                self.focus(n);
                return;
            }
            // A label acts for its control: the one its `for` names, or the
            // one inside it.
            if e.tag == "label" {
                let control = match e.attr("for") {
                    Some(target) => self.element_by_id(target),
                    None => self.first_control(n),
                };
                if let Some(c) = control.filter(|&c| c != n) {
                    let ce = self.nodes[&c]
                        .element()
                        .cloned()
                        .expect("a control is an element");
                    if ce.is_checkbox() {
                        self.toggle(c, !ce.checked);
                    } else if ce.is_radio() && !ce.checked {
                        self.toggle(c, true);
                    } else if ce.is_focusable() {
                        self.focus(c);
                    }
                }
                return;
            }
            if e.tag == "a" {
                if let Some(href) = e.attr("href").filter(|h| !h.trim().is_empty()) {
                    self.pending_open = Some(href.trim().to_string());
                }
                return;
            }
            if e.tag == "button" {
                // In a form, a button submits it unless it says otherwise.
                let submits = !e
                    .attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("button"));
                if submits && self.ancestor_tagged(n, "form").is_some() {
                    self.dispatch("submit", n, "", 0.0, 0.0);
                }
                return;
            }
            at = self.nodes.get(&n).and_then(|node| node.parent);
        }
    }

    /// The element whose `id` attribute is `target`, in the tree.
    pub fn element_by_id(&self, target: &str) -> Option<NodeId> {
        self.walk().into_iter().map(|(id, _)| id).find(|id| {
            self.nodes[id]
                .element()
                .is_some_and(|e| e.attr("id") == Some(target))
        })
    }

    /// The first control under `id`.
    fn first_control(&self, id: NodeId) -> Option<NodeId> {
        let mut stack: Vec<NodeId> = self.children(id).into_iter().rev().collect();
        while let Some(n) = stack.pop() {
            if self.nodes[&n].element().is_some_and(Element::is_focusable) {
                return Some(n);
            }
            stack.extend(self.children(n).into_iter().rev());
        }
        None
    }

    /// The nearest element above `id` with this tag.
    fn ancestor_tagged(&self, id: NodeId, tag: &str) -> Option<NodeId> {
        let mut at = self.nodes.get(&id)?.parent;
        while let Some(n) = at {
            let node = self.nodes.get(&n)?;
            if node.element().is_some_and(|e| e.tag == tag) {
                return Some(n);
            }
            at = node.parent;
        }
        None
    }

    /// A `select`'s options as `(value, label)`: each `option` under it,
    /// its `value` attribute or else its text.
    pub fn options(&self, id: NodeId) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.children(id).into_iter().rev().collect();
        while let Some(n) = stack.pop() {
            match self.nodes[&n].element() {
                Some(e) if e.tag == "option" => {
                    let label = self.text_content(n).trim().to_string();
                    let value = e
                        .attr("value")
                        .map_or_else(|| label.clone(), str::to_string);
                    out.push((value, label));
                }
                Some(e) if e.tag == "optgroup" => stack.extend(self.children(n).into_iter().rev()),
                _ => {}
            }
        }
        out
    }

    /// Which option a `select` shows: the one its value names, else the
    /// first marked `selected`, else the first.
    pub fn selected(&self, id: NodeId) -> usize {
        let Some(e) = self.nodes.get(&id).and_then(Node::element) else {
            return 0;
        };
        let options = self.options(id);
        if !e.value.is_empty() {
            if let Some(i) = options.iter().position(|(v, _)| *v == e.value) {
                return i;
            }
        }
        let marked = self
            .children(id)
            .into_iter()
            .filter(|c| self.nodes[c].element().is_some_and(|o| o.tag == "option"));
        marked
            .enumerate()
            .find(|(_, c)| {
                self.nodes[c]
                    .element()
                    .is_some_and(|o| o.attr("selected").is_some())
            })
            .map_or(0, |(i, _)| i)
    }

    /// The user picked option `index` of a `select`.
    pub fn choose(&mut self, id: NodeId, index: usize) -> Result<(), Limit> {
        let Some(value) = self.options(id).get(index).map(|(v, _)| v.clone()) else {
            return Ok(());
        };
        if self.live_element(id) != Some(id) || self.value(id) == value {
            return Ok(());
        }
        self.edit(id, |k| {
            if let Some(e) = element_of(k) {
                e.value = value.clone();
            }
        })?;
        self.changed(id, Stale::Style);
        self.dispatch("input", id, &value, 0.0, 0.0);
        self.dispatch("change", id, &value, 0.0, 0.0);
        Ok(())
    }

    /// The user moved a range to `value`; `done` when they let go.
    pub fn slide(&mut self, id: NodeId, value: &str, done: bool) -> Result<(), Limit> {
        if self.live_element(id) != Some(id) {
            return Ok(());
        }
        let moved = self.edit(id, |k| {
            let e = element_of(k).expect("a range is an element");
            let moved = e.value != value;
            e.value = value.to_string();
            moved
        })?;
        if moved == Some(true) {
            self.changed(id, Stale::Style);
            self.dispatch("input", id, value, 0.0, 0.0);
        }
        if done {
            self.dispatch("change", id, value, 0.0, 0.0);
        }
        Ok(())
    }

    /// A checkbox or radio set to `on` by the user, and told about it.
    fn toggle(&mut self, id: NodeId, on: bool) {
        let group = match self.nodes.get_mut(&id).and_then(Node::element_mut) {
            Some(e) => {
                e.checked = on;
                e.is_radio()
                    .then(|| e.attr("name").map(str::to_string))
                    .flatten()
            }
            None => return,
        };
        if on {
            if let Some(group) = group {
                self.uncheck_radios(&group, id);
            }
        }
        self.changed(id, Stale::Style);
        let value = on.to_string();
        self.dispatch("input", id, &value, 0.0, 0.0);
        self.dispatch("change", id, &value, 0.0, 0.0);
    }

    /// Every other radio named `group` is no longer the one picked.
    fn uncheck_radios(&mut self, group: &str, except: NodeId) {
        let mut unchecked = Vec::new();
        for (&id, node) in self.nodes.iter_mut().filter(|(&id, _)| id != except) {
            if let Some(e) = node.element_mut() {
                if e.checked && e.is_radio() && e.attr("name") == Some(group) {
                    e.checked = false;
                    unchecked.push(id);
                }
            }
        }
        for id in unchecked {
            self.changed(id, Stale::Style);
        }
    }

    /// The user changed a field's text to `text`.
    pub fn type_text(&mut self, id: NodeId, text: &str) -> Result<(), Limit> {
        let Some(id) = self.live_element(id) else {
            return Ok(());
        };
        let Some(e) = self.nodes.get(&id).and_then(Node::element) else {
            return Ok(());
        };
        if e.is_select() {
            // A value typed into a select picks the option with it.
            let at = self.options(id).iter().position(|(v, _)| v == text);
            return at.map_or(Ok(()), |i| self.choose(id, i));
        }
        if !e.is_field() {
            return Ok(());
        }
        let changed = self.edit(id, |k| {
            let e = element_of(k).expect("a field is an element");
            let changed = e.value != text;
            e.value = text.to_string();
            changed
        })?;
        if changed == Some(true) {
            self.changed(id, self.stale_of_value(id));
            self.dispatch("input", id, text, 0.0, 0.0);
        }
        Ok(())
    }

    /// Whether the element `id`, of the style `s`, is a text area as tall as
    /// what it holds.
    fn grows(&self, id: NodeId, s: &Style) -> bool {
        let is_area = self.nodes.get(&id).and_then(Node::element);
        s.field_sizing == style::FieldSizing::Content
            && is_area.is_some_and(|e| e.tag == "textarea")
    }

    /// What another value of the field `id` makes stale: its box too, when
    /// that is as tall as what it holds.
    fn stale_of_value(&self, id: NodeId) -> Stale {
        let style = self
            .styled
            .as_ref()
            .and_then(|styled| styled.styles.get(&id));
        match style {
            Some(style) if self.grows(id, style) => Stale::Shape,
            _ => Stale::Style,
        }
    }

    /// The user pressed Enter, or a phone keyboard's action key, in a field.
    pub fn submit(&mut self, id: NodeId) {
        let Some(id) = self.live_element(id) else {
            return;
        };
        let value = self.value(id);
        self.dispatch("change", id, &value, 0.0, 0.0);
        self.dispatch("submit", id, &value, 0.0, 0.0);
    }

    /// A stylesheet, read now and charged against the document like its
    /// nodes. Returns its number and what in it was skipped.
    pub fn add_stylesheet(&mut self, text: &str) -> Result<(u32, Vec<String>), Limit> {
        self.charge(text.len(), 0)?;
        let sheet = css::parse(text);
        let mut warnings = sheet.warnings.clone();
        if sheet.more_warnings > 0 {
            warnings.push(format!("and {} more skipped", sheet.more_warnings));
        }
        let id = self.next_sheet;
        self.next_sheet = self.next_sheet.wrapping_add(1).max(1);
        self.sheets.push((id, text.len(), Arc::new(sheet)));
        self.rules = OnceCell::new();
        self.changed(ROOT, Stale::Style);
        Ok((id, warnings))
    }

    pub fn remove_stylesheet(&mut self, id: u32) {
        if let Some(at) = self.sheets.iter().position(|(s, _, _)| *s == id) {
            let (_, cost, _) = self.sheets.remove(at);
            self.bytes = self.bytes.saturating_sub(cost);
            self.rules = OnceCell::new();
            self.changed(ROOT, Stale::Style);
        }
    }

    /// Every rule the page is styled by.
    fn rules(&self) -> &style::Index {
        let sheets = self.sheets.iter().map(|(_, _, sheet)| sheet);
        self.rules.get_or_init(|| style::Index::of(sheets))
    }

    /// What the user is doing to the page, as selectors see it.
    pub fn state(&self) -> State {
        State {
            hovered: self.hovered,
            pressed: self.pressed,
            focused: self.focused,
        }
    }

    /// The computed style of every element that can show on `env` — all but
    /// those inside one of `display: none` — computed again only when the
    /// tree, the page or the pointer has changed.
    pub fn styles(&mut self, env: &Env) -> &NodeMap<Style> {
        let state = self.state();
        let same = |old: &Styled| (old.styling, old.env, old.state) == (self.styling, *env, state);
        if !self.styled.as_ref().is_some_and(same) {
            self.style_again(env, state);
        }
        if !self.motions.none() {
            self.move_on();
        }
        &self.styled.as_ref().expect("just styled").styles
    }

    /// The page styled as it is now, what moves put back first, and what
    /// changed set moving.
    fn style_again(&mut self, env: &Env, state: State) {
        let mut motions = std::mem::take(&mut self.motions);
        let mut old = self.styled.take();
        if let Some(old) = &mut old {
            motions.put_back(&mut old.styles);
        }
        let moves = old.as_ref().is_some_and(|old| old.env == *env);
        let (styled, was, only) = match old {
            Some(old) if old.styling == self.styling && moves => self.restyled(old, state),
            old => {
                let styled = self.styled_whole(old.as_ref(), env, state);
                (styled, old.map(|old| old.styles).unwrap_or_default(), false)
            }
        };
        let of = if only {
            was.keys().copied().collect()
        } else {
            let moving = styled.styles.iter().filter(|(_, s)| s.motion.is_some());
            let mut of: Vec<NodeId> = moving.map(|(id, _)| *id).chain(motions.nodes()).collect();
            of.sort_unstable();
            of.dedup();
            of
        };
        let is = &styled.styles;
        let (env, was) = (&styled.env, &was);
        let ended = motions.follow(
            self,
            &motion::Styled {
                env,
                is,
                was,
                of,
                moves,
            },
        );
        self.styled = Some(styled);
        self.motions = motions;
        self.tell_ended(ended);
    }

    /// `old`, of the page as it is, with the user now doing `state` to it: a
    /// press or the focus changes a few elements, however many there are.
    /// With it, how those were that move by themselves, and whether they are
    /// only the ones changed, or all.
    fn restyled(&mut self, mut old: Styled, state: State) -> (Styled, NodeMap<Style>, bool) {
        let states = (old.state, state);
        let mut moved = NodeMap::default();
        match style::restyle(self, &old.env, states, &mut old.styles, &mut moved) {
            Some(repaint_only) => {
                self.layout_dirty |= !repaint_only;
                (Styled { state, ..old }, moved, true)
            }
            None => {
                old.styles.extend(moved);
                let styled = self.styled_whole(None, &old.env, state);
                (styled, old.styles, false)
            }
        }
    }

    /// What moves put where it is now, over the styles.
    fn move_on(&mut self) {
        let Some(mut styled) = self.styled.take() else {
            return;
        };
        let mut motions = std::mem::take(&mut self.motions);
        let ended = motions.show(self, &mut styled.styles);
        self.motions = motions;
        self.styled = Some(styled);
        self.tell_ended(ended);
    }

    /// Those whose movement ended told of it, if they listen: they only, not
    /// what they are in, which may have a movement of its own.
    fn tell_ended(&mut self, ended: Vec<motion::Ended>) {
        for (node, kind, name) in ended {
            let element = self.nodes.get(&node).and_then(Node::element);
            if element.is_some_and(|e| e.listeners.iter().any(|k| k == kind)) {
                self.dispatch(kind, node, &name, 0.0, 0.0);
            }
        }
    }

    /// The time the page is drawn at, given before each time it is laid out,
    /// for what moves by itself (`transition`, `animation`). With none, as at
    /// first, nothing does: the page is as it ends, and what would have moved
    /// is told that it has.
    pub fn set_clock(&mut self, clock: Option<Clock>) {
        self.motions.clock = clock;
    }

    /// When the page, as last laid out, is next to be drawn for what moves by
    /// itself: at the clock's `now`, that is at once, while something moves;
    /// later, for what waits; never, when nothing does or none of it is seen.
    pub fn moves_at(&self) -> Option<Duration> {
        self.motions.next(self)
    }

    /// The animation that takes `id` to the right, as it is when it has moved
    /// it by `by` of the page's pixels from where it began: the clock given
    /// that moment, the element follows a finger, and all that began with it
    /// goes with it. None while no animation takes it there, once, on the
    /// page as last laid out.
    pub fn turned(&self, id: NodeId, by: f32) -> Option<Turned> {
        let (styled, laid_out) = (self.styled.as_ref()?, self.laid_out.as_ref()?);
        let rect = laid_out.layout.rect_of(id)?;
        self.motions
            .turned(id, (styled.styles.get(&id)?, &rect), by)
    }

    /// Whether any of `id` is seen on the page as last laid out, where it is
    /// or where one of `moves` takes it.
    fn in_sight(&self, id: NodeId, moves: &[Transform]) -> bool {
        let (Some(s), Some(l)) = (&self.styled, &self.laid_out) else {
            return false;
        };
        let page = (l.env.width, l.env.height);
        let page = self.scroll_root.then_some(page);
        paint::in_sight(self, (&s.styles, &l.layout), (id, moves), page)
    }

    /// The page styled, all of it, after it was styled as `old`.
    fn styled_whole(&mut self, old: Option<&Styled>, env: &Env, state: State) -> Styled {
        let styles = style::compute(self, env, state, style::Reach::Shown);
        // Only a class or a value may have changed: lay out again for the
        // styles only if some element now lays out differently.
        let repaint_only = old.is_some_and(|old| {
            old.env == *env
                && old.styles.len() == styles.len()
                && styles
                    .iter()
                    .all(|(id, s)| old.styles.get(id).is_some_and(|o| o.same_layout(s)))
        });
        self.layout_dirty |= !repaint_only;
        Styled {
            styling: self.styling,
            env: *env,
            state,
            styles,
        }
    }

    /// The text measured otherwise from now (a phone's larger text size,
    /// the same fonts): laid out again at the next `layout`, whatever else
    /// stayed.
    pub fn fonts_changed(&mut self) {
        self.layout_dirty = true;
    }

    /// The page laid out on `env`, its text measured by `fonts` and its
    /// images sized by `images` — computed again only when the tree, the
    /// page or the pointer has changed. What `bounds` answers from.
    pub fn layout(
        &mut self,
        env: &Env,
        fonts: &dyn layout::Fonts,
        images: &dyn Fn(u32) -> Option<(f32, f32)>,
    ) -> &layout::Layout {
        self.styles(env);
        let fresh = !self.layout_dirty
            && self
                .laid_out
                .as_ref()
                .is_some_and(|l| l.structure == self.structure && l.env == *env);
        if !fresh {
            let styles = &self.styled.as_ref().expect("just styled").styles;
            let laid = layout::layout(self, styles, fonts, images, env.width, env.height);
            self.laid_out = Some(LaidOut {
                structure: self.structure,
                env: *env,
                layout: laid,
            });
            self.layout_dirty = false;
        }
        &self.laid_out.as_ref().expect("just laid out").layout
    }

    /// The last layout, whatever it was for.
    pub fn last_layout(&self) -> Option<&layout::Layout> {
        self.laid_out.as_ref().map(|l| &l.layout)
    }

    /// The last layout as a screen reader has it (S9-4).
    pub fn accessible(&self) -> Vec<a11y::Accessible> {
        match &self.laid_out {
            Some(l) => a11y::tree(self, &l.layout),
            None => Vec::new(),
        }
    }

    /// The last layout as things to draw.
    pub fn display_list(&self) -> Vec<paint::Item> {
        match (&self.styled, &self.laid_out) {
            (Some(s), Some(l)) => paint::display_list(self, &s.styles, &l.layout),
            _ => Vec::new(),
        }
    }

    /// An element's border box where it is drawn, by the last layout: moved
    /// by all that scrolls it, or kept as those scroll (`position: fixed`,
    /// `sticky`); or a text node's paragraph.
    pub fn seen_at(&self, id: NodeId) -> Option<layout::Rect> {
        let (s, l) = (self.styled.as_ref()?, self.laid_out.as_ref()?);
        paint::seen_at(self, &s.styles, &l.layout, id)
    }

    /// The element under `(x, y)` on the page, by the last layout.
    pub fn hit(&self, fonts: &dyn layout::Fonts, x: f32, y: f32) -> Option<NodeId> {
        match (&self.styled, &self.laid_out) {
            (Some(s), Some(l)) => paint::hit(self, &s.styles, &l.layout, fonts, x, y),
            _ => None,
        }
    }

    /// How far the scroll container `id` can be scrolled, by the last
    /// layout.
    pub fn max_scroll(&self, id: NodeId) -> (f32, f32) {
        match (&self.styled, &self.laid_out) {
            (Some(s), Some(l)) => paint::max_scroll(&l.layout, &s.styles, id),
            _ => (0.0, 0.0),
        }
    }

    /// Scroll whatever is under `(x, y)` by `(dx, dy)` — the innermost
    /// container that can still move that way. Whether anything moved: if
    /// not, the scroll belongs to the page around.
    pub fn scroll_at(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let (Some(s), Some(l)) = (&self.styled, &self.laid_out) else {
            return false;
        };
        for id in paint::scrollers_at(self, &s.styles, &l.layout, x, y) {
            let (mx, my) = paint::max_scroll(&l.layout, &s.styles, id);
            let (sx, sy) = self.scroll.get(&id).copied().unwrap_or((0.0, 0.0));
            let (sx, sy) = (sx.clamp(0.0, mx), sy.clamp(0.0, my));
            let next = ((sx + dx).clamp(0.0, mx), (sy + dy).clamp(0.0, my));
            if next != (sx, sy) {
                self.scroll.insert(id, next);
                return true;
            }
        }
        false
    }

    /// The elements under `scope` (itself excluded) matching `selector`, in
    /// document order; none for a selector that cannot be read.
    pub fn query_all(&self, scope: NodeId, selector: &str) -> Vec<NodeId> {
        let Some(selectors) = css::selectors(css::trim(&css::tokenize(selector))) else {
            return Vec::new();
        };
        // What must have an `id` is one of those that do; only several of the
        // same have an order to be put in.
        if let [selector] = &selectors[..] {
            if let Some(want) = selector.compounds.first().and_then(|c| c.id.as_ref()) {
                let known = self.ids.get(want).map_or(&[][..], Vec::as_slice);
                if known.len() < 2 {
                    let matcher = Matcher::new(self, self.state());
                    let under = |id| id != scope && self.is_ancestor_or_self(scope, id);
                    let found = |&id: &NodeId| under(id) && matcher.matches(selector, id);
                    return known.iter().copied().filter(found).collect();
                }
            }
        }
        let state = selectors.iter().any(Selector::sees_user);
        let state = state.then(|| self.state());
        let mut asked = self.asked.borrow_mut();
        if asked.matching != self.matching || asked.found.len() >= MOST_ASKED {
            *asked = Asked {
                matching: self.matching,
                found: HashMap::new(),
            };
        }
        let key = (scope, selector.to_owned());
        if let Some(found) = asked.found.get(&key).filter(|found| found.state == state) {
            return found.elements.clone();
        }
        let elements = self.search(scope, &selectors);
        let found = Found {
            state,
            elements: elements.clone(),
        };
        asked.found.insert(key, found);
        elements
    }

    /// The elements under `scope` that any of `selectors` matches, in
    /// document order.
    fn search(&self, scope: NodeId, selectors: &[css::Selector]) -> Vec<NodeId> {
        let matcher = Matcher::new(self, self.state());
        let mut out = Vec::new();
        let mut stack = Vec::new();
        let go_into = |id: NodeId, stack: &mut Vec<NodeId>| {
            if let Some(node) = self.nodes.get(&id) {
                stack.extend(node.children.iter().rev());
            }
        };
        go_into(scope, &mut stack);
        while let Some(id) = stack.pop() {
            if selectors.iter().any(|s| matcher.matches(s, id)) {
                out.push(id);
            }
            go_into(id, &mut stack);
        }
        out
    }

    /// The nodes in the tree, in document order, each with its depth.
    pub fn walk(&self) -> Vec<(NodeId, usize)> {
        let mut out = Vec::new();
        let mut stack = vec![(ROOT, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            if let Some(node) = self.nodes.get(&id) {
                out.push((id, depth));
                stack.extend(node.children.iter().rev().map(|&c| (c, depth + 1)));
            }
        }
        out
    }
}

impl Document {
    /// The tree as text, a node a line, indented two spaces a level: what the
    /// headless runner prints, and what the suite reads. Strings are quoted
    /// and escaped, so a guest's text cannot pass for a line of the shell's.
    pub fn outline(&self) -> Vec<String> {
        self.walk()
            .into_iter()
            .map(|(id, depth)| self.outline_line(id, depth))
            .collect()
    }

    /// `outline`, with each node's box from the last layout when `boxes` —
    /// ` @0,0 560x120` — and each element's computed style when `styles` —
    /// ` | display: flex; gap: 16px`.
    pub fn outline_with(&self, env: &Env, styles: bool, boxes: bool) -> Vec<String> {
        let computed = if styles {
            style::compute(self, env, self.state(), style::Reach::Whole)
        } else {
            NodeMap::default()
        };
        let laid = self.laid_out.as_ref().map(|l| &l.layout);
        let initial = Style::initial();
        self.walk()
            .into_iter()
            .map(|(id, depth)| {
                let mut line = self.outline_line(id, depth);
                if boxes {
                    if let Some(r) = laid.and_then(|l| l.rect_of(id)) {
                        line.push_str(&format!(
                            " @{},{} {}x{}",
                            css::number(r.x),
                            css::number(r.y),
                            css::number(r.w),
                            css::number(r.h)
                        ));
                    }
                }
                let node = &self.nodes[&id];
                if !styles {
                    return line;
                }
                if let (Some(e), Some(st)) = (node.element(), computed.get(&id)) {
                    let parent = node
                        .parent
                        .and_then(|p| computed.get(&p))
                        .unwrap_or(&initial);
                    let said = style::describe(st, parent, &e.tag);
                    if !said.is_empty() {
                        line.push_str(" | ");
                        line.push_str(&said);
                    }
                }
                line
            })
            .collect()
    }

    fn outline_line(&self, id: NodeId, depth: usize) -> String {
        let node = &self.nodes[&id];
        let what = match &node.kind {
            Kind::Text(t) => format!("{t:?}"),
            Kind::Element(e) => describe(e, self.focused == Some(id)),
        };
        format!("{}#{id} {what}", "  ".repeat(depth))
    }
}

/// `div#main.card.wide [type="text"] value="hi" [x] {click}`: the tag, the id
/// and classes as a selector would name them, the other attributes, a
/// control's live state, what it listens for.
fn describe(e: &Element, focused: bool) -> String {
    let mut out = e.tag.clone();
    if let Some(id) = e.attr("id") {
        out.push('#');
        out.push_str(id);
    }
    for c in &e.classes {
        out.push('.');
        out.push_str(c);
    }
    let attrs: Vec<String> = e
        .attrs
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "class" | "value" | "checked"))
        .map(|(k, v)| format!("{k}={v:?}"))
        .collect();
    if !attrs.is_empty() {
        out.push_str(&format!(" [{}]", attrs.join(" ")));
    }
    if e.is_field() || (e.is_select() && !e.value.is_empty()) {
        out.push_str(&format!(" value={:?}", e.value));
    }
    if e.is_toggle() {
        out.push_str(if e.checked { " [x]" } else { " [ ]" });
    }
    if focused {
        out.push_str(" (focused)");
    }
    if !e.listeners.is_empty() {
        out.push_str(&format!(" {{{}}}", e.listeners.join(" ")));
    }
    out
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn has_class(&self, name: &str) -> bool {
        self.classes.iter().any(|c| c == name)
    }

    /// `type`, lowercase, for an `input`; "text" when missing or unknown.
    pub fn input_type(&self) -> &str {
        match self.attr("type").map(str::trim) {
            Some(t) if t.eq_ignore_ascii_case("checkbox") => "checkbox",
            Some(t) if t.eq_ignore_ascii_case("radio") => "radio",
            Some(t) if t.eq_ignore_ascii_case("password") => "password",
            Some(t) if t.eq_ignore_ascii_case("search") => "search",
            Some(t) if t.eq_ignore_ascii_case("range") => "range",
            Some(t) if t.eq_ignore_ascii_case("number") => "number",
            _ => "text",
        }
    }

    pub fn is_checkbox(&self) -> bool {
        self.tag == "input" && self.input_type() == "checkbox"
    }

    pub fn is_radio(&self) -> bool {
        self.tag == "input" && self.input_type() == "radio"
    }

    /// A checkbox or a radio: its value is its `checked`.
    pub fn is_toggle(&self) -> bool {
        self.is_checkbox() || self.is_radio()
    }

    /// Holds a value the user edits: a text input of any kind, a range, a
    /// textarea.
    pub fn is_field(&self) -> bool {
        (self.tag == "input" && !self.is_toggle()) || self.tag == "textarea"
    }

    pub fn is_select(&self) -> bool {
        self.tag == "select"
    }

    pub fn is_focusable(&self) -> bool {
        self.is_field()
            || self.is_toggle()
            || self.is_select()
            || self.tag == "button"
            || self.tag == "a"
    }
}

/// HTML's boolean attributes are true by being there; "false" is the one
/// spelling a person would expect to mean otherwise, so it does.
fn truthy(value: &str) -> bool {
    !value.trim().eq_ignore_ascii_case("false")
}

fn split_classes(value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in value.split_whitespace() {
        if !out.iter().any(|o| o == c) {
            out.push(c.to_string());
        }
    }
    out
}

/// `"padding: 4px; color: red"` into its properties, in order, later ones
/// replacing earlier. Values are kept as written; they are read when the page
/// is styled.
fn parse_inline_style(css: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for decl in css.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k.is_empty() || v.is_empty() {
            continue;
        }
        out.retain(|(o, _)| *o != k);
        out.push((k, v.to_string()));
    }
    out
}
