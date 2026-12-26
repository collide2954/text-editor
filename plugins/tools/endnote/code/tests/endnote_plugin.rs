//! Tests of the whole plugin with a scripted editor, from the commands of the user to its messages.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use shared::window::{Stored, Window, with};
use shared::{Memory, sample};
use text_editor_interface::{Answer, Form, FromPlugin, PageFormat, ToPlugin};

const LIST: u32 = 1;
const PROBLEMS: u32 = 2;
const DETAILS: u32 = 3;
const HEADER: &str = "---\nbibliography: refs.bib\n---\n";

fn library() -> Memory {
    Memory::samples(&["Papers.enl", "Papers.Data/sdb/sdb.eni"])
        .with("/l/Papers.Data/PDF/0123456789/Garcia 2019.pdf", "%PDF-1.7 test")
}

/// Opens the list of the library in `/l`.
async fn list(window: &mut Window<'_>) {
    window.command("endnote");
    window.select("/l").await;
    window.settle().await;
}

#[tokio::test(start_paused = true)]
async fn the_list_has_the_references_of_the_library() {
    with(&library(), &Stored::default(), async |window| {
        list(window).await;
        let view = &window.views[&window.shown.unwrap()];
        assert_eq!((&*view.name, &*view.status), ("*endnote*", "Papers, 9 references"));
        let lines = window.references(LIST);
        assert_eq!(lines.len(), 9);
        assert_eq!(lines[0], "Garcia | 2019 | Growth of river algae: a study | J. Rivers");
        assert_eq!(
            lines[1],
            "Garcia | 2019 | The growth of reeds | Proceedings of the Reed Con\u{2026}"
        );
        let expected =
            "Garcia & M\u{fc}ller | 2019 | The growth of river algae | Journal of Rivers";
        assert_eq!(lines[2], expected);
        assert_eq!(lines[3], "Institute of Water | Levels of the lakes");
        // The control character of a damaged title does not reach the screen.
        assert_eq!(lines[8], "A map of <the> \u{fffd}[31mcoast");
        assert_eq!(window.lines(LIST)[window.cursor as usize], lines[0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_selected_library_is_there_in_the_next_session() {
    let (files, stored) = (library(), Stored::default());
    with(&files, &stored, async |window| list(window).await).await;
    with(&files, &stored, async |window| {
        window.command("endnote");
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 9);
    })
    .await;
    // The folder has moved.
    with(&Memory::default().with("/m/a.ris", sample("Papers.ris")), &stored, async |window| {
        window.command("endnote");
        assert_eq!(window.said().await, "/l does not exist");
        window.select("/m").await;
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_list_changes_while_the_user_types_a_filter() {
    with(&library(), &Stored::default(), async |window| {
        list(window).await;
        window.command("endnote-filter");
        assert_eq!(window.question().await.1, Form::Search);
        assert_eq!(window.search("garcia").await.0, ["garcia | 3 references"]);
        assert_eq!(window.references(LIST).len(), 3);
        assert_eq!(window.search("garcia reed").await.0, ["garcia reed | 1 reference"]);
        assert_eq!(window.references(LIST).len(), 1);
        window.choose("garcia reed");
        window.settle().await;
        let status = &window.views[&window.shown.unwrap()].status;
        assert_eq!(status, "Papers, 1 of 9 references: garcia reed");
        // Without an answer, all references are visible again.
        window.command("endnote-filter");
        window.question().await;
        window.search("xyz").await;
        assert_eq!(window.lines(LIST).last().unwrap(), "No reference matches");
        window.answer(None);
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 9);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_list_is_sorted_by_the_next_column() {
    with(&library(), &Stored::default(), async |window| {
        list(window).await;
        let first = async |window: &mut Window<'_>| {
            window.command("endnote-sort");
            window.settle().await;
            window.references(LIST).remove(0)
        };
        assert!(first(window).await.starts_with("Garcia"));
        assert_eq!(first(window).await, "A map of <the> \u{fffd}[31mcoast");
        assert!(first(window).await.ends_with("Deserts of the world"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_pane_has_all_fields_of_a_reference() {
    with(&library(), &Stored::default(), async |window| {
        list(window).await;
        window.go_to("Garcia & M");
        window.command("endnote-show");
        window.settle().await;
        let lines = window.lines(DETAILS);
        for line in [
            "Key | garcia2019growth",
            "Type | Journal Article",
            "Author | Garcia, Ana",
            "M\u{fc}ller, J\u{f6}rg",
            "Journal | Journal of Rivers",
            "Issue | 3",
            "DOI | 10.1000/rivers.12",
            "Attached file | Garcia 2019.pdf",
            "Research notes | Compare with the reeds.",
        ] {
            assert!(lines.iter().any(|own| own == line), "{line} in {lines:#?}");
        }
        assert!(lines.iter().any(|line| line.starts_with("Abstract | Algae grow in rivers.")));
        window.cursor = 0;
        window.command("endnote-show");
        assert_eq!(window.said().await, "The cursor is not at a reference");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pdf_opens_in_the_browser() {
    let files = library();
    with(&files, &Stored::default(), async |window| {
        list(window).await;
        window.go_to("Garcia & M");
        window.command("endnote-open");
        let content = b"%PDF-1.7 test".to_vec();
        assert_eq!(window.next().await, FromPlugin::OpenPage { format: PageFormat::Pdf, content });
        window.go_to("Osei");
        window.command("endnote-open");
        assert_eq!(window.said().await, "osei2011dunes does not have a PDF");
        files.change("/l/Papers.Data/PDF/0123456789/Garcia 2019.pdf", |content| content[0] = b'<');
        window.go_to("Garcia & M");
        window.command("endnote-open");
        assert_eq!(window.said().await, "Garcia 2019.pdf is not a PDF");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_library_is_read_again_only_after_a_change() {
    let files = library();
    with(&files, &Stored::default(), async |window| {
        list(window).await;
        let reads = *files.reads.borrow();
        window.command("endnote");
        window.settle().await;
        assert!(*files.reads.borrow() - reads < 4);
        // EndNote starts to write.
        files.files.borrow_mut().insert("/l/Papers.Data/sdb/sdb.nal".into(), sample("calm.nal"));
        window.command("endnote");
        window.settle().await;
        let note = "EndNote is changing the library, so the newest changes can be missing";
        assert!(window.lines(LIST).iter().any(|line| line == note));
        window.command("endnote-refresh");
        assert_eq!(window.said().await, "9 references");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_folder_with_several_libraries_has_a_question() {
    let files = library().with("/l/Papers.xml", sample("Papers.xml"));
    with(&files, &Stored::default(), async |window| {
        window.command("endnote-library");
        window.select("/l").await;
        let (label, form) = window.question().await;
        assert_eq!(label, "EndNote library: ");
        let Form::Choice { choices } = form else { panic!("{form:?}") };
        let names: Vec<_> = choices.iter().map(|own| (&*own.name, &*own.detail)).collect();
        assert_eq!(names, [("Papers", "library"), ("Papers.xml", "XML export")]);
        window.choose("Papers.xml");
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 2);
        window.command("endnote-library");
        window.select("/l/Papers.Data").await;
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 9);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_canceled_question_changes_nothing() {
    with(&library(), &Stored::default(), async |window| {
        window.command("endnote");
        window.question().await;
        window.answer(None);
        window.settle().await;
        assert!(window.views.is_empty());
        window.command("endnote");
        window.select("/nothing").await;
        assert_eq!(window.said().await, "/nothing does not exist");
        window.settle().await;
        assert!(window.views.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_window_gets_all_views() {
    with(&library(), &Stored::default(), async |window| {
        list(window).await;
        window.command("endnote-show");
        window.settle().await;
        window.views.clear();
        window.tell(ToPlugin::Attached { zone: "UTC".into(), width: 60 });
        window.settle().await;
        assert_eq!(window.references(LIST).len(), 9);
        assert!(window.lines(DETAILS)[0].starts_with("Key | "));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_problems_of_a_library_are_in_one_list() {
    with(&library(), &Stored::default(), async |window| {
        window.command("endnote-check");
        window.select("/l").await;
        window.settle().await;
        let lines = window.lines(PROBLEMS);
        let start = lines.iter().position(|line| line == "Duplicates").unwrap();
        assert_eq!(
            lines[start..],
            [
                "Duplicates",
                "The same DOI",
                "Garcia & M\u{fc}ller | 2019 | 1    | The growth of river algae",
                "Garcia | 2019 | 2    | Growth of river algae: a study",
                "",
                "Similar titles, the same year",
                "Lindqvist | 2004 | 3    | Handbook of ice",
                "Lindqvist | 2004 | 9    | Handbook of Ice.",
                "",
                "Missing details",
                "Institute of Water | 8    | Levels of the lakes | without year",
                "Nov\u{e1}k | 2016 | 5    | Models of snow | without university",
                "10   | A map of <the> \u{fffd}[31mcoast | without author, year",
            ]
        );
        let status = &window.views[&window.shown.unwrap()].status;
        assert_eq!(status, "Papers, 2 duplicates, 3 with missing details");
        window.go_to("Models of snow");
        window.command("endnote-show");
        window.settle().await;
        assert_eq!(window.lines(DETAILS)[0], "Key | novak2016models");
    })
    .await;
}

/// Cites the reference with a key at the bar in the text.
async fn cite(window: &mut Window<'_>, text: &str, key: &str) -> String {
    let document = *window.documents.first_key_value().unwrap().0;
    window.cite(document, text);
    let (label, form) = window.question().await;
    assert_eq!((&*label, form), ("Cite: ", Form::Search));
    window.search(key).await;
    window.choose(key);
    window.settle().await;
    window.documents[&document].1.clone()
}

/// The settings of a user who has selected the library in `/l`.
fn stored() -> Stored {
    let library = br#"{"folder": "/l", "name": "Papers"}"#;
    Stored::new([("library.json".to_owned(), library.to_vec())].into())
}

#[tokio::test(start_paused = true)]
async fn a_citation_goes_into_the_text_and_the_bib_file() {
    let files = library().with("/p/refs.bib", "@book{other,\n  title = {Other}\n}\n");
    with(&files, &stored(), async |window| {
        window.open("/p/a.qmd", "");
        window.cite(text_editor_interface::DocumentId(1), &format!("{HEADER}Algae| grow."));
        window.question().await;
        let (rows, problem) = window.search("growth 2019").await;
        assert_eq!(rows, [
            "garcia2019growth | Garcia 2019 | Growth of river algae: a study",
            "garcia2019growthb | Garcia 2019 | The growth of reeds",
        ]);
        assert_eq!(problem, "");
        window.choose("garcia2019growthb");
        window.settle().await;
        assert_eq!(window.text("/p/a.qmd"), format!("{HEADER}Algae [@garcia2019growthb] grow."));
        let expected = "@book{other,\n  title = {Other}\n}\n\n\
            @inproceedings{garcia2019growthb,\n  author = {Garcia, Ana},\n  \
            title = {The growth of reeds},\n  \
            booktitle = {Proceedings of the Reed Conference},\n  year = {2019},\n  pages = {7}\n}\n";
        assert_eq!(window.text("/p/refs.bib"), expected);

        // The second citation joins the first, and its label is the key.
        let text = format!("{HEADER}Algae [@garcia2019growthb]| grow.");
        let text = cite(window, &text, "Ice2004").await;
        assert_eq!(text, format!("{HEADER}Algae [@garcia2019growthb; @Ice2004] grow."));
        let bib = window.text("/p/refs.bib").to_owned();
        assert!(bib.contains("\n\n@book{Ice2004,\n") && bib.contains("publisher = {Frost \\& Sons}"));

        // A reference is only once in the file.
        let text = cite(window, &format!("{HEADER}Ice|"), "Ice2004").await;
        assert_eq!(text, format!("{HEADER}Ice [@Ice2004]"));
        assert_eq!(window.text("/p/refs.bib"), bib);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_reference_keeps_the_key_of_the_bib_file() {
    let bib = "@article{mykey, doi = {10.1000/RIVERS.12}}\n@misc{osei2011dunes, title = {Else}}\n";
    let files = library().with("/p/refs.bib", bib).with("/p/_quarto.yml", "bibliography: refs.bib");
    let stored = stored();
    with(&files, &stored, async |window| {
        window.open("/p/text/a.qmd", "");
        assert_eq!(cite(window, "a |", "garcia2019growth").await, "a [@mykey]");
        assert_eq!(window.text("/p/refs.bib"), bib);
        // Another work has the key already.
        assert_eq!(cite(window, "a |", "osei2011dunes").await, "a [@osei2011dunesb]");
        assert!(window.text("/p/refs.bib").contains("@incollection{osei2011dunesb,"));
    })
    .await;
    // The keys stay in another document and in another session.
    with(&files, &stored, async |window| {
        window.open("/p/b.qmd", "");
        assert_eq!(cite(window, "b |", "osei2011dunesb").await, "b [@osei2011dunesb]");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_document_without_a_bib_file_gets_only_the_citation() {
    for (header, hint) in [
        (
            "",
            "Add the line `bibliography: references.bib` to the header of the document, and cite the reference again",
        ),
        (
            "---\nbibliography: refs.json\n---\n",
            "The reference is not in refs.json, because it is not a .bib file",
        ),
        (
            "---\nbibliography: ../o/refs.bib\n---\n",
            "The reference is not in refs.bib: The file is not in the project",
        ),
    ] {
        with(&library(), &stored(), async |window| {
            let document = window.open("/p/a.md", "");
            window.cite(document, &format!("{header}(|)"));
            window.question().await;
            window.search("osei").await;
            window.choose("osei2011dunes");
            assert_eq!(window.said().await, hint);
            window.settle().await;
            assert_eq!(window.text("/p/a.md"), format!("{header}([@osei2011dunes])"));
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_citation_can_select_the_library() {
    with(&library(), &Stored::default(), async |window| {
        let document = window.open("/p/a.qmd", "");
        window.cite(document, &format!("{HEADER}|"));
        window.select("/l").await;
        assert_eq!(window.question().await.0, "Cite: ");
        window.search("osei").await;
        window.choose("osei2011dunes");
        window.settle().await;
        assert_eq!(window.text("/p/a.qmd"), format!("{HEADER}[@osei2011dunes]"));
        assert!(window.text("/p/refs.bib").starts_with("@incollection{osei2011dunes,"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_text_that_has_changed_stays() {
    with(&library(), &stored(), async |window| {
        let document = window.open("/p/a.qmd", "");
        window.cite(document, "a |b");
        window.question().await;
        window.search("osei").await;
        let edit = text_editor_interface::TextEdit { start: 0, end: 1, text: String::new() };
        window.edit(document, edit);
        window.choose("osei2011dunes");
        let expected = "The text has changed, so EndNote did not cite the reference";
        assert_eq!(window.said().await, expected);
        assert_eq!(window.text("/p/a.qmd"), " b");
        let document = window.open("/p/refs.bib", "");
        window.cite(document, "|");
        assert_eq!(window.said().await, "A citation goes into a Quarto or Markdown file");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_damaged_library_ends_the_prompt_with_its_reason() {
    let files = Memory::default().with("/l/Papers.enl", [7; 5000]);
    with(&files, &stored(), async |window| {
        let document = window.open("/p/a.qmd", "");
        window.cite(document, "|");
        window.question().await;
        assert!(matches!(window.next().await, FromPlugin::Withdraw { .. }));
        assert!(window.said().await.starts_with("Papers.enl is not a database of EndNote X9.3"));
        window.command("endnote");
        assert!(window.said().await.starts_with("Papers.enl is not a database of EndNote X9.3"));
        window.settle().await;
        assert!(window.views.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_command_replaces_the_one_that_waits() {
    with(&library(), &Stored::default(), async |window| {
        window.command("endnote");
        window.question().await;
        window.command("endnote-check");
        assert!(matches!(window.next().await, FromPlugin::Withdraw { .. }));
        assert_eq!(window.question().await.1, Form::Folder);
        window.answer(Some(Answer::Folder("/l".into())));
        window.settle().await;
        assert_eq!(window.references(PROBLEMS).len(), 7);
    })
    .await;
}
