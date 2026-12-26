//! Tests with a real Python, of which some also need the real kernel.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::process::Command;
use std::time::Duration;
use std::{env, fs, thread};

use text_editor_interface::Program;
use wasm_plugin_studio::kernel::{End, Form, Output, Stop, Told, own};

use shared::session::Session;

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Is in the place of `ipykernel.ipkernel`.
const KERNEL: &str = "
class IPythonKernel:
    async def interrupt_request(self, *arguments):
        print('replied', *arguments, flush=True)
";

/// Is in the place of `jupyter_client.session`.
const SESSION: &str = "
class Session:
    def __init__(self, **_):
        pass
";

/// Is in the place of `traitlets`.
const TRAITS: &str = "
def default(name):
    return lambda function: function
";

/// Is in the place of `ipykernel.kernelapp`. It plays Windows on every system, and uses the functions
/// of the kernel in the order of the real one.
const APP: &str = "
import asyncio
import os
import signal
import subprocess
import sys
import threading
import time

CODE = 'import os; print(\"TEXT_EDITOR_KERNEL\" in os.environ)'


class IPKernelApp:
    shell_port, control_port, stdin_port, iopub_port = 1, 2, 3, 4

    @classmethod
    def launch_instance(cls, argv, kernel_class, **_):
        app = cls()
        app.init_connection_file()
        app.write_connection_file()
        subprocess.run([sys.executable, '-c', CODE])
        os.name = 'nt'
        kernel = kernel_class()

        runs = []

        def reply():
            asyncio.run(kernel.interrupt_request(5))

        def reply_during_code():
            # A signal during the start of this thread would stop the code of `threading`.
            while not runs:
                time.sleep(0.01)
            reply()

        signal.signal(signal.SIGINT, signal.SIG_IGN)
        first = threading.Thread(target=reply)
        first.start()
        first.join()
        print('waits', flush=True)
        signal.signal(signal.SIGINT, signal.default_int_handler)
        second = threading.Thread(target=reply_during_code)
        second.start()
        try:
            runs.append(True)
            while True:
                time.sleep(0.01)
        except KeyboardInterrupt:
            # Two threads that print at the same time can mix their lines.
            second.join()
            print('interrupted', flush=True)

    def load_connection_info(self, info):
        print(sorted(info), flush=True)
";

/// Runs the script with these modules in the place of `ipykernel`.
fn start(kernel: &str, app: &str) -> (Option<i32>, String, String) {
    let folder = tempfile::tempdir().unwrap();
    let modules = folder.path().join("modules");
    for (name, code) in [
        ("ipykernel/__init__.py", ""),
        ("ipykernel/ipkernel.py", kernel),
        ("ipykernel/kernelapp.py", app),
        ("jupyter_client/__init__.py", ""),
        ("jupyter_client/session.py", SESSION),
        ("traitlets.py", TRAITS),
    ] {
        let path = modules.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, code).unwrap();
    }
    // A file beside the document can have the name of a module.
    fs::write(folder.path().join("json.py"), "raise SystemError").unwrap();
    let mut command = Command::new(PYTHON);
    command.args(own("").arguments).current_dir(&folder).env("PYTHONPATH", modules);
    let output = command.env("TEXT_EDITOR_KERNEL", r#"{"key": "a", "ip": "b"}"#).output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace('\r', "");
    (output.status.code(), text(&output.stdout), text(&output.stderr))
}

#[test]
fn the_script_hides_the_key_and_interrupts_the_code() {
    let (code, output, errors) = start(KERNEL, APP);
    let lines: Vec<&str> = output.lines().collect();
    let first = ["['ip', 'key']", "kernel 1 2 4", "False", "replied 5"];
    assert_eq!(lines, [&first[..], &["waits", "replied 5", "interrupted"]].concat(), "{errors}");
    assert_eq!(code, Some(0));
}

#[test]
fn an_old_kernel_is_refused() {
    let (code, _, errors) = start("class IPythonKernel: pass", APP);
    assert_eq!((code, errors.trim()), (Some(1), "The kernel needs ipykernel 6.9 or later"));
}

#[test]
fn a_python_without_the_kernel_is_known() {
    let mut program = Program { name: PYTHON.into(), ..own(".") };
    // Python then does not find any installed package.
    program.arguments.splice(0..0, ["-S".into(), "-E".into()]);
    assert_eq!(Session::new(program).stopped(), Stop::NoKernel);
}

/// Starts the kernel of the environment in `TEXT_EDITOR_PYTHON`. The folder `python` beside this file
/// has the one of the checks.
fn real() -> Session {
    let environment = env::var("TEXT_EDITOR_PYTHON").unwrap();
    let program = if cfg!(windows) { "python.exe" } else { "bin/python" };
    Session::new(Program { name: format!("{environment}/{program}"), ..own(".") })
}

/// Returns the value of code.
fn value(session: &Session, code: &str) -> String {
    let (outputs, _) = session.run(1, code);
    let [Output::Shown(shown)] = &outputs[..] else { panic!("{outputs:?}") };
    assert_eq!(shown.form, Form::Text);
    shown.text.to_string()
}

#[test]
#[ignore = "it needs ipykernel"]
fn the_real_kernel_is_interrupted_and_ends() {
    let mut session = real();
    assert_eq!(value(&session, "import sys; '' in sys.path"), "True");
    assert_eq!(value(&session, "sys.stdin.read()"), "''");
    assert_eq!(value(&session, "import os; 'TEXT_EDITOR_KERNEL' in os.environ"), "False");
    for endless in ["while True: pass", "import time; time.sleep(1000)"] {
        session.kernel().run(1, &format!("print(1)\n{endless}"));
        session.printed(1);
        // The text can arrive before the code sleeps.
        thread::sleep(Duration::from_millis(200));
        session.kernel().interrupt();
        let (outputs, end) = session.done(1);
        assert_eq!(end, End::Failed);
        let Some(Output::Fault(fault)) = outputs.last() else { panic!("{outputs:?}") };
        assert_eq!(fault.name, "KeyboardInterrupt");
    }
    // The request must not overtake the code.
    for _ in 0..20 {
        session.kernel().run(1, "while True: pass");
        session.kernel().interrupt();
        assert_eq!(session.done(1).1, End::Failed);
    }
    // An expression of the editor can also take too long.
    session.kernel().ask(1, "all(True for _ in iter(int, 1))");
    thread::sleep(Duration::from_millis(500));
    session.kernel().interrupt();
    let Told::Answered(1, Err(error)) = session.next() else { panic!() };
    assert!(error.starts_with("KeyboardInterrupt"), "{error}");
    // The kernel has kept its values.
    assert_eq!(value(&session, "'' in sys.path"), "True");
    session.close();
    assert_eq!(session.told.iter().last(), Some(Told::Stopped(Stop::Closed)));
}

#[test]
#[ignore = "it needs ipykernel"]
fn text_that_is_not_unicode_ends_no_run() {
    let session = real();
    let (outputs, end) = session.run(1, r#"print("a\udcffb")"#);
    let [Output::Text { text, .. }] = &outputs[..] else { panic!("{outputs:?}") };
    assert_eq!((&**text, end), ("a\u{fffd}b\n", End::Finished));
    for code in [r#"raise ValueError("bad \udcff name")"#, r#"raise ValueError("bad \ud800 name")"#]
    {
        let (outputs, end) = session.run(1, code);
        let Some(Output::Fault(fault)) = outputs.last() else { panic!("{outputs:?}") };
        assert!(end == End::Failed && !fault.name.is_empty(), "{fault:?}");
        println!("{}: {}", fault.name, fault.value);
    }
}

#[test]
#[ignore = "it needs ipykernel"]
fn an_output_that_is_too_large_does_not_leave_the_kernel() {
    let session = real();
    let page = "from IPython.display import HTML, display\nlarge = 'x' * (65 << 20)\n";
    for (code, count) in [("display(HTML(large))", 1), ("print(large)\ndisplay(HTML('a'))", 2)] {
        let (outputs, end) = session.run(1, &format!("{page}{code}"));
        assert_eq!((outputs.len(), end), (count, End::Finished));
        let Output::Shown(shown) = &outputs[0] else { panic!("{:?}", outputs[0]) };
        let Form::TooLarge(size) = shown.form else { panic!("{shown:?}") };
        assert!((65 << 20..66 << 20).contains(&size), "{size}");
    }
}

#[test]
#[ignore = "it needs ipykernel"]
fn a_reply_that_is_too_large_ends_the_run() {
    let session = real();
    let (outputs, end) = session.run(1, "raise ValueError('x' * (65 << 20))");
    let [Output::Shown(shown), Output::Fault(fault)] = &outputs[..] else { panic!("{end:?}") };
    assert!(matches!(shown.form, Form::TooLarge(_)));
    assert_eq!((&*fault.name, end), ("ValueError", End::Failed));
    assert!(fault.value.starts_with("The text has "), "{}", fault.value);
    session.kernel().ask(2, "'x' * (65 << 20)");
    let Told::Answered(2, Err(error)) = session.next() else { panic!() };
    assert!(error.starts_with("TooLarge: The text has "), "{error}");
}

#[test]
#[ignore = "it needs ipykernel"]
fn a_kernel_that_exits_says_so() {
    let session = real();
    session.kernel().run(1, "import os; os._exit(3)");
    assert_eq!(session.done(1).1, End::Lost);
    assert_eq!(session.stopped(), Stop::Ended("exit code 3".into()));
}
