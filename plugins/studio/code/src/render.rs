//! The renders of documents with Quarto. The host runs the programs, and Python handles the files.

use serde_json::Value;
use text_editor_interface::{Calls, LARGEST_PAGE, PageFormat, ProgramOutput, path};

use crate::contents::Contents;
use crate::job::{Ended, Stopped, program, python, run};
use crate::kernel::notebook;

const FILES: &str = include_str!("render/files.py");
/// The start of the line in the output of Quarto that names the new page.
const CREATED: &str = "Output created: ";

/// The end of a render.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub is_done: bool,
    /// The path of the new page, from the folder of the document.
    pub page: Option<String>,
    /// The output of Quarto.
    pub log: String,
    /// The digests of the outputs of each cell, or `None` if they are unknown.
    pub digests: Option<Vec<u64>>,
}

/// Renders a document with a new Python. This also cleans up after a render that was stopped.
pub async fn render(calls: &Calls, document: &str, stopped: Stopped) -> Rendered {
    let (folder, name) = (path::parent(document).unwrap_or(document), path::name(document));
    // Without Python, Quarto still renders a document without cells.
    let known = python(calls, folder, FILES, &["prepare", name]).await.ok();
    let known = known.filter(|known| known.code == Some(0));
    let known = known.and_then(|known| serde_json::from_slice::<Value>(&known.output).ok());
    let known = known.unwrap_or_default();
    let kind = known["notebook"].as_str().unwrap_or("unknown");

    // Quarto can keep a Python running for the next render, and can store results.
    let mut words = vec!["render", name, "--no-execute-daemon", "--no-cache"];
    if kind == "added" {
        words.extend(["-M", "keep-ipynb:true"]);
    }
    let mut variables = vec![("NO_COLOR".to_owned(), "1".to_owned())];
    // On Windows, Quarto otherwise prefers the newest Python of the system.
    variables.extend(known["python"].as_str().map(|path| ("QUARTO_PYTHON".into(), path.into())));
    let Ended { is_done, log } =
        run(calls, program("quarto", &words, folder), variables, stopped).await;

    // This also removes the notebook of a render that failed or was stopped.
    let results = python(calls, folder, FILES, &["finish", name, kind]).await.ok();
    let results = results.and_then(|results| String::from_utf8(results.output).ok());
    let results = results.and_then(|results| notebook(&results).ok());
    let digests = results.map(|cells| cells.iter().map(|own| Contents::new(own).digest).collect());

    let page = log.lines().rev().find_map(|line| line.trim().strip_prefix(CREATED));
    let page = page.filter(|_| is_done).map(str::to_owned);
    Rendered { is_done, page, digests: digests.filter(|_| is_done), log }
}

/// Returns a page for the browser, or the reason why it cannot open alone.
pub async fn read_page(
    calls: &Calls,
    folder: &str,
    page: &str,
) -> Result<(PageFormat, Vec<u8>), String> {
    let ProgramOutput { code, output, errors } =
        python(calls, folder, FILES, &["show", page, &LARGEST_PAGE.to_string()]).await?;
    if code != Some(0) {
        let reason = String::from_utf8_lossy(&errors);
        let reason = reason.lines().last().unwrap_or("Python could not read the page");
        return Err(reason.to_owned());
    }
    let format = if output.starts_with(b"%PDF") { PageFormat::Pdf } else { PageFormat::Html };
    Ok((format, output))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::{Command, Output};

    use super::*;

    /// Runs a task of `files.py` with a real Python.
    fn files(folder: &Path, words: &[&str]) -> Output {
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut command = Command::new(python);
        command.args(["-I", "-X", "utf8", "-c", FILES]).args(words).current_dir(folder);
        command.output().unwrap()
    }

    /// Returns who has asked for the notebook of the document `a.qmd`.
    fn kind(folder: &Path) -> String {
        let output = files(folder, &["prepare", "a.qmd"]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let known: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(Path::new(known["python"].as_str().unwrap()).is_absolute());
        known["notebook"].as_str().unwrap().to_owned()
    }

    #[test]
    fn a_notebook_stays_if_the_document_or_its_project_can_ask_for_it() {
        let folder = tempfile::tempdir().unwrap();
        let project = folder.path().join("project");
        let inner = project.join("b/c");
        fs::create_dir_all(&inner).unwrap();
        let document = |text: &str| {
            fs::write(inner.join("a.qmd"), text).unwrap();
            kind(&inner)
        };
        for text in [
            "  keep-ipynb: true  # for a colleague",
            "execute: {keep-ipynb: true}",
            "\"keep-ipynb\" : True",
            "  keep-ipynb:",
            "metadata-files: [own.yml]",
        ] {
            assert_eq!(document(text), "kept", "{text}");
        }
        for text in ["", "keep-ipynb: false # not now", "# keep-ipynb: true", "keep-ipynb is on"] {
            assert_eq!(document(text), "added", "{text}");
        }
        for name in
            ["_metadata.yml", "../_metadata.yaml", "../../_quarto.yml", "../../_quarto-a.yml"]
        {
            fs::write(project.join("_quarto.yml"), "project:\n  type: website\n").unwrap();
            fs::write(inner.join(name), "execute:\n  keep-ipynb: true\n").unwrap();
            assert_eq!(kind(&inner), "kept", "{name}");
            fs::remove_file(inner.join(name)).unwrap();
        }
        // A folder above the project does not count.
        fs::write(project.join("_quarto.yml"), "").unwrap();
        fs::write(folder.path().join("_quarto.yml"), "keep-ipynb: true").unwrap();
        assert_eq!(kind(&inner), "added");
        // The user can have a notebook with the same name.
        fs::write(inner.join("a.ipynb"), r#"{"cells": []}"#).unwrap();
        assert_eq!(kind(&inner), "unknown");
        assert_eq!(files(&inner, &["finish", "a.qmd", "unknown"]).stdout, b"");
        assert!(inner.join("a.ipynb").exists());
    }

    #[test]
    fn the_data_of_pictures_is_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let text = r#"{"cells": [{"cell_type": "markdown", "source": "a"},
            {"cell_type": "code", "source": "b", "outputs": [
                {"output_type": "stream", "name": "stdout", "text": ["a\n"]},
                {"output_type": "display_data", "data": {"image/png": "iVBORw0KGgo="}}]}]}"#;
        let own = folder.path().join("a.quarto_ipynb");
        fs::write(&own, text).unwrap();
        let output = files(folder.path(), &["finish", "a.qmd", "kept"]).stdout;
        assert!(own.exists());
        assert_eq!(files(folder.path(), &["finish", "a.qmd", "added"]).stdout, output);
        assert!(!own.exists());
        let output = String::from_utf8(output).unwrap();
        assert!(!output.contains("iVBOR"), "{output}");
        let digests = [text, &output].map(|text| Contents::new(&notebook(text).unwrap()[0]).digest);
        assert_eq!(digests[0], digests[1]);
        // A notebook that is not complete is removed too.
        fs::write(&own, "{").unwrap();
        assert!(!files(folder.path(), &["finish", "a.qmd", "added"]).status.success());
        assert!(!own.exists());
    }

    #[test]
    fn only_a_page_without_other_files_opens_alone() {
        let folder = tempfile::tempdir().unwrap();
        let show = |name: &str, text: &str| {
            fs::write(folder.path().join(name), text).unwrap();
            let output = files(folder.path(), &["show", name, "1048576"]);
            let read = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().to_owned();
            if output.status.success() {
                Ok(read(&output.stdout))
            } else {
                Err(read(&output.stderr))
            }
        };
        for text in [
            "<p>\u{e9}</p><a href='b.html'>b</a><script>a = '<img src=\"b.png\">'</script>",
            "<link href='https://a.example/b.css'><script src='//a.example/b.js'></script>",
            "<img src='data:image/png;base64,AA'><img src=''><img alt='a'>",
        ] {
            assert_eq!(show("a.html", text).as_deref(), Ok(text));
        }
        for text in
            ["<img src='b.png'>", "<LINK HREF='a_files/b.css'>", "<script src=b.js></script>"]
        {
            let reason = show("\u{e9}.html", text).unwrap_err();
            assert!(reason.starts_with("\u{e9}.html needs the files beside it"), "{reason}");
        }
        assert_eq!(show("a.PDF", "%PDF").as_deref(), Ok("%PDF"));
        assert!(show("a.docx", "").unwrap_err().ends_with(", and not a.docx"));
        let reason = show("a.html", &"a".repeat(1_048_577)).unwrap_err();
        assert_eq!(reason, "The browser gets pages of up to 1 MiB, and a.html has 2 MiB");
    }
}
