//! Tests of plugins that read a project and run programs in it.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use text_editor_interface::{
    Call as PluginCall, DocumentId, DocumentPlace, FromPlugin, Project, ToPlugin, encode,
};
use text_editor_protocol::{Answer, Call, Problem, Project as Trust, Reply};
use text_editor_window::News;

use super::{LONG, PLUGIN, Window, package, shared};

/// A window with the plugin, and a trusted project with an environment.
struct Place {
    window: Window,
    folder: PathBuf,
    data: PathBuf,
    _top: TempDir,
}

impl Place {
    /// `program` is the program that the plugin can run.
    fn new(program: &str) -> Self {
        let top = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(top.path()).unwrap();
        let (data, folder) = (root.join("data"), root.join("project"));
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("src/a.txt"), "abc").unwrap();
        shared::environment(&folder.join(".venv"));
        let package = package("1.0.0", &format!("programs = ['{program}']"));
        let window = Window::open(&data, &package);
        window.call(shared::trust(&folder));
        let programs = vec![program.to_owned()];
        window.call(Call::Allow { plugin: PLUGIN.into(), programs });
        window.start();
        window.say();
        Self { window, folder, data, _top: top }
    }

    fn project(&self) -> Project {
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        Project {
            folder: text(&self.folder),
            path: text(&self.folder.join("src/a.txt")),
            environment: Some(text(&self.folder.join(".venv"))),
        }
    }

    /// Runs a command of the plugin in the project.
    fn run(&self, command: &str) {
        let message = ToPlugin::RunIn { command: command.into(), project: self.project() };
        let message = encode(&message).unwrap();
        self.window.call(Call::ToPlugin { plugin: PLUGIN.into(), message });
    }

    fn ask(&self, command: &str) -> String {
        self.run(command);
        self.window.say()
    }

    /// Returns the output of a program and its outcome.
    fn output(&self) -> (String, String) {
        let mut output = String::new();
        loop {
            let said = self.window.say();
            match said.split_once(' ') {
                Some(("Output" | "Errors", part)) => output += part,
                _ => return (output, said),
            }
        }
    }
}

/// Requests the project of a path from the host.
fn project_of(window: &Window, path: &Path) -> Result<Answer, Problem> {
    let path = path.to_str().unwrap().into();
    window.call(Call::ProjectFor { plugin: PLUGIN.into(), path });
    loop {
        match window.news.recv_timeout(LONG).unwrap() {
            // The window has made other calls before.
            News::Reply(Reply { result: Ok(answer), .. })
                if !matches!(answer, Answer::Project { .. }) => {}
            News::Reply(Reply { result, .. }) => return result,
            _ => {}
        }
    }
}

#[test]
fn a_plugin_gets_a_project_only_after_the_user_trusts_it() {
    let top = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(top.path()).unwrap();
    let folder = root.join("project");
    let inner = folder.join("src");
    fs::create_dir_all(&inner).unwrap();
    fs::write(folder.join("pyproject.toml"), "").unwrap();
    fs::write(inner.join("a.txt"), "").unwrap();
    let window = Window::open(&root.join("data"), &package("1.0.0", ""));
    let missing = project_of(&window, &folder.join("b.txt"));
    assert!(matches!(missing, Err(Problem::System(_))), "{missing:?}");
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let own = Trust { folder: text(&folder), has_subfolders: true };
    let refused = Err(Problem::NotTrusted { project: own, program: "Fixture".into() });
    assert_eq!(project_of(&window, &inner.join("a.txt")), refused);
    window.call(shared::trust(&folder));
    let found = |path: &Path, environment: Option<&Path>| {
        let environment = environment.map(text);
        Ok(Answer::Project { folder: text(&folder), path: text(path), environment })
    };
    assert_eq!(project_of(&window, &inner.join("a.txt")), found(&inner.join("a.txt"), None));
    let environment = folder.join(".venv");
    shared::environment(&environment);
    for path in [&inner, &folder] {
        assert_eq!(project_of(&window, path), found(path, Some(&environment)));
    }
    let other = Call::ProjectFor { plugin: "other".into(), path: text(&folder) };
    window.call(other);
    assert_eq!(window.next(), Err(Problem::UnknownPlugin));
    window.close();
}

#[test]
fn a_command_in_a_file_also_opens_its_project_to_the_plugin() {
    let place = Place::new("git");
    let message = ToPlugin::RunAt {
        command: format!("list {}", place.folder.join("src").display()),
        place: DocumentPlace { document: DocumentId(1), position: 0 },
        project: Some(place.project()),
    };
    let message = encode(&message).unwrap();
    place.window.call(Call::ToPlugin { plugin: PLUGIN.into(), message });
    assert_eq!(place.window.say(), "a.txt");
    place.window.stop();
}

#[test]
fn a_plugin_reads_only_the_project_of_its_command() {
    let place = Place::new("git");
    let own = |name: &str| place.folder.join(name).to_str().unwrap().to_owned();
    assert_eq!(place.ask("where"), format!("where {:?}", place.project()));
    assert_eq!(place.ask(&format!("read {}", own("src/a.txt"))), "Ok(Content(3))");
    assert_eq!(place.ask(&format!("list {}", own("src"))), "a.txt");
    let trusted = place.data.join("trusted");
    let said = place.ask(&format!("read {}", trusted.display()));
    assert_eq!(said, format!("{} is not in the project", trusted.display()));
    fs::remove_file(&trusted).unwrap();
    let said = place.ask(&format!("read {}", own("src/a.txt")));
    assert!(said.ends_with("is not trusted"), "{said}");
    assert!(place.ask("start git --version").ends_with("is not trusted"));
    place.window.stop();
}

#[test]
fn a_plugin_runs_only_the_programs_that_the_user_has_allowed() {
    let data = tempfile::tempdir().unwrap();
    let window = Window::open(data.path(), &package("1.0.0", "programs = ['git', 'tool']"));
    let refused = |programs: &[&str]| {
        let (plugin, name) = (PLUGIN.into(), "Fixture".into());
        let programs = programs.iter().map(|&program| program.into()).collect();
        Err(Problem::NotAllowed { plugin, name, programs })
    };
    let allow = |program: &str| {
        let programs = vec![program.to_owned()];
        window.call(Call::Allow { plugin: PLUGIN.into(), programs });
    };
    window.start();
    assert_eq!(window.next(), refused(&["git", "tool"]));
    allow("sh");
    assert_eq!(window.next(), Err(Problem::UnknownPlugin), "the manifest does not have this one");
    allow("git");
    window.start();
    assert_eq!(window.next(), refused(&["tool"]));
    allow("tool");
    window.start();
    window.say();
    window.stop();
    // The same code from a file needs its own approval.
    let own = shared::bring_file(&package("1.0.1", "programs = ['git', 'tool']"));
    let window = Window::with(data.path(), own, &[]);
    window.start();
    assert_eq!(window.next(), refused(&["git", "tool"]));
    window.close();

    let place = Place::new("git");
    assert_eq!(place.ask("start sh -c ls"), "Err(NotAllowed)");
    assert_eq!(place.ask("terminal sh -c ls"), "Err(NotAllowed)");
    place.window.stop();
}

#[test]
fn a_program_returns_its_output_and_its_exit_code() {
    let place = Place::new("git");
    place.run("start git --version");
    let (output, end) = place.output();
    assert!(output.starts_with("git version "), "{output}");
    assert_eq!(end, "Ok(Exited(Some(0)))");
    place.run("start git no-such-command");
    let (output, end) = place.output();
    assert!(output.contains("no-such-command"), "{output}");
    assert_eq!(end, "Ok(Exited(Some(1)))");
    place.window.stop();
    let place = Place::new("no-such-program");
    assert_eq!(place.ask("start no-such-program"), "no-such-program is not installed");
    place.window.stop();
}

#[test]
fn the_window_runs_a_command_in_the_terminal() {
    let place = Place::new("git");
    place.run("terminal git status");
    match place.window.message() {
        FromPlugin::Call { call: PluginCall::RunInTerminal(program), .. } => {
            let folder = place.folder.to_str().unwrap();
            assert_eq!((&*program.name, &*program.folder), ("git", folder));
            assert_eq!(program.arguments, ["status"]);
        }
        other => panic!("{other:?}"),
    }
    place.window.stop();
}

/// Tests with a shell script as the program.
#[cfg(unix)]
mod script {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use super::*;

    /// Returns a project with a script `tool` in its environment.
    fn with_script(text: &str) -> Place {
        let place = Place::new("tool");
        let path = place.folder.join(".venv/bin/tool");
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        place
    }

    /// Whether a process runs. A process without a parent can stay in the process table.
    fn runs(process: &str) -> bool {
        let state = fs::read_to_string(format!("/proc/{process}/stat")).unwrap_or_default();
        state.rsplit(") ").next().is_some_and(|rest| !rest.is_empty() && !rest.starts_with('Z'))
    }

    /// Writes the numbers of the script and of a program that it starts, and waits. The script does
    /// not end at the first request.
    const LASTING: &str =
        "trap '' TERM\nsleep 1000 &\necho $$ $! > numbers\necho ready\nwait\nwait";

    fn numbers(place: &Place) -> Vec<String> {
        let text = fs::read_to_string(place.folder.join("numbers")).unwrap();
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn wait_for_the_end_of(processes: &[String]) {
        let start = Instant::now();
        while processes.iter().any(|process| runs(process)) {
            assert!(start.elapsed() < LONG, "{processes:?} run");
            sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_program_runs_in_the_environment_of_the_project() {
        let place =
            with_script("echo $VIRTUAL_ENV; echo $FIXTURE; pwd; cat; echo \"$1\" >&2; exit 7");
        place.run("start tool one");
        let (output, end) = place.output();
        let mut lines: Vec<_> = output.lines().collect();
        lines.sort_unstable();
        let folder = place.folder.to_str().unwrap();
        let mut expected = [&format!("{folder}/.venv"), "set", folder, "one"];
        expected.sort_unstable();
        assert_eq!(lines, expected);
        assert_eq!(end, "Ok(Exited(Some(7)))");
        place.window.stop();
    }

    #[test]
    fn the_output_arrives_while_the_program_runs_and_a_stop_ends_all_processes() {
        let place = with_script(LASTING);
        assert_eq!(place.ask("start tool"), "Output ready\n");
        let processes = numbers(&place);
        assert!(processes.len() == 2 && processes.iter().all(|process| runs(process)));
        place.run("stop tool");
        assert_eq!(place.window.say(), "Ok(Exited(Some(137)))");
        wait_for_the_end_of(&processes);
        place.window.stop();
    }

    #[test]
    fn a_program_can_end_itself_after_a_stop() {
        let place = with_script("trap 'echo saved; exit 5' TERM\necho ready\nsleep 1000 &\nwait");
        assert_eq!(place.ask("start tool"), "Output ready\n");
        place.run("stop tool");
        assert_eq!(place.output(), ("saved\n".into(), "Ok(Exited(Some(5)))".into()));
        place.window.stop();
    }

    #[test]
    fn a_program_ends_with_its_plugin_and_with_the_window() {
        let place = with_script(LASTING);
        assert_eq!(place.ask("start tool"), "Output ready\n");
        let processes = numbers(&place);
        place.window.stop();
        wait_for_the_end_of(&processes);

        let place = with_script(LASTING);
        assert_eq!(place.ask("start tool"), "Output ready\n");
        let processes = numbers(&place);
        place.window.close();
        wait_for_the_end_of(&processes);
    }

    /// Returns the process of the background host for a data folder.
    fn background(data: &Path) -> String {
        let variable = format!("TEXT_EDITOR_DATA={}", data.display());
        let is_own = |process: &PathBuf| {
            let read = |name: &str| fs::read(process.join(name)).unwrap_or_default();
            let (words, variables) = (read("cmdline"), read("environ"));
            words.ends_with(b"\0background\0")
                && variables.split(|byte| *byte == 0).any(|own| own == variable.as_bytes())
        };
        let mut processes = fs::read_dir("/proc").unwrap().map(|entry| entry.unwrap().path());
        let process = processes.find(is_own).unwrap();
        process.file_name().unwrap().to_str().unwrap().to_owned()
    }

    #[test]
    fn a_program_ends_after_a_crash_of_the_background_host() {
        let place = with_script(LASTING);
        assert_eq!(place.ask("start tool"), "Output ready\n");
        let processes = numbers(&place);
        let host = background(&place.data);
        assert!(Command::new("kill").args(["-KILL", &host]).status().unwrap().success());
        wait_for_the_end_of(&processes);
        place.window.close();
    }

    #[test]
    fn a_program_leaves_no_process_behind() {
        let place = with_script("sleep 1000 > /dev/null 2>&1 &\necho $! > numbers");
        assert_eq!(place.ask("start tool"), "Ok(Exited(Some(0)))");
        wait_for_the_end_of(&numbers(&place));
        place.window.stop();
    }

    #[test]
    fn a_program_waits_for_a_slow_plugin() {
        // The plugin reads nothing for two seconds, and the script notes how far it gets.
        let place = with_script(
            "i=0\nwhile [ $i -lt 400 ]; do\n  head -c 32768 /dev/zero\n  i=$((i+1))\n  \
             echo $i > count\ndone",
        );
        place.run("start tool");
        let message = ToPlugin::Run { command: "sleep 2".into(), place: None };
        let message = encode(&message).unwrap();
        place.window.call(Call::ToPlugin { plugin: PLUGIN.into(), message });
        sleep(Duration::from_secs(1));
        let count = || -> u32 {
            let text = fs::read_to_string(place.folder.join("count")).unwrap_or_default();
            text.trim().parse().unwrap_or_default()
        };
        let before = count();
        let (output, end) = place.output();
        assert!(before < 400, "the output of {before} parts would wait in the memory");
        assert_eq!((output.len(), &*end), (400 * 32768, "Ok(Exited(Some(0)))"));
        place.window.stop();
    }
}

#[test]
fn the_window_opens_only_files_of_the_project_for_a_plugin() {
    let place = Place::new("git");
    let (inside, outside) = (place.folder.join("src/new.md"), place.data.join("allowed"));
    let outside = outside.to_str().unwrap();
    assert_eq!(
        place.ask(&format!("document {outside}")),
        format!("{outside} is not in the project")
    );
    let path = inside.to_str().unwrap().to_owned();
    place.run(&format!("document {path}"));
    let FromPlugin::Call { call, .. } = place.window.message() else { panic!("no call") };
    assert_eq!(call, PluginCall::OpenDocument { path });
    place.window.stop();
}
