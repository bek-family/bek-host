//! What a finger scrolls is what is under it, and not what lies under that.

use bek_dom::css::Env;
use bek_dom::layout::Approx;
use bek_dom::{Document, NodeId, ROOT};

/// An element of that style in `parent`.
fn put(page: &mut Document, parent: NodeId, style: &str) -> NodeId {
    let element = page.create_element("div").expect("an element");
    page.set_attribute(element, "style", style)
        .expect("its style");
    page.append_child(parent, element).expect("it in its place");
    element
}

/// A page 200 wide and 400 high of a list as large as it, longer than it.
fn with_list() -> (Document, NodeId) {
    let mut page = Document::new();
    let list = put(&mut page, ROOT, "height:400px; overflow-y:auto");
    put(&mut page, list, "height:2000px");
    (page, list)
}

/// A finger at that height scrolls by 50: whether anything did, and how far
/// down `list` then is.
fn scrolled(page: &mut Document, list: NodeId, y: f32) -> (bool, f32) {
    let env = Env {
        width: 200.0,
        height: 400.0,
        ..Env::default()
    };
    page.layout(&env, &Approx, &|_| None);
    let did = page.scroll_at(100.0, y, 0.0, 50.0);
    (did, page.scroll.get(&list).map_or(0.0, |to| to.1))
}

#[test]
fn a_list_under_a_sheet_is_not_scrolled_by_a_finger_on_the_sheet() {
    let (mut page, list) = with_list();
    let sheet = "position:absolute; left:0; top:200px; width:200px; height:200px; overflow-y:auto";
    let sheet = put(&mut page, ROOT, sheet);
    put(&mut page, sheet, "height:230px");
    assert_eq!(
        scrolled(&mut page, list, 300.0),
        (true, 0.0),
        "the sheet itself"
    );
    assert_eq!(page.scroll.get(&sheet).map(|to| to.1), Some(30.0));
    assert_eq!(
        scrolled(&mut page, list, 300.0),
        (false, 0.0),
        "at its end, nothing"
    );
    assert_eq!(
        scrolled(&mut page, list, 100.0),
        (true, 50.0),
        "beside it, the list"
    );
}

#[test]
fn a_finger_on_what_is_fixed_in_a_list_does_not_scroll_the_list() {
    let (mut page, list) = with_list();
    let bar = "position:fixed; left:0; top:350px; width:200px; height:50px";
    put(&mut page, list, bar);
    assert_eq!(scrolled(&mut page, list, 370.0), (false, 0.0));
    assert_eq!(scrolled(&mut page, list, 300.0), (true, 50.0));
}

#[test]
fn a_list_in_a_list_that_can_go_no_further_scrolls_the_one_around() {
    let (mut page, list) = with_list();
    let inner = page.create_element("div").expect("an element");
    let style = "height:100px; overflow-y:auto";
    page.set_attribute(inner, "style", style)
        .expect("its style");
    let first = page.children(list)[0];
    page.append_child(first, inner).expect("it in the list");
    put(&mut page, inner, "height:120px");
    assert_eq!(scrolled(&mut page, list, 50.0), (true, 0.0), "itself first");
    assert_eq!(scrolled(&mut page, list, 50.0), (true, 50.0));
}

#[test]
fn a_border_of_a_part_of_a_pixel_is_as_wide_on_every_side() {
    let mut page = Document::new();
    let style = "margin:7px 9px; height:30.4px; border:1.5px solid black; border-radius:8px";
    let field = put(&mut page, ROOT, style);
    let env = Env {
        width: 200.0,
        height: 400.0,
        ..Env::default()
    };
    let layout = page.layout(&env, &Approx, &|_| None);
    let placed = &layout.boxes[layout.by_node[&field]];
    assert_eq!(placed.border, [1.5; 4]);
}
