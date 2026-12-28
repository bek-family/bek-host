//! An inline element with looks of its own among the words around it: code,
//! a word found, a mention.

use bek_dom::css::Env;
use bek_dom::layout::{Approx, Paragraph};
use bek_dom::paint::Item;
use bek_dom::{Document, NodeId, ROOT};

/// The paragraphs a page of `markup` draws.
fn drawn(markup: &str, sheet: &str) -> (Document, Vec<Paragraph>) {
    let mut page = Document::new();
    page.set_markup(ROOT, markup).unwrap().unwrap();
    page.add_stylesheet(sheet).unwrap();
    page.layout(&Env::default(), &Approx, &|_| None);
    let texts = page
        .display_list()
        .into_iter()
        .filter_map(|item| match item {
            Item::Text { paragraph, .. } => Some(paragraph),
            _ => None,
        });
    let texts = texts.collect();
    (page, texts)
}

fn only(page: &Document, name: &str) -> NodeId {
    page.query_all(ROOT, name)[0]
}

const CODE: &str = "code { background: #eee; padding: 1px 4px 2px; border-radius: 5px; \
     font-family: monospace; font-size: 13px }";

#[test]
fn code_in_a_line_has_its_ground_behind_it_and_room_at_its_sides() {
    let (page, texts) = drawn("<p><s>see <code>let <b>x</b></code> there</s></p>", CODE);
    let [text] = &texts[..] else {
        panic!("{texts:?}");
    };
    assert_eq!(text.text(), "see let x there", "the room is no letter");
    let [behind] = &text.boxes[..] else {
        panic!("{:?}", text.boxes);
    };
    assert_eq!(behind.node, only(&page, "code"));
    assert!(behind.begins && behind.ends);
    assert_eq!((behind.over, behind.under), (1.0, 2.0));
    assert_eq!((behind.radius, behind.font.mono), ([5.0; 4], true));
    let runs = &text.runs[behind.runs.clone()];
    let words: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
    assert_eq!(words, ["\u{A0}", "let ", "x", "\u{A0}"]);
    assert!(runs[0].is_room() && runs[3].is_room() && !runs[1].is_room());
    let struck: Vec<bool> = runs.iter().map(|run| run.font.decoration != 0).collect();
    assert_eq!(
        struck,
        [false, true, true, false],
        "the line through is the text's"
    );
}

#[test]
fn room_at_its_sides_makes_a_line_wider_and_a_space_before_its_end_goes() {
    let wide = |markup: &str| {
        let row = format!("<div style='display:flex'><p id='it'>{markup}</p></div>");
        let mut page = Document::new();
        page.set_markup(ROOT, &row).unwrap().unwrap();
        page.add_stylesheet(CODE).unwrap();
        let layout = page.layout(&Env::default(), &Approx, &|_| None).clone();
        layout.rect_of(only(&page, "#it")).unwrap().w
    };
    let bare = "<code style='padding: 0'>ab</code>";
    assert!((wide("<code>ab</code>") - wide(bare) - 8.0).abs() <= 1.0);
    assert_eq!(wide("<code>ab </code>"), wide("<code>ab</code>"));
}

#[test]
fn an_element_parted_by_a_box_in_it_begins_before_it_and_ends_after() {
    let markup = "<p><mark>one <img> two</mark></p>";
    let (_, texts) = drawn(
        markup,
        "mark { background: #fe0 } img { width: 9px; height: 9px }",
    );
    let parts: Vec<(bool, bool)> = texts
        .iter()
        .flat_map(|text| text.boxes.iter().map(|part| (part.begins, part.ends)))
        .collect();
    assert_eq!(parts, [(true, false), (false, true)]);
}

#[test]
fn a_ground_put_on_later_needs_no_other_layout() {
    let (mut page, texts) = drawn("<p>a <i>word</i></p>", ".found { background: #fe0 }");
    assert!(
        texts[0].boxes.is_empty(),
        "with nothing behind it there is nothing to paint"
    );
    let word = only(&page, "i");
    page.set_attribute(word, "class", "found").unwrap();
    page.layout(&Env::default(), &Approx, &|_| None);
    let behind = page.display_list().into_iter().find_map(|item| match item {
        Item::Text { paragraph, .. } => paragraph.boxes.first().cloned(),
        _ => None,
    });
    assert_eq!(behind.map(|behind| behind.node), Some(word));
}
