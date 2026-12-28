//! A text area of `field-sizing: content`: as tall as what it holds, or says
//! while it holds nothing, and another height as soon as that is another.

use bek_dom::css::Env;
use bek_dom::layout::Approx;
use bek_dom::{Document, NodeId, ROOT};

const SHEET: &str = "
    textarea {
        width: 200px; min-height: 0; padding: 0; border: none; line-height: 20px;
        field-sizing: content;
    }
    .fixed { field-sizing: fixed; }
";

/// How tall the text area is as `page` is now.
fn height(page: &mut Document) -> f32 {
    let id = area(page);
    let layout = page.layout(&Env::default(), &Approx, &|_| None);
    layout.rect_of(id).expect("it is shown").h
}

fn area(page: &Document) -> NodeId {
    page.query_all(ROOT, "textarea")[0]
}

fn page(markup: &str) -> Document {
    let mut page = Document::new();
    page.add_stylesheet(SHEET).unwrap();
    page.set_markup(ROOT, markup).unwrap().unwrap();
    page
}

#[test]
fn a_text_area_grows_with_its_lines_and_shrinks_again() {
    let mut page = page("<textarea></textarea>");
    let id = area(&page);
    assert_eq!(height(&mut page), 20.0, "a line, though it holds nothing");
    page.type_text(id, "One\nTwo\nThree").unwrap();
    assert_eq!(height(&mut page), 60.0);
    page.type_text(id, "One\n").unwrap();
    assert_eq!(height(&mut page), 40.0, "the line just begun too");
    page.type_text(id, &"word ".repeat(30)).unwrap();
    assert!(height(&mut page) > 40.0, "lines too long are wrapped");
    page.set_attribute(id, "value", "One").unwrap();
    assert_eq!(height(&mut page), 20.0);
}

#[test]
fn one_of_a_fixed_size_stays_as_tall_as_its_rows() {
    let mut page = page("<textarea class='fixed' rows='2'></textarea>");
    let id = area(&page);
    page.type_text(id, "One\nTwo\nThree").unwrap();
    assert_eq!(height(&mut page), 40.0);
}
