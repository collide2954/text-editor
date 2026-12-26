//! The rule that the editor consists of two programs. A plugin with code is WebAssembly, which works on
//! each operating system without a program of its own.

use std::process::Command;

use serde_json::Value;

/// The two programs of the editor, and the development tasks, which no release contains.
const PROGRAMS: [&str; 3] = ["text-editor", "text-editor-host", "xtask"];

#[test]
fn the_workspace_has_no_other_programs() {
    let mut command = Command::new(env!("CARGO"));
    command.args(["metadata", "--no-deps", "--format-version", "1"]);
    let output = command.current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let list = |value: &Value| value.as_array().unwrap().clone();
    let targets = list(&metadata["packages"]).into_iter().flat_map(|own| list(&own["targets"]));
    let is_program = |target: &Value| {
        list(&target["kind"])
            .iter()
            .any(|kind| ["bin", "example"].contains(&kind.as_str().unwrap()))
    };
    let mut programs: Vec<_> = targets
        .filter(is_program)
        .map(|target| target["name"].as_str().unwrap().to_owned())
        .collect();
    programs.sort();
    assert_eq!(programs, PROGRAMS, "a plugin with code must be WebAssembly");
}
