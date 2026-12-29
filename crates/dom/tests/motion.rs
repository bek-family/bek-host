//! What of a page moves by itself (`transition`, `animation`): where it is at
//! each moment, when the page is next to be drawn for it, and who is told
//! that it has ended.

use std::time::Duration;

use bek_dom::css::Env;
use bek_dom::layout::Approx;
use bek_dom::paint::Item;
use bek_dom::{Clock, Document, NodeId, ROOT};

/// A page drawn at the times a test says, in milliseconds.
struct Page {
    doc: Document,
    env: Env,
    pace: Option<f32>,
}

const START: u64 = 5000;

impl Page {
    fn new(markup: &str, sheet: &str) -> Page {
        let mut doc = Document::new();
        doc.set_markup(ROOT, markup).unwrap().unwrap();
        doc.add_stylesheet("body, div { margin: 0; width: 100px; height: 40px }")
            .unwrap();
        doc.add_stylesheet(sheet).unwrap();
        doc.set_scroll_root(true);
        let mut page = Page {
            doc,
            env: Env::default(),
            pace: Some(1.0),
        };
        page.at(0);
        page
    }

    /// Drawn so long after the start; when it is next to be.
    fn at(&mut self, ms: u64) -> Option<u64> {
        let clock = |pace| Clock {
            now: Duration::from_millis(START + ms),
            pace,
        };
        self.doc.set_clock(self.pace.map(clock));
        self.doc.layout(&self.env, &Approx, &|_| None);
        let next = self.doc.moves_at();
        next.map(|next| u64::try_from(next.as_millis()).unwrap() - START)
    }

    fn id(&self, name: &str) -> NodeId {
        self.doc.element_by_id(name).unwrap()
    }

    fn set(&mut self, name: &str, class: &str) {
        let node = self.id(name);
        self.doc.set_attribute(node, "class", class).unwrap();
    }

    fn opacity(&self, name: &str) -> f32 {
        (self.doc.computed(self.id(name)).unwrap().opacity * 100.0).round() / 100.0
    }

    /// How far down it is drawn.
    fn top(&self, name: &str) -> f32 {
        self.doc.seen_at(self.id(name)).unwrap().y.round()
    }

    fn color(&self, name: &str) -> String {
        self.doc.computed(self.id(name)).unwrap().color.css()
    }

    fn told(&mut self) -> Vec<(String, String)> {
        let events = self.doc.take_events().into_iter();
        events.map(|event| (event.kind, event.value)).collect()
    }
}

const FADE: &str = ".off { opacity: 0 } #a { transition: opacity .2s linear }";

#[test]
fn what_changes_goes_there_in_its_time_and_the_page_is_then_at_rest() {
    let mut page = Page::new("<div id='a' class='off'></div>", FADE);
    let a = page.id("a");
    page.doc.listen(a, "transitionend").unwrap();
    assert_eq!(page.at(0), None, "nothing moves as the page first shows");
    page.set("a", "");
    // It begins with the first frame drawn of it, however late that is.
    assert_eq!((page.at(300), page.opacity("a")), (Some(300), 0.0));
    assert_eq!((page.at(350), page.opacity("a")), (Some(350), 0.25));
    assert_eq!((page.at(450), page.opacity("a")), (Some(450), 0.75));
    assert_eq!(page.told(), []);
    assert_eq!((page.at(501), page.opacity("a")), (None, 1.0));
    assert_eq!(page.told(), [("transitionend".into(), "opacity".into())]);
    assert_eq!(page.at(600), None);
    assert_eq!(page.told(), [], "told once");
}

#[test]
fn turned_round_on_its_way_it_goes_back_from_there_in_as_much_time() {
    let mut page = Page::new("<div id='a' class='off'></div>", FADE);
    page.set("a", "");
    page.at(0);
    page.at(50);
    page.set("a", "off");
    page.at(50);
    assert_eq!(page.opacity("a"), 0.25);
    page.at(75);
    assert_eq!(page.opacity("a"), 0.13);
    assert_eq!(
        (page.at(101), page.opacity("a")),
        (None, 0.0),
        "a quarter of the time"
    );
}

#[test]
fn what_waits_wakes_the_page_only_once_it_begins() {
    let sheet = ".down { transform: translateY(100px) } \
                 #a { transition: transform 100ms linear 2s }";
    let mut page = Page::new("<div id='a'></div>", sheet);
    page.set("a", "down");
    assert_eq!((page.at(0), page.top("a")), (Some(2000), 0.0));
    assert_eq!((page.at(700), page.top("a")), (Some(2000), 0.0));
    assert_eq!((page.at(2050), page.top("a")), (Some(2050), 50.0));
    assert_eq!((page.at(2101), page.top("a")), (None, 100.0));
}

#[test]
fn a_person_s_pace_and_wish_for_no_motion_are_kept() {
    let mut page = Page::new("<div id='a' class='off'></div>", FADE);
    let a = page.id("a");
    page.doc.listen(a, "transitionend").unwrap();
    page.pace = Some(0.5);
    page.set("a", "");
    page.at(0);
    page.at(50);
    assert_eq!(page.opacity("a"), 0.5, "twice as quick");
    page.pace = None;
    assert_eq!(
        (page.at(60), page.opacity("a")),
        (None, 1.0),
        "over at once"
    );
    page.set("a", "off");
    assert_eq!((page.at(70), page.opacity("a")), (None, 0.0));
    let told = page.told();
    assert_eq!(told.len(), 2, "each told of, as if it had moved: {told:?}");
}

const FRAMES: &str = "@keyframes in { from { opacity: 0; transform: translateY(40px) } \
                                      50% { opacity: 1 } } \
                      @keyframes beat { to { opacity: 0 } } \
                      @keyframes blink { 0%, 100% { opacity: 1 } 50% { opacity: 0 } } ";

#[test]
fn an_animation_goes_through_its_frames_as_its_element_appears() {
    let sheet = format!("{FRAMES} .gone {{ display: none }} #a {{ animation: in .1s linear }}");
    let mut page = Page::new("<div id='a' class='gone'></div>", &sheet);
    let a = page.id("a");
    page.doc.listen(a, "animationend").unwrap();
    assert_eq!(page.at(0), None);
    for began in [1000, 3000] {
        page.set("a", "");
        assert_eq!(page.at(began), Some(began));
        assert_eq!((page.opacity("a"), page.top("a")), (0.0, 40.0));
        page.at(began + 25);
        assert_eq!((page.opacity("a"), page.top("a")), (0.5, 30.0));
        page.at(began + 75);
        assert_eq!((page.opacity("a"), page.top("a")), (1.0, 10.0));
        assert_eq!(page.at(began + 100), None);
        assert_eq!((page.opacity("a"), page.top("a")), (1.0, 0.0));
        assert_eq!(page.told(), [("animationend".into(), "in".into())]);
        assert_eq!((page.at(began + 200), page.told()), (None, vec![]));
        page.set("a", "gone");
        page.at(began + 300);
    }
}

/// Whether the page draws a layer, seen or not.
fn draws_a_layer(page: &mut Page) -> bool {
    let list = page.doc.display_list();
    list.iter().any(|item| matches!(item, Item::Layer { .. }))
}

#[test]
fn what_begins_to_fade_in_is_told_of_from_the_first_and_what_has_gone_is_not() {
    let mut page = Page::new(
        "<div id='a'>a</div>",
        &format!("{FADE} .off {{ color: red }}"),
    );
    page.set("a", "off");
    page.at(100);
    page.at(400);
    assert!(!draws_a_layer(&mut page), "it is not to be seen");
    page.set("a", "");
    page.at(500);
    assert_eq!(page.opacity("a"), 0.0);
    assert!(draws_a_layer(&mut page), "it comes");
}

#[test]
fn an_animation_there_and_back_and_one_that_holds_its_last_frame() {
    let sheet = format!(
        "{FRAMES} #a {{ animation: beat 100ms linear infinite alternate }} \
         #b {{ animation: beat 100ms linear 50ms 1 forwards }}"
    );
    let mut page = Page::new("<div id='a'></div><div id='b'></div>", &sheet);
    let mut at = |ms| {
        page.at(ms);
        (page.opacity("a"), page.opacity("b"))
    };
    assert_eq!(at(25), (0.75, 1.0));
    assert_eq!(at(125), (0.25, 0.25));
    assert_eq!(at(175), (0.75, 0.0));
    assert_eq!(at(1025), (0.75, 0.0));
    page.pace = None;
    page.at(1100);
    assert_eq!((page.opacity("a"), page.opacity("b")), (1.0, 0.0));
}

#[test]
fn what_goes_on_forever_wakes_the_page_only_where_it_is_seen_and_as_it_changes() {
    let rows = "<div></div>".repeat(40);
    let markup = format!("<section id='list'>{rows}<div id='a'></div></section>");
    let list = "#list { display: block; height: 200px; overflow-y: auto }";
    let sheet = format!("{FRAMES} {list} #a {{ animation: blink 1s infinite }}");
    let mut page = Page::new(&markup, &sheet);
    assert_eq!(page.at(100), None, "far down the list");
    let node = page.id("list");
    page.doc.scroll.insert(node, (0.0, 9000.0));
    assert_eq!(page.at(200), Some(200));
    page.set("list", "hidden");
    page.doc.add_stylesheet(".hidden { opacity: 0 }").unwrap();
    assert_eq!(page.at(300), None);
    // One that jumps wakes it as it does.
    let sheet = format!("{FRAMES} #a {{ animation: blink 1s step-end infinite }}");
    let mut page = Page::new("<div id='a'></div>", &sheet);
    assert_eq!((page.at(100), page.opacity("a")), (Some(500), 1.0));
    assert_eq!((page.at(500), page.opacity("a")), (Some(1000), 0.0));
    assert_eq!((page.at(1000), page.opacity("a")), (Some(1500), 1.0));
}

#[test]
fn a_sheet_that_comes_from_past_the_screen_is_drawn_on_its_whole_way() {
    let sheet = "#a { position: fixed; left: 0; bottom: 0; height: 100px; \
                      transform: translateY(100%); transition: transform .1s linear } \
                 #a.open { transform: none } #b { width: 10px; height: 10px }";
    let mut page = Page::new("<div id='a'><div id='b'></div></div>", sheet);
    let foot = page.env.height;
    assert_eq!(page.top("a"), foot);
    page.set("a", "open");
    assert_eq!(page.at(0), Some(0));
    assert_eq!((page.at(50), page.top("a")), (Some(50), foot - 50.0));
    let list = page.doc.display_list();
    let layers = list
        .iter()
        .filter(|item| matches!(item, Item::Layer { .. }));
    assert_eq!(layers.count(), 1, "one picture while it moves");
    assert_eq!((page.at(100), page.top("b")), (None, foot - 100.0));
    let list = page.doc.display_list();
    assert!(!list.iter().any(|item| matches!(item, Item::Layer { .. })));
}

#[test]
fn a_colour_goes_with_all_that_has_it_from_its_element() {
    let sheet = "#a { color: #000000; transition: color .1s linear } \
                 #a.lit { color: #ff0000 } #c { color: #0000ff }";
    let markup = "<div id='a'><p id='b'>one <b id='d'>two</b></p><p id='c'>three</p></div>";
    let mut page = Page::new(markup, sheet);
    page.set("a", "lit");
    page.at(0);
    page.at(50);
    assert_eq!(page.color("a"), page.color("d"));
    assert_eq!(
        (page.color("d").as_str(), page.color("c").as_str()),
        ("#800000", "#0000ff")
    );
    page.at(100);
    assert_eq!(
        (page.color("a").as_str(), page.color("d").as_str()),
        ("#ff0000", "#ff0000")
    );
}

#[test]
fn a_press_moves_what_is_pressed_and_another_screen_moves_nothing() {
    let sheet = "#a { background: #ffffff; transition: background-color .1s linear } \
                 #a:active { background: #000000 } \
                 @media (max-width: 300px) { #a { background: #ff0000 } }";
    let mut page = Page::new("<div id='a'></div><div id='b'></div>", sheet);
    let ground = |page: &Page| page.doc.computed(page.id("a")).unwrap().background.css();
    page.doc.pressed = Some(page.id("a"));
    page.at(0);
    page.at(50);
    assert_eq!(ground(&page), "#808080");
    page.doc.pressed = None;
    page.at(50);
    page.at(75);
    assert_eq!(ground(&page), "#c0c0c0");
    assert_eq!(page.at(200), None);
    page.env.width = 200.0;
    assert_eq!((page.at(210), ground(&page).as_str()), (None, "#ff0000"));
}

#[test]
fn a_page_of_what_has_ended_is_as_one_that_never_moved() {
    let sheet = format!("{FADE} {FRAMES} #b {{ animation: in .1s }}");
    let markup = "<div id='a' class='off'>a</div><div id='b'>b</div>";
    let mut moved = Page::new(markup, &sheet);
    let mut still = Page::new(markup, &sheet);
    still.pace = None;
    for page in [&mut moved, &mut still] {
        for (ms, class) in [(10, ""), (60, "off"), (200, ""), (900, ""), (901, "")] {
            page.set("a", class);
            page.at(ms);
        }
    }
    assert_eq!(moved.doc.display_list(), still.doc.display_list());
}

#[test]
fn the_moment_an_animation_to_the_right_has_moved_its_element_so_far_is_known() {
    let sheet = "@keyframes away { to { transform: translateX(100%) } } \
                 @keyframes down { to { transform: translateY(100%) } } \
                 #a.away { animation: away .1s linear 20ms forwards } \
                 #b { transition: opacity .2s linear } #b.off { opacity: 0 } \
                 #b.down { animation: down .1s }";
    let mut page = Page::new("<div id='a'></div><div id='b'></div>", sheet);
    let a = page.id("a");
    let millis = |at: Duration| at.as_secs_f64().mul_add(1000.0, -(START as f64)).round();
    assert_eq!(page.doc.turned(a, 30.0), None, "nothing takes it away");
    page.set("a", "away");
    page.set("b", "off");
    page.at(1000);
    let left = |page: &Page| page.doc.turned(a, 30.0).unwrap();
    let turned = left(&page);
    let moments = [turned.began, turned.now, turned.ends].map(millis);
    assert_eq!((moments, turned.far), ([1020.0, 1050.0, 1120.0], 100.0));
    // Drawn then, it is there; and what began with it is as far on.
    page.at(1050);
    let moved = page.doc.computed(a).unwrap().transform.css();
    assert_eq!(
        (moved.as_str(), page.opacity("b")),
        ("translate(30%, 0px)", 0.75)
    );
    assert_eq!(left(&page), turned, "wherever the clock is");
    // Back where it began, and never quite there while a finger has it.
    assert_eq!(page.doc.turned(a, -5.0).unwrap().now, turned.began);
    let last = page.doc.turned(a, 500.0).unwrap();
    assert!(last.now < last.ends && millis(last.now) == millis(last.ends));
    page.at(1120);
    assert_eq!(page.doc.turned(a, 30.0), None, "over");
    page.set("b", "down");
    page.at(1200);
    assert_eq!(page.doc.turned(page.id("b"), 1.0), None, "not to the right");
}
