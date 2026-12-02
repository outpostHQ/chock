//! The copies of a tree as one page with no script and nothing to fetch.

use std::fmt::Write as _;

use super::Tree;
use super::report::{At, Report, Row};

/// How many lines of a place the page shows, and of how many places in a group.
const LINES: usize = 60;
const PLACES: usize = 4;

const STYLE: &str = "\
:root{color-scheme:light dark}\
body{font:15px/1.5 system-ui,sans-serif;max-width:76rem;margin:2rem auto;padding:0 1rem}\
h1{font-size:1.4rem}h2{font-size:1rem;margin:2rem 0 .4rem}\
.places{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(26rem,100%),1fr));gap:.8rem}\
figure{margin:0;min-width:0}figcaption{font:12px ui-monospace,monospace;overflow-wrap:anywhere}\
pre{margin:.2rem 0 0;padding:.6rem;overflow-x:auto;font:12px/1.45 ui-monospace,monospace;\
background:color-mix(in srgb,currentColor 7%,transparent)}\
table{border-collapse:collapse}td{padding:.1rem .8rem .1rem 0;vertical-align:top}";

/// One HTML file that shows each group of a report beside its code.
pub(crate) fn page(tree: &Tree, report: &Report) -> String {
    let mut out = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <title>Copied code</title><style>{STYLE}</style></head><body>\n<h1>Copied code</h1>\n"
    );
    let _ = writeln!(out, "<p>{}</p>", text(report.render().lines().next()));
    for row in &report.rows {
        out.push_str(&section(tree, row));
    }
    out.push_str("</body></html>\n");
    out
}

/// One group: its likeness, its plan, its parameters and its places.
fn section(tree: &Tree, row: &Row) -> String {
    let (likeness, count, lines) = (row.likeness, row.places.len(), row.removable_lines);
    let head = format!("{likeness}, {count} places, {lines} removable lines");
    let plan = row.plan.as_deref().map(escaped);
    let plan = plan.map_or_else(String::new, |plan| format!("<p>{plan}</p>\n"));
    let (table, shown) = (table(row), figures(tree, row));
    format!("<section><h2>{head}</h2>\n{plan}{table}{shown}</section>\n")
}

/// The values that become parameters, with what each place has for them.
fn table(row: &Row) -> String {
    let cell = |said: &str| format!("<td><code>{}</code></td>", escaped(said));
    let mut rows = String::new();
    for parameter in &row.parameters {
        let others = parameter.others.join(" | ");
        let _ = writeln!(rows, "<tr>{}{}</tr>", cell(&parameter.value), cell(&others));
    }
    let table = (!rows.is_empty()).then(|| format!("<table>{rows}</table>"));
    table.unwrap_or_default()
}

/// The code of the first places of a group, and the names of the rest.
fn figures(tree: &Tree, row: &Row) -> String {
    let figure = |place: &At| {
        let said = format!("<figcaption>{}</figcaption>", escaped(&place.said()));
        format!("<figure>{said}<pre>{}</pre></figure>", code(tree, place))
    };
    let name = |place: &At| format!("<div><code>{}</code></div>\n", escaped(&place.said()));
    let shown: String = row.places.iter().take(PLACES).map(figure).collect();
    let rest: String = row.places.iter().skip(PLACES).map(name).collect();
    format!("<div class=\"places\">{shown}</div>{rest}")
}

/// The lines of a place, at most `LINES` of them, as text in the page.
fn code(tree: &Tree, place: &At) -> String {
    let file = tree.files.iter().find(|file| file.shown == place.file);
    let count = (place.line..=place.end_line).count();
    let before = (1..place.line).count();
    let lines = file.map_or("", |file| &file.source).lines().skip(before);
    let more = count.saturating_sub(LINES);
    let shown = lines.take(count.min(LINES)).flat_map(|line| [line, "\n"]);
    let more = (more > 0).then(|| format!("… {more} more lines\n"));
    escaped(&shown.chain(more.as_deref()).collect::<String>())
}

fn text(line: Option<&str>) -> String {
    escaped(line.unwrap_or_default())
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::super::asked::Asked;
    use super::super::samples::{COPY, paired};
    use super::*;

    fn shown(files: &[(&str, &str)]) -> String {
        let (tree, pairs) = paired(files);
        page(
            &tree,
            &Report::of(&tree, &pairs, &Asked::read(&[]).unwrap(), None),
        )
    }

    #[test]
    fn a_page_has_each_group_with_its_code_side_by_side() {
        let other = format!("one();\n{}", COPY.replace("limit", "most"));
        let page = shown(&[("a.rs", COPY), ("b.rs", &other)]);
        for part in [
            "<!doctype html>\n<html lang=\"en\">",
            "<p>chock copies: 10 of 11 code line(s) (90.9%) are copied, in 1 group(s); 2 file(s) read, 0 left out</p>",
            "<h2>renamed, 2 places, 5 removable lines</h2>",
            "<p>keep one; 1 value becomes a parameter</p>",
            "<table><tr><td><code>limit</code></td><td><code>most</code></td></tr>\n</table>",
            "<figcaption>a.rs:1-5</figcaption><pre>let total = add(price, tax);\n",
            "<figcaption>b.rs:2-6</figcaption><pre>let total = add(price, tax);\n",
            "return store.close(total);\n</pre></figure></div></section>\n</body></html>\n",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("one();"), "only the lines of a place");
        assert!(!page.contains("more lines"));
    }

    /// What the code says is text in the page, and never a part of it.
    #[test]
    fn the_code_of_a_tree_is_never_markup() {
        let evil = COPY.replace("\"paid\"", "\"</pre><script>alert('&')</script>\"");
        let page = shown(&[("a<b>.rs", &evil), ("b.rs", &evil)]);
        assert!(
            !page.contains("<script") && !page.contains("a<b>"),
            "{page}"
        );
        let safe = "&quot;&lt;/pre&gt;&lt;script&gt;alert('&amp;')&lt;/script&gt;&quot;";
        assert!(
            page.contains(safe) && page.contains("a&lt;b&gt;.rs:1-5"),
            "{page}"
        );
        let other = COPY.replace("limit", "most").replace("\"paid\"", "\"<i>\"");
        let page = shown(&[("a.rs", COPY), ("b.rs", &other)]);
        assert!(
            page.contains("<td><code>&quot;&lt;i&gt;&quot;</code></td>"),
            "{page}"
        );
    }

    #[test]
    fn a_page_needs_nothing_from_elsewhere() {
        let page = shown(&[("a.rs", COPY), ("b.rs", COPY)]);
        for part in [
            "<script", "src=", "href=", "http", "url(", "@import", "<table",
        ] {
            assert!(!page.contains(part), "{part}");
        }
    }

    #[test]
    fn a_long_place_and_a_long_group_are_cut() {
        let long = super::super::samples::code(3, 62);
        let page = shown(&[("a.rs", &long), ("b.rs", &long)]);
        assert!(page.contains("\n… 2 more lines\n</pre>"), "{page}");
        let names = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"];
        let page = shown(&names.map(|name| (name, COPY)));
        let captions = page
            .split("<figcaption>")
            .skip(1)
            .filter_map(|part| part.split_once('<'));
        let captions: Vec<&str> = captions.map(|(said, _)| said).collect();
        assert_eq!(captions, ["a.rs:1-5", "b.rs:1-5", "c.rs:1-5", "d.rs:1-5"]);
        assert!(
            page.contains("</div><div><code>e.rs:1-5</code></div>\n</section>"),
            "{page}"
        );
        let edge = super::super::samples::code(3, 60);
        assert!(!shown(&[("a.rs", &edge), ("b.rs", &edge)]).contains("more lines"));
    }
}
