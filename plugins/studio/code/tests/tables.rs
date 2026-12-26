use proptest::prelude::*;
use wasm_plugin_studio::kernel::{Table, tables};

/// Finds the only table of a page.
fn table(html: &str) -> Table {
    let mut tables = tables(html);
    assert_eq!(tables.len(), 1, "{tables:?}");
    tables.remove(0)
}

fn row(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|&cell| cell.to_owned()).collect()
}

#[test]
fn a_table_of_pandas_is_read() {
    let table = table(
        r#"<div>
<style scoped>
    .dataframe tbody tr th { vertical-align: top; }
    .dataframe > thead { a: "<table>"; }
</style>
<table border="1" class="dataframe">
  <thead>
    <tr style="text-align: right;">
      <th></th>
      <th>name</th>
      <th>size</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <th>0</th>
      <td>a &lt; b &amp;amp; c</td>
      <td>1.5</td>
    </tr>
    <tr>
      <th>1</th>
      <td>NaN</td>
      <td>-2.0</td>
    </tr>
  </tbody>
</table>
<p>2 rows × 2 columns</p>
</div>"#,
    );
    assert_eq!(table.heads, [row(&["", "name", "size"])]);
    assert_eq!(table.rows, [row(&["0", "a < b &amp; c", "1.5"]), row(&["1", "NaN", "-2.0"])]);
    assert_eq!((table.labels, table.note.as_str()), (1, "2 rows × 2 columns"));
}

#[test]
fn a_table_of_polars_is_read() {
    let table = table(
        r#"<div><style>
.dataframe > thead > tr { text-align: right; }
</style>
<small>shape: (2, 2)</small><table border="1" class="dataframe"><thead><tr><th>name</th><th>size</th></tr><tr><td>str</td><td>i64</td></tr></thead><tbody><tr><td>&quot;a&quot;</td><td>1</td></tr><tr><td>&hellip;</td><td>null</td></tr></tbody></table></div>"#,
    );
    assert_eq!(table.heads, [row(&["name", "size"]), row(&["str", "i64"])]);
    assert_eq!(table.rows, [row(&["\"a\"", "1"]), row(&["…", "null"])]);
    assert_eq!((table.labels, table.note.as_str()), (0, "shape: (2, 2)"));
}

#[test]
fn cells_over_more_columns_and_rows_keep_the_others_in_place() {
    let table = table(
        r#"<table><thead>
<tr><th></th><th></th><th colspan="2" halign="left">size</th></tr>
<tr><th></th><th></th><th>min</th><th>max</th></tr>
</thead><tbody>
<tr><th rowspan="2" valign="top">a</th><th>x</th><td>1</td><td>2</td></tr>
<tr><th>y</th><td>3</td><td>4</td></tr>
<tr><th>b</th><th>x</th><td>5</td><td>6</td></tr>
</tbody></table>"#,
    );
    assert_eq!(table.heads, [row(&["", "", "size", ""]), row(&["", "", "min", "max"])]);
    let rows = [row(&["a", "x", "1", "2"]), row(&["", "y", "3", "4"]), row(&["b", "x", "5", "6"])];
    assert_eq!(table.rows, rows);
    assert_eq!(table.labels, 2);
}

#[test]
fn a_table_without_a_head_and_without_end_tags_is_read() {
    let table = table("<TABLE><TR><TD>1<TD>2<TR><TD>3</TABLE>");
    assert_eq!(table.heads, Vec::<Vec<String>>::new());
    // Each row is as long as the longest one.
    assert_eq!(table.rows, [row(&["1", "2"]), row(&["3", ""])]);
}

#[test]
fn the_text_of_a_cell_has_no_tags() {
    let table = table(
        "<table><tr><td><b>a</b><br/>b</td><td title='1 > 0'>&#8364;&#x41;&nbsp;&nope; &</td>\
         <td><!-- <td>no</td> -->c<script>d</script></td></tr></table>",
    );
    assert_eq!(table.rows, [row(&["a b", "€A\u{a0}&nope; &", "c"])]);
}

#[test]
fn each_table_of_a_page_is_found_and_a_table_in_a_cell_is_text() {
    let found = tables("<table><tr><td>1</td></tr></table><table><tr><td>2</td></tr></table>");
    let rows: Vec<_> = found.into_iter().map(|table| table.rows).collect();
    assert_eq!(rows, [[row(&["1"])], [row(&["2"])]]);

    let found = table("<table><tr><td>a<table><tr><td>b</td></tr></table>c</td><td>d</td></table>");
    assert_eq!(found.rows, [row(&["a b c", "d"])]);
}

#[test]
fn a_page_without_a_table_gives_none() {
    assert_eq!(tables("<p>text &amp; <b>more"), []);
    assert_eq!(tables("<table></table>"), []);
    assert_eq!(tables(""), []);
}

#[test]
fn a_huge_span_does_not_fill_the_memory() {
    let html = r#"<table><tr><td colspan="4000000000" rowspan="4000000000">a</td></tr></table>"#;
    assert!(table(html).rows[0].len() <= 1000);
}

#[test]
fn a_page_with_too_many_cells_has_no_tables() {
    let wide = |count: usize| "<tr><td colspan=1000>".repeat(count);
    let page = |rows: &str| tables(&format!("<table>{rows}</table>"));
    assert_eq!(page(&wide(499))[0].rows.len(), 499);
    assert_eq!(page(&wide(500)), []);
    assert_eq!(page(&format!("<tr>{}", "<td colspan=1000>".repeat(500))), []);
    // The short rows are as long as the long one.
    let short = "<tr><td>".repeat(498);
    assert_eq!(page(&format!("{short}{}", wide(1))).len(), 1);
    assert_eq!(page(&format!("{short}<tr><td>{}", wide(1))), []);
    assert_eq!(page(&format!("{}{short}<tr><td>", wide(1))), []);
    // The limit is for the whole page.
    let one = "<table><td colspan=1000></table>";
    assert_eq!(tables(&one.repeat(499)).len(), 499);
    assert_eq!(tables(&one.repeat(500)), []);
    assert_eq!(tables(&"<table></table>".repeat(500_001)), []);
}

proptest! {
    #[test]
    fn any_page_gives_even_tables(parts in prop::collection::vec(prop::sample::select(vec![
        "<table>", "</table>", "<thead>", "</thead>", "<tbody>", "<tr>", "</tr>", "<td>", "</td>",
        "<th>", "</th>", "<td colspan=3>", "<td rowspan='2'>", "<style>", "</style>", "<!--", "-->",
        "<", ">", "&", "&amp;", "&#", ";", "\"", "é", "text", " ", "\n", "<br>", "</", "<p>",
    ]), 0..40)) {
        for table in tables(&parts.concat()) {
            let lines = table.heads.iter().chain(&table.rows);
            let widths: std::collections::BTreeSet<_> = lines.map(Vec::len).collect();
            prop_assert_eq!(widths.len(), 1);
            prop_assert!(widths.iter().all(|&width| width > 0 && table.labels <= width));
        }
    }
}
