//! An element kept in sight as what it is in scrolls: a day's date over its
//! messages, a letter over its names.

use bek_dom::css::Env;
use bek_dom::layout::{Approx, Rect};
use bek_dom::paint::Item;
use bek_dom::{Document, NodeId, ROOT};

/// A list 200 high of three days, each a date 20 high and 280 of messages,
/// 10 apart.
fn list(sheet: &str) -> Document {
    let day = |n: u32| {
        format!("<section id='s{n}'><b id='d{n}'>{n}</b><p id='m{n}'>message</p></section>")
    };
    let mut page = Document::new();
    let markup = format!("<div id='list'>{}{}{}</div>", day(1), day(2), day(3));
    page.set_markup(ROOT, &markup).unwrap().unwrap();
    let own = "body, p { margin: 0 } #list { height: 200px; width: 100px; overflow-y: auto } \
               section { margin-bottom: 10px } p { height: 280px } \
               b { display: block; height: 20px; background: #eee; position: sticky; top: 4px }";
    page.add_stylesheet(own).unwrap();
    page.add_stylesheet(sheet).unwrap();
    lay_out(&mut page);
    page
}

fn lay_out(page: &mut Document) {
    page.layout(&Env::default(), &Approx, &|_| None);
}

fn id(page: &Document, name: &str) -> NodeId {
    page.element_by_id(name).unwrap()
}

/// How far down the page `name` is drawn, with the list scrolled by `down`.
fn drawn(page: &mut Document, name: &str, down: f32) -> f32 {
    let (list, it) = (id(page, "list"), id(page, name));
    page.scroll.insert(list, (0.0, down));
    let seen = page.seen_at(it).unwrap();
    // As it is painted, too.
    let grounds = page
        .display_list()
        .into_iter()
        .filter_map(|item| match item {
            Item::Fill { rect, .. } => Some(rect.y),
            _ => None,
        });
    let which = usize::from(name.as_bytes()[1] - b'1');
    assert_eq!(grounds.collect::<Vec<f32>>()[which], seen.y);
    seen.y
}

#[test]
fn a_date_stays_at_the_top_while_its_day_is_seen_and_goes_out_with_it() {
    let mut page = list("");
    assert_eq!(
        drawn(&mut page, "d1", 0.0),
        4.0,
        "kept from the top as it is asked"
    );
    assert_eq!(drawn(&mut page, "d1", 150.0), 4.0);
    assert_eq!(drawn(&mut page, "d1", 276.0), 4.0, "as far as its day goes");
    assert_eq!(
        drawn(&mut page, "d1", 290.0),
        -10.0,
        "pushed out by its day's end"
    );
    assert_eq!(
        drawn(&mut page, "d2", 290.0),
        20.0,
        "the next one comes in its place"
    );
    assert_eq!(drawn(&mut page, "d2", 310.0), 4.0);
    assert_eq!(
        drawn(&mut page, "d2", 200.0),
        110.0,
        "and before, it is in its own"
    );
}

#[test]
fn it_takes_its_own_room_and_moves_nothing_else() {
    let page = list("");
    let bare = list("b { position: static }");
    for name in ["d1", "m1", "d2", "m3"] {
        let of = |page: &Document| page.last_layout().unwrap().rect_of(id(page, name));
        assert_eq!(of(&page), of(&bare), "{name}");
    }
}

#[test]
fn a_tap_finds_it_where_it_is_drawn_over_what_is_scrolled_under_it() {
    let mut page = list("");
    let (list, date) = (id(&page, "list"), id(&page, "d1"));
    page.scroll.insert(list, (0.0, 150.0));
    assert_eq!(page.hit(&Approx, 50.0, 10.0), Some(date));
    assert_ne!(page.hit(&Approx, 50.0, 40.0), Some(date));
}

#[test]
fn it_is_kept_within_the_padding_of_what_scrolls_it_and_from_its_foot_too() {
    let mut page = list("#list { padding: 10px 0 }");
    assert_eq!(drawn(&mut page, "d1", 150.0), 14.0);
    let mut page = list(
        "b { top: auto; bottom: 0 } section { display: flex; \
                         flex-direction: column-reverse }",
    );
    assert_eq!(
        drawn(&mut page, "d1", 0.0),
        180.0,
        "a foot in sight before its day's end is"
    );
    assert_eq!(drawn(&mut page, "d1", 110.0), 170.0, "in its place");
}

#[test]
fn on_a_page_that_scrolls_it_is_kept_at_the_pages_top() {
    let mut page = Document::new();
    page.set_scroll_root(true);
    let markup = "<div id='tall'><b id='bar'>Bar</b></div>";
    page.set_markup(ROOT, markup).unwrap().unwrap();
    let sheet = "body { margin: 0; padding: 0 } #tall { height: 5000px; padding-top: 50px } \
                 b { display: block; height: 20px; position: sticky; top: 0 }";
    page.add_stylesheet(sheet).unwrap();
    lay_out(&mut page);
    let bar = id(&page, "bar");
    let at = |page: &mut Document, down: f32| {
        page.scroll.insert(ROOT, (0.0, down));
        page.seen_at(bar).map(|Rect { y, .. }| y)
    };
    assert_eq!(at(&mut page, 30.0), Some(20.0));
    assert_eq!(at(&mut page, 700.0), Some(0.0));
}
