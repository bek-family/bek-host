//! What says already what it is set to is not changed by that: the page need
//! not be styled, laid out or drawn again.

use bek_dom::{Document, NodeId, ROOT};

fn page() -> (Document, impl Fn(&Document, &str) -> NodeId) {
    let mut page = Document::new();
    let markup = "<p id='said' class='a b'>Some <b>words</b></p><input id='field' value='first'>\
        <input id='tick' type='checkbox' checked><p id='empty'></p>";
    page.set_markup(ROOT, markup).unwrap().unwrap();
    (page, |page, id| page.element_by_id(id).unwrap())
}

#[test]
fn an_attribute_or_text_set_to_what_it_is_changes_nothing() {
    let (mut page, find) = page();
    let [said, field, tick, empty] = ["said", "field", "tick", "empty"].map(|id| find(&page, id));
    page.set_text(said, "Other words").unwrap();
    let words = page.node(said).unwrap().children[0];
    let before = page.generation();
    page.set_attribute(said, "class", "a b").unwrap();
    page.set_attribute(said, "ID", "said").unwrap();
    page.set_attribute(field, "value", "first").unwrap();
    page.set_attribute(tick, "checked", "").unwrap();
    page.remove_attribute(said, "hidden").unwrap();
    page.set_text(said, "Other words").unwrap();
    page.set_text(words, "Other words").unwrap();
    page.set_text(empty, "").unwrap();
    assert_eq!(page.generation(), before);
    assert_eq!(find(&page, "said"), said);
    page.set_attribute(said, "class", "a").unwrap();
    page.set_text(said, "Words").unwrap();
    page.set_text(said, "").unwrap();
    assert!(page.generation() > before);
    assert_eq!(page.node(said).unwrap().children, []);
}

#[test]
fn what_the_user_changed_is_set_back() {
    let (mut page, find) = page();
    let (field, tick) = (find(&page, "field"), find(&page, "tick"));
    page.type_text(field, "typed").unwrap();
    page.click(tick, 0.0, 0.0);
    let state = |page: &Document| {
        let [field, tick] = [field, tick].map(|id| page.node(id).unwrap().element().unwrap());
        (field.value.clone(), tick.checked)
    };
    assert_eq!(state(&page), ("typed".to_owned(), false));
    page.set_attribute(field, "value", "first").unwrap();
    page.set_attribute(tick, "checked", "").unwrap();
    assert_eq!(state(&page), ("first".to_owned(), true));
    page.click(tick, 0.0, 0.0);
    page.remove_attribute(tick, "checked").unwrap();
    page.remove_attribute(field, "value").unwrap();
    assert_eq!(state(&page), (String::new(), false));
}
