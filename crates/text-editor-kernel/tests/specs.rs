#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::fs;
use std::path::Path;

use text_editor_kernel::{Launch, find};

/// Writes a kernel as Jupyter does.
fn write(place: &Path, name: &str, spec: &str) {
    let folder = place.join("kernels").join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("kernel.json"), spec).unwrap();
}

#[test]
fn the_python_of_the_project_is_the_usual_kernel() {
    let python = Path::new("/project/.venv/bin/python");
    for name in [None, Some("python3")] {
        let launch = find(name, python, &[]).unwrap();
        let file = "{connection_file}";
        let command = ["/project/.venv/bin/python", "-m", "ipykernel_launcher", "-f", file];
        assert_eq!(launch.command, command);
    }
}

#[test]
fn a_kernel_with_a_name_is_found_in_the_first_place() {
    let folder = tempfile::tempdir().unwrap();
    let (own, shared) = (folder.path().join("own"), folder.path().join("shared"));
    let spec = |program: &str| format!(r#"{{"argv": ["{program}", "-f", "{{connection_file}}"]}}"#);
    write(&own, "ir", &spec("own-r"));
    write(&shared, "ir", &spec("shared-r"));
    write(&shared, "julia-1.11", &spec("julia"));
    let places = [folder.path().join("nothing"), own, shared];
    let program = |name| {
        let launch = find(Some(name), Path::new("python"), &places);
        launch.map(|launch: Launch| launch.command[0].clone())
    };
    assert_eq!(program("ir").unwrap(), "own-r");
    assert_eq!(program("IR").unwrap(), "own-r");
    assert_eq!(program("julia-1.11").unwrap(), "julia");
    assert_eq!(program("other").unwrap_err(), "there is no kernel with the name other");
    // A name is no path.
    assert!(program("../kernels/ir").is_err());
}

#[test]
fn a_kernel_says_how_it_is_started() {
    let folder = tempfile::tempdir().unwrap();
    let spec = r#"{
        "argv": ["python", "-m", "other", "{connection_file}"],
        "display_name": "Other",
        "language": "python",
        "interrupt_mode": "message",
        "env": {"COLOR": "no"}
    }"#;
    write(folder.path(), "other", spec);
    let launch = find(Some("other"), Path::new("/a/python"), &[folder.path().into()]).unwrap();
    // The word python means the one of the project, as in Jupyter.
    assert_eq!(launch.command, ["/a/python", "-m", "other", "{connection_file}"]);
    assert_eq!(launch.variables.get("COLOR").map(String::as_str), Some("no"));
    assert!(launch.takes_interrupt_message);
}

#[test]
fn a_broken_kernel_file_is_named() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "broken", "{");
    write(folder.path(), "empty", r#"{"argv": []}"#);
    for name in ["broken", "empty"] {
        let error = find(Some(name), Path::new("python"), &[folder.path().into()]).unwrap_err();
        assert!(error.contains("kernel.json"), "{error}");
    }
}
