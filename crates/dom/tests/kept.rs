//! What is kept of a page between its changes — its styles, its layout, what
//! its selectors found — is what a page never looked at before would have,
//! whatever was changed of it, shown or not.

use std::cell::Cell;

use bek_dom::css::Env;
use bek_dom::layout::{Approx, Fonts, Paragraph};
use bek_dom::{Document, NodeId, ROOT};

const SHEET: &str = "
    .page { padding: 4px; }
    .page.gone, .gone { display: none; }
    p:empty { height: 9px; background: red; }
    .row:first-child { margin-top: 6px; }
    .row.on + .row { color: blue; padding-left: 8px; }
    .row[data-wide] { width: 200px; }
    .page.gone ~ .page { border: 1px solid; }
    :active { opacity: 0.5; }
    .page:focus-within { padding: 5px; }
    .row:hover { background: green; }
";

const PAGE: &str = "
    <div class='page' id='a'>
      <p class='row' id='a1'>One</p><p class='row' id='a2'>Two <b id='a3'>and</b></p>
      <select id='s'><optgroup label='Of'><option id='o1' value='x'>Ex</option></optgroup>
        <option id='o2' value='y'>Why</option></select>
    </div>
    <div class='page gone' id='b'>
      <p class='row' id='b1'>Three</p><p class='row gone' id='b2'></p><p class='row' id='b3'>Four</p>
    </div>
";

const IDS: [&str; 11] = [
    "a", "a1", "a2", "a3", "s", "o1", "o2", "b", "b1", "b2", "b3",
];

/// The next of a row of numbers that look like chance, the same every time.
fn next(seed: &mut u32, below: usize) -> usize {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 16) as usize % below
}

/// One change of the page, of a kind and in a place by chance.
fn change(page: &mut Document, seed: &mut u32) {
    let ids = page.query_all(ROOT, "[id]");
    let any = ids[next(seed, ids.len())];
    let words = ["", "Word", "Some more words than there were"][next(seed, 3)];
    match next(seed, 9) {
        0 | 1 => page.set_text(any, words).unwrap(),
        2 => {
            let on = next(seed, 2) == 0;
            page.toggle_class(any, "gone", on).unwrap();
        }
        3 => page.toggle_class(any, "on", next(seed, 2) == 0).unwrap(),
        4 => page.set_attribute(any, "data-wide", words).unwrap(),
        5 => page.remove_attribute(any, "data-wide").unwrap(),
        6 => {
            let row = page.create_element("p").unwrap();
            page.set_attribute(row, "class", "row").unwrap();
            page.set_text(row, words).unwrap();
            page.append_child(any, row).unwrap();
        }
        7 => {
            let into = ids[next(seed, ids.len())];
            let before = page.node(into).unwrap().children.first().copied();
            page.insert_before(into, any, before).unwrap();
        }
        _ => {
            let any = (next(seed, 2) == 0).then_some(any);
            match next(seed, 3) {
                0 => page.pressed = any,
                1 => page.hovered = any,
                _ => page.focused = any,
            }
        }
    }
}

/// Fonts that count how often they are asked to measure.
#[derive(Default)]
struct Counting(Cell<usize>);

impl Fonts for Counting {
    fn measure(&self, p: &Paragraph, width: Option<f32>) -> (f32, f32) {
        self.0.set(self.0.get() + 1);
        Approx.measure(p, width)
    }

    fn min_width(&self, p: &Paragraph) -> f32 {
        Approx.min_width(p)
    }

    fn run_at(&self, p: &Paragraph, width: f32, x: f32, y: f32) -> Option<usize> {
        Approx.run_at(p, width, x, y)
    }
}

/// What the page shows, and what some selectors find in it.
fn seen(page: &mut Document) -> (String, Vec<Vec<NodeId>>) {
    seen_by(page, &Approx)
}

fn seen_by(page: &mut Document, fonts: &dyn Fonts) -> (String, Vec<Vec<NodeId>>) {
    let env = Env {
        width: 320.0,
        height: 640.0,
        ..Env::default()
    };
    page.layout(&env, fonts, &|_| None);
    let drawn = page
        .display_list()
        .iter()
        .map(|i| format!("{i:?}\n"))
        .collect();
    let selectors = [
        ".row",
        "p:empty",
        ".gone .row",
        "[data-wide]",
        ".row:active",
    ];
    (drawn, selectors.map(|s| page.query_all(ROOT, s)).to_vec())
}

fn page() -> Document {
    let mut page = Document::new();
    page.add_stylesheet(SHEET).unwrap();
    page.set_markup(ROOT, PAGE).unwrap().unwrap();
    page
}

#[test]
fn a_page_changed_is_as_one_first_looked_at_now() {
    for first in 0..60 {
        let mut page = page();
        assert!(IDS.iter().all(|id| page.element_by_id(id).is_some()));
        seen(&mut page);
        let mut seed = first;
        let steps = 40;
        for step in 1..=steps {
            change(&mut page, &mut seed);
            // Not looked at after every change: some come together.
            if step % 3 == 1 {
                continue;
            }
            let mut other = self::page();
            let mut again = first;
            (0..step).for_each(|_| change(&mut other, &mut again));
            assert_eq!(
                seen(&mut page),
                seen(&mut other),
                "from {first}, step {step}"
            );
        }
    }
}

#[test]
fn what_is_out_of_sight_changes_with_the_layout_left_standing() {
    let mut page = page();
    let shown = seen(&mut page).0;
    let [b1, b3] = ["b1", "b3"].map(|id| page.element_by_id(id).unwrap());
    page.set_text(b1, "Another").unwrap();
    page.set_attribute(b3, "class", "row on").unwrap();
    page.set_markup(b3, "<b>Bold</b>").unwrap().unwrap();
    let fonts = Counting::default();
    assert_eq!(seen_by(&mut page, &fonts).0, shown);
    assert_eq!(fonts.0.get(), 0, "it was laid out again");
    let b = page.element_by_id("b").unwrap();
    page.toggle_class(b, "gone", false).unwrap();
    let shown = seen(&mut page).0;
    assert!(
        shown.contains("Another") && shown.contains("Bold"),
        "{shown}"
    );
}
