//! What the user does to a page — a press, the pointer, the focus — styles
//! again only what it changes: the same as all of it styled anew.

use bek_dom::css::Env;
use bek_dom::{Document, NodeId, ROOT};

const SHEET: &str = "
    body { font-size: 16px; color: #111; }
    body:active { --tone: #800; }
    .row { padding: 4px; color: var(--tone, #222); }
    .row:active { background: #eee; }
    .row:active b { color: #00f; font-size: 2em; }
    .row:hover + .row { border: 1px solid red; }
    .row:active ~ .later { opacity: 0.5; }
    .list:not(:hover) i { color: gray; }
    .list:focus-within { margin: 3px; }
    .field:focus { width: 80px; }
    .menu { display: none; }
    .row:active .menu { display: block; }
    #big:active { font-size: 30px; }
    span { font-size: 1.5rem; }
    button:active span { letter-spacing: 1px; }
";

const PAGE: &str = "
    <div class='list'>
      <div class='row' id='one'><b>One</b><i>1</i></div>
      <div class='row' id='two'><b>Two</b><i>2</i><p class='menu'>Shown <u>pressed</u></p></div>
      <div class='row later' id='three'><input class='field' id='field'></div>
    </div>
    <div class='list'><button id='button'><span>Go</span></button><p id='big'>Big <b>one</b></p></div>
";

fn page(sheet: &str) -> Document {
    let mut page = Document::new();
    page.add_stylesheet(sheet).unwrap();
    page.set_markup(ROOT, PAGE).unwrap().unwrap();
    page
}

fn env() -> Env {
    Env {
        width: 300.0,
        height: 600.0,
        ..Env::default()
    }
}

/// `page` as it is, styled by a document that was never styled before.
fn anew(sheet: &str, page: &Document) -> Vec<String> {
    let mut other = self::page(sheet);
    (other.pressed, other.hovered, other.focused) = (page.pressed, page.hovered, page.focused);
    said(&mut other)
}

/// Every styled element with its style, in order.
fn said(page: &mut Document) -> Vec<String> {
    let mut styles: Vec<_> = page.styles(&env()).iter().collect();
    styles.sort_by_key(|(id, _)| **id);
    styles
        .into_iter()
        .map(|(id, style)| {
            let mut style = style.clone();
            let mut vars: Vec<_> = style.vars.iter().map(|var| format!("{var:?}")).collect();
            vars.sort();
            style.vars = Default::default();
            format!("{id} {style:?} {vars:?}")
        })
        .collect()
}

#[test]
fn a_page_pressed_is_styled_as_one_never_styled_before() {
    for sheet in [
        SHEET.to_owned(),
        SHEET.replace("body:active", ".none:active"),
    ] {
        let mut page = page(&sheet);
        let ids = ["one", "two", "three", "field", "button", "big"];
        let mut places: Vec<Option<NodeId>> = vec![None];
        for id in ids {
            let element = page.element_by_id(id).unwrap();
            places.push(Some(element));
            places.push(page.node(element).unwrap().children.first().copied());
        }
        // Each after each, a third of them pressed, pointed at or in focus.
        for step in 0..places.len() * places.len() {
            let place = places[(step * 7 + step / places.len()) % places.len()];
            match step % 3 {
                0 => page.pressed = place,
                1 => page.hovered = place,
                _ => page.focused = place,
            }
            assert_eq!(
                said(&mut page),
                anew(&sheet, &page),
                "step {step}: {place:?}"
            );
        }
    }
}

#[test]
fn what_a_selector_found_follows_the_user_and_the_tree() {
    let mut page = page(SHEET);
    let one = page.element_by_id("one").unwrap();
    assert_eq!(page.query_all(ROOT, ".row").len(), 3);
    assert_eq!(page.query_all(ROOT, ".row:active"), []);
    page.pressed = Some(one);
    assert_eq!(page.query_all(ROOT, ".row:active"), [one]);
    assert_eq!(page.query_all(ROOT, ".row").len(), 3);
    page.set_attribute(one, "class", "").unwrap();
    assert_eq!(page.query_all(ROOT, ".row:active"), []);
    assert_eq!(page.query_all(ROOT, ".row").len(), 2);
}

#[test]
fn a_sheet_taken_away_styles_nothing_more() {
    let mut page = page("");
    let one = page.element_by_id("one").unwrap();
    let plain = page.styles(&env())[&one].clone();
    let (sheet, _) = page.add_stylesheet(".row { opacity: 0.25; }").unwrap();
    assert_eq!(page.styles(&env())[&one].opacity, 0.25);
    page.remove_stylesheet(sheet);
    assert_eq!(page.styles(&env())[&one], plain);
}
