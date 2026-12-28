//! What a host looks at in every frame, an element is told once: as it
//! begins to be so, and as it ends.

use bek_dom::{Document, NodeId, MAX_EVENTS, ROOT};

fn page() -> (Document, NodeId) {
    let mut page = Document::new();
    page.set_markup(ROOT, "<div id='list'><p id='one'>One</p></div>")
        .unwrap()
        .unwrap();
    let list = page.element_by_id("list").unwrap();
    page.listen(list, "end").unwrap();
    (page, list)
}

fn said(page: &mut Document) -> Vec<String> {
    let events = page.take_events().into_iter();
    events.map(|e| format!("{} {}", e.kind, e.value)).collect()
}

#[test]
fn an_element_is_told_when_it_is_otherwise_than_it_was_told() {
    let (mut page, list) = page();
    page.tell("end", list, true);
    page.tell("end", list, true);
    assert_eq!(said(&mut page), ["end true"]);
    page.tell("end", list, false);
    page.tell("end", list, true);
    assert_eq!(said(&mut page), ["end false", "end true"]);
    assert_eq!(page.told("end", list), Some(true));
}

#[test]
fn only_what_listens_itself_is_told_and_anew_when_it_listens_again() {
    let (mut page, list) = page();
    let one = page.element_by_id("one").unwrap();
    page.tell("end", one, true);
    assert_eq!(
        said(&mut page).len(),
        0,
        "the list listens, not what is in it"
    );
    page.tell("end", list, true);
    page.unlisten(list, "end").unwrap();
    page.listen(list, "end").unwrap();
    page.tell("end", list, true);
    assert_eq!(said(&mut page).len(), 2);
    page.release(list);
    assert_eq!(page.told("end", list), None);
}

#[test]
fn what_there_is_no_room_to_say_is_said_later() {
    let (mut page, list) = page();
    page.listen(list, "point").unwrap();
    for _ in 0..MAX_EVENTS {
        page.dispatch("point", list, "", 0.0, 0.0);
    }
    page.tell("end", list, true);
    assert_eq!(said(&mut page).len(), MAX_EVENTS);
    page.tell("end", list, true);
    assert_eq!(said(&mut page), ["end true"]);
}
