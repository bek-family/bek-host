//! A text field as it is given to who draws it.

use bek_dom::css::Env;
use bek_dom::layout::Approx;
use bek_dom::paint::Item;
use bek_dom::{Document, ROOT};

/// The colour of the hint of the one field on a page of that sheet.
fn hint(sheet: &str) -> String {
    let mut doc = Document::new();
    let markup = "<div><input placeholder='Name'></div>";
    doc.set_markup(ROOT, markup).unwrap().unwrap();
    doc.add_stylesheet(sheet).unwrap();
    doc.layout(&Env::default(), &Approx, &|_| None);
    let list = doc.display_list();
    let hints = list.iter().find_map(|item| match item {
        Item::Field { hint, .. } => Some(hint.css()),
        _ => None,
    });
    hints.unwrap()
}

#[test]
fn a_hint_is_its_text_at_half_or_the_colour_its_app_says() {
    let own = hint("input { color: #102030 }");
    assert_eq!(own, bek_dom::values::Color([0x10, 0x20, 0x30, 0x80]).css());
    let said = "div { --bek-hint: #808384 } input { color: #102030 }";
    assert_eq!(hint(said), "#808384");
}
