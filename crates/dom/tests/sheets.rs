//! Bek UI's sheet over the page's foot: as tall as what it holds, and where
//! that is more than the page, as tall as the page, scrolled in itself.

use bek_dom::css::Env;
use bek_dom::layout::{Approx, Rect};
use bek_dom::{Document, NodeId, ROOT};

/// The page's height, as `Env::default()` has it.
fn page_height() -> f32 {
    Env::default().height
}

/// A sheet with `rows` rows of 50 pixels, and where it is.
fn sheet(rows: usize) -> (Document, NodeId, Rect) {
    let mut page = Document::new();
    let row = "<div style='height: 50px'>row</div>";
    page.set_markup(ROOT, &format!("<x-sheet>{}</x-sheet>", row.repeat(rows)))
        .unwrap()
        .unwrap();
    let sheet = page.query_all(ROOT, "x-sheet")[0];
    let layout = page.layout(&Env::default(), &Approx, &|_| None);
    let rect = layout.rect_of(sheet).unwrap();
    (page, sheet, rect)
}

#[test]
fn a_sheet_is_as_tall_as_its_rows() {
    let (page, sheet, rect) = sheet(3);
    assert_eq!(rect.h, 10.0 + 3.0 * 50.0 + 2.0 * 4.0 + 20.0);
    assert_eq!(rect.y + rect.h, page_height() - 8.0, "at the page's foot");
    assert_eq!(page.max_scroll(sheet).1, 0.0);
}

#[test]
fn a_sheet_longer_than_the_page_scrolls_in_itself() {
    let (mut page, sheet, rect) = sheet(40);
    assert_eq!((rect.y, rect.h), (8.0, page_height() - 16.0));
    let more = page.max_scroll(sheet).1;
    assert!(
        (more - (30.0 + 40.0 * 54.0 - 4.0 - rect.h)).abs() < 1.0,
        "{more}"
    );
    let middle = (rect.x + 40.0, rect.y + rect.h / 2.0);
    assert!(
        page.scroll_at(middle.0, middle.1, 0.0, 200.0),
        "a finger on it moves its rows"
    );
}
