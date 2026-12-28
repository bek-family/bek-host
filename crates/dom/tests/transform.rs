//! An element drawn elsewhere than it is laid out, larger or turned
//! (`transform`): where it is painted, and where a finger finds it.

use bek_dom::css::Env;
use bek_dom::layout::{Approx, Rect};
use bek_dom::paint::Item;
use bek_dom::{Document, NodeId, ROOT};

fn page(markup: &str, sheet: &str) -> Document {
    let mut page = Document::new();
    page.set_markup(ROOT, markup).unwrap().unwrap();
    page.add_stylesheet("body { margin: 0 }").unwrap();
    page.add_stylesheet(sheet).unwrap();
    page.set_scroll_root(true);
    page.layout(&Env::default(), &Approx, &|_| None);
    page
}

fn id(page: &Document, name: &str) -> NodeId {
    page.element_by_id(name).unwrap()
}

fn seen(page: &Document, name: &str) -> (f32, f32, f32, f32) {
    let Rect { x, y, w, h } = page.seen_at(id(page, name)).unwrap();
    let whole = |v: f32| (v * 100.0).round() / 100.0;
    (whole(x), whole(y), whole(w), whole(h))
}

fn hit(page: &Document, at: (f32, f32)) -> Option<NodeId> {
    page.hit(&Approx, at.0, at.1)
}

const TWO: &str = "<div id='a'></div><div id='b'><i id='dot'></i></div>";
const BOXES: &str = "div { width: 100px; height: 40px; background: #eee } \
                     #dot { display: block; width: 10px; height: 10px; background: #f00 } ";

#[test]
fn what_is_moved_is_painted_and_found_there_and_leaves_the_rest_where_it_was() {
    let page = page(
        TWO,
        &format!("{BOXES} #a {{ transform: translate(50%, 60px) }}"),
    );
    assert_eq!(seen(&page, "a"), (50.0, 60.0, 100.0, 40.0));
    assert_eq!(seen(&page, "b"), (0.0, 40.0, 100.0, 40.0));
    let fills = page
        .display_list()
        .into_iter()
        .filter_map(|item| match item {
            Item::Fill { rect, .. } => Some((rect.x, rect.y)),
            _ => None,
        });
    let fills: Vec<_> = fills.collect();
    assert_eq!(
        fills,
        [(50.0, 60.0), (0.0, 40.0), (0.0, 40.0)],
        "no layer is needed"
    );
    assert_eq!(hit(&page, (10.0, 10.0)), Some(ROOT), "where it was");
    assert_eq!(hit(&page, (120.0, 90.0)), Some(id(&page, "a")));
}

#[test]
fn what_is_made_larger_is_one_layer_and_found_as_large_as_it_is_drawn() {
    let page = page(
        TWO,
        &format!("{BOXES} #b {{ transform: scale(2); opacity: .5 }}"),
    );
    let list = page.display_list();
    let layer = list.iter().find_map(|item| match item {
        Item::Layer {
            rect,
            opacity,
            items,
            ..
        } => Some((*rect, *opacity, items.clone())),
        _ => None,
    });
    let (rect, opacity, items) = layer.unwrap();
    assert_eq!((rect.x, rect.y, opacity), (0.0, 40.0, 0.5));
    let Item::Fill { rect, color, .. } = &items[0] else {
        panic!("{items:?}")
    };
    assert_eq!(
        (rect.x, rect.y, rect.w),
        (0.0, 0.0, 100.0),
        "from its own corner"
    );
    assert_eq!(color.0[3], 255, "faded once, as a whole");
    assert_eq!(seen(&page, "b"), (-50.0, 20.0, 200.0, 80.0));
    assert_eq!(seen(&page, "dot"), (-50.0, 20.0, 20.0, 20.0));
    assert_eq!(
        hit(&page, (140.0, 30.0)),
        Some(id(&page, "b")),
        "over the first"
    );
    // Its dot's lower right.
    let page = self::page(
        TWO,
        &format!("{BOXES} #b {{ transform: scale(2); transform-origin: 0 0 }}"),
    );
    assert_eq!(hit(&page, (15.0, 55.0)), Some(id(&page, "dot")));
    assert_eq!(hit(&page, (25.0, 55.0)), Some(id(&page, "b")));
}

#[test]
fn what_is_turned_is_found_where_its_corners_went() {
    let sheet = format!("{BOXES} #b {{ transform: rotate(90deg) }}");
    let page = page(TWO, &sheet);
    assert_eq!(seen(&page, "b"), (30.0, 10.0, 40.0, 100.0));
    assert_eq!(seen(&page, "dot"), (60.0, 10.0, 10.0, 10.0));
    assert_eq!(hit(&page, (65.0, 15.0)), Some(id(&page, "dot")));
    assert_eq!(hit(&page, (35.0, 105.0)), Some(id(&page, "b")));
    assert_eq!(hit(&page, (5.0, 50.0)), Some(ROOT), "where it was");
}

#[test]
fn what_is_scaled_to_nothing_is_neither_painted_nor_found() {
    let page = page(TWO, &format!("{BOXES} #b {{ transform: scale(0) }}"));
    assert!(!page
        .display_list()
        .iter()
        .any(|item| matches!(item, Item::Layer { .. })));
    assert_eq!(hit(&page, (50.0, 60.0)), Some(ROOT));
}

#[test]
fn a_list_in_a_layer_scrolls_and_clips_there_and_what_is_fixed_goes_with_it() {
    let rows: String = (0..20).map(|n| format!("<p id='r{n}'></p>")).collect();
    let markup = format!("<div id='sheet'><div id='list'>{rows}</div><b id='bar'></b></div>");
    let sheet = "#sheet { width: 200px; height: 200px; margin-top: 100px; \
                          transform: scale(.5); transform-origin: 0 0 } \
                 #list { height: 100px; overflow-y: auto } p { height: 40px; margin: 0 } \
                 #bar { position: fixed; left: 0; top: 150px; width: 200px; height: 20px }";
    let mut page = page(&markup, sheet);
    let list = id(&page, "list");
    page.scroll.insert(list, (0.0, 40.0));
    assert_eq!(seen(&page, "r2"), (0.0, 120.0, 100.0, 20.0));
    assert_eq!(hit(&page, (50.0, 105.0)), Some(id(&page, "r1")));
    assert_eq!(
        hit(&page, (50.0, 155.0)),
        Some(id(&page, "sheet")),
        "past the list's end"
    );
    assert!(
        page.scroll_at(50.0, 120.0, 0.0, 10.0),
        "scrolled where it is drawn"
    );
    assert!(!page.scroll_at(50.0, 170.0, 0.0, 10.0));
    let bar = seen(&page, "bar");
    assert_eq!(
        (bar.0, bar.2),
        (0.0, 100.0),
        "half as wide, as all in the layer"
    );
    assert_eq!(
        hit(&page, (bar.0 + 1.0, bar.1 + 1.0)),
        Some(id(&page, "bar"))
    );
}
