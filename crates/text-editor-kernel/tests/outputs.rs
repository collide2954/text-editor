use serde_json::{Value, json};
use text_editor_kernel::{Fault, Form, Message, Output, Outputs, PictureKind, PlotKind, Shown};

fn message(kind: &str, content: Value) -> Message {
    let kind = kind.to_owned();
    Message { kind, id: "1".into(), parent: Some("0".into()), metadata: json!({}), content }
}

fn heard(messages: &[(&str, Value)]) -> Vec<Output> {
    let mut outputs = Outputs::default();
    for (kind, content) in messages {
        outputs.hear(&message(kind, content.clone()));
    }
    outputs.list()
}

fn printed(chunks: &[&str]) -> String {
    let chunks: Vec<_> =
        chunks.iter().map(|text| ("stream", json!({"name": "stdout", "text": text}))).collect();
    match heard(&chunks).as_slice() {
        [] => String::new(),
        [Output::Text { text, is_error: false, .. }] => text.clone(),
        other => panic!("{other:?}"),
    }
}

fn shown(data: &Value) -> Shown {
    let content = json!({"data": data, "metadata": {}});
    match heard(&[("display_data", content)]).as_slice() {
        [Output::Shown(shown)] => shown.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn printed_text_is_joined() {
    assert_eq!(printed(&["one\nt", "wo\n"]), "one\ntwo\n");
    assert_eq!(printed(&["no end"]), "no end");
}

#[test]
fn printed_text_and_warnings_stay_apart_and_in_order() {
    let stream = |name, text| ("stream", json!({"name": name, "text": text}));
    let outputs = heard(&[
        stream("stdout", "a\n"),
        stream("stderr", "b\n"),
        stream("stderr", "c\n"),
        stream("stdout", "d\n"),
    ]);
    let text = |text: &str, is_error| Output::Text { text: text.into(), is_error, lost: 0 };
    assert_eq!(outputs, [text("a\n", false), text("b\nc\n", true), text("d\n", false)]);
}

#[test]
fn a_progress_bar_stays_one_line() {
    assert_eq!(printed(&["\r 10%", "\r 50%", "\r100%", "\n"]), "100%\n");
    assert_eq!(printed(&["12345\rab"]), "ab345");
    assert_eq!(printed(&["12345\r\u{1b}[Kab"]), "ab");
    assert_eq!(printed(&["12345\u{1b}[2K\rab"]), "ab");
    assert_eq!(printed(&["line\r", "\nnext"]), "line\nnext");
    assert_eq!(printed(&["ab\u{8}c"]), "ac");
    assert_eq!(printed(&["\u{8}\u{8}c"]), "c");
}

#[test]
fn colors_are_left_out_also_when_a_chunk_cuts_them() {
    assert_eq!(printed(&["\u{1b}[31mred\u{1b}[0m"]), "red");
    assert_eq!(printed(&["\u{1b}", "[3", "1mred"]), "red");
    assert_eq!(printed(&["\u{1b}]8;;https://a.b\u{1b}\\link\u{1b}]8;;\u{7}"]), "link");
    assert_eq!(printed(&["\u{1b}(Bplain"]), "plain");
    assert_eq!(printed(&["bell\u{7} tab\t."]), "bell tab\t.");
}

#[test]
fn very_long_text_keeps_its_end() {
    let mut outputs = Outputs::default();
    for number in 0..200_000 {
        let content = json!({"name": "stdout", "text": format!("line {number}\n")});
        outputs.hear(&message("stream", content));
    }
    let [Output::Text { text, lost, .. }] = &outputs.list()[..] else { panic!() };
    assert!(text.len() < 1_000_000 && text.len() > 100_000, "{}", text.len());
    assert!(text.ends_with("line 199999\n"));
    assert_eq!(text.lines().next(), Some(format!("line {lost}").as_str()));
}

#[test]
fn a_very_long_line_does_not_fill_the_memory() {
    let chunk = "é".repeat(100_000);
    let text = printed(&[chunk.as_str(); 30]);
    assert!(text.len() < 2_000_000, "{}", text.len());
}

#[test]
fn an_error_has_its_name_and_a_trace_without_colors() {
    let content = json!({
        "ename": "ZeroDivisionError",
        "evalue": "division by zero",
        "traceback": ["\u{1b}[31m-----\u{1b}[39m", "Cell \u{1b}[32mIn[1], line 1\u{1b}[39m\n1/0"],
    });
    let fault = Fault {
        name: "ZeroDivisionError".into(),
        value: "division by zero".into(),
        trace: "-----\nCell In[1], line 1\n1/0".into(),
    };
    assert_eq!(heard(&[("error", content)]), [Output::Fault(fault)]);
}

#[test]
fn the_value_of_a_cell_is_shown() {
    let content = json!({"execution_count": 1, "data": {"text/plain": "42"}, "metadata": {}});
    let shown = Shown { text: "42".into(), form: Form::Text };
    assert_eq!(heard(&[("execute_result", content)]), [Output::Shown(shown)]);
}

#[test]
fn a_picture_has_its_bytes_and_its_size() {
    let content = json!({
        "data": {"image/png": "iVBORw0K\nGgo=\n", "text/plain": "<Figure size 640x480>"},
        "metadata": {"image/png": {"width": 320, "height": 240}},
    });
    let outputs = heard(&[("display_data", content)]);
    let [Output::Shown(Shown { text, form: Form::Picture(picture) })] = &outputs[..] else {
        panic!("{outputs:?}")
    };
    assert_eq!(text, "<Figure size 640x480>");
    assert_eq!(picture.kind, PictureKind::Png);
    assert_eq!(picture.bytes, b"\x89PNG\r\n\x1a\n");
    assert_eq!(picture.size, Some((320, 240)));

    let Form::Picture(picture) = shown(&json!({"image/svg+xml": "<svg/>"})).form else { panic!() };
    assert_eq!(
        (picture.kind, picture.bytes, picture.size),
        (PictureKind::Svg, b"<svg/>".into(), None)
    );
}

#[test]
fn a_broken_picture_falls_back_to_its_text() {
    let shown = shown(&json!({"image/png": "not base64!", "text/plain": "<Figure>"}));
    assert_eq!(shown, Shown { text: "<Figure>".into(), form: Form::Text });
}

#[test]
fn a_plot_that_is_drawn_by_a_browser_keeps_its_data() {
    for (kind, name) in [
        (PlotKind::Plotly, "application/vnd.plotly.v1+json"),
        (PlotKind::VegaLite, "application/vnd.vegalite.v5+json"),
        (PlotKind::VegaLite, "application/vnd.vegalite.v6.json"),
    ] {
        // The data is preferred over the page and the picture that come with it.
        let data =
            json!({name: {"a": 1}, "text/html": "<div>", "image/png": "", "text/plain": "p"});
        let Form::Plot(plot) = shown(&data).form else { panic!("{name}") };
        assert_eq!((plot.kind, plot.data.as_str()), (kind, r#"{"a":1}"#));
    }
}

#[test]
fn a_table_comes_from_its_page() {
    let html = "<div><table><thead><tr><th>a</th></tr></thead>\
        <tbody><tr><td>1</td></tr></tbody></table></div>";
    let shown = shown(&json!({"text/html": html, "text/plain": "   a\n0  1"}));
    assert_eq!(shown.text, "   a\n0  1");
    let Form::Tables(tables) = shown.form else { panic!() };
    assert_eq!((tables.len(), &tables[0].rows), (1, &vec![vec!["1".to_owned()]]));
}

#[test]
fn a_page_without_a_table_stays_a_page() {
    let shown = shown(&json!({"text/html": "<b>hello</b>", "text/plain": "<HTML object>"}));
    assert_eq!(shown.form, Form::Page("<b>hello</b>".into()));
    assert_eq!(shown.text, "<HTML object>");
}

#[test]
fn markdown_is_better_than_the_name_of_its_object() {
    let data = json!({"text/markdown": "**bold**", "text/plain": "<Markdown object>"});
    assert_eq!(shown(&data).text, "**bold**");
}

#[test]
fn something_without_a_known_form_names_its_kind() {
    assert_eq!(shown(&json!({"application/x-thing": {}})).text, "application/x-thing");
}

#[test]
fn a_cell_can_clear_what_it_showed() {
    let print = |text| ("stream", json!({"name": "stdout", "text": text}));
    let clear = |wait| ("clear_output", json!({"wait": wait}));
    let text = |text: &str| Output::Text { text: text.into(), is_error: false, lost: 0 };
    assert_eq!(heard(&[print("a"), clear(false)]), []);
    // The old output stays until the new one is there, so that nothing flickers.
    assert_eq!(heard(&[print("a"), clear(true)]), [text("a")]);
    assert_eq!(heard(&[print("a"), clear(true), print("b")]), [text("b")]);
    assert_eq!(heard(&[print("a"), clear(true), print("b"), print("c")]), [text("bc")]);
}

#[test]
fn a_shown_value_can_be_replaced() {
    let show = |kind, text, id| {
        (
            kind,
            json!({"data": {"text/plain": text}, "metadata": {}, "transient": {"display_id": id}}),
        )
    };
    let outputs = heard(&[
        show("display_data", "10%", "x"),
        show("display_data", "other", "y"),
        show("update_display_data", "90%", "x"),
        show("update_display_data", "nowhere", "z"),
    ]);
    let shown = |text: &str| Output::Shown(Shown { text: text.into(), form: Form::Text });
    assert_eq!(outputs, [shown("90%"), shown("other")]);
}

#[test]
fn a_message_says_whether_it_changed_something() {
    let mut outputs = Outputs::default();
    let mut hear = |kind, content| outputs.hear(&message(kind, content));
    assert!(!hear("status", json!({"execution_state": "busy"})));
    assert!(!hear("clear_output", json!({"wait": false})));
    assert!(!hear("stream", json!({"name": "stdout", "text": ""})));
    assert!(hear("stream", json!({"name": "stdout", "text": "a"})));
    assert!(!hear("clear_output", json!({"wait": true})));
    assert!(hear("stream", json!({"name": "stdout", "text": "b"})));
    assert!(hear("clear_output", json!({"wait": false})));
}
