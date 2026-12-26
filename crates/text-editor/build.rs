//! Adds the icon and the version to the Windows program.

use std::{env, io};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=windows/text-editor.ico");
    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("windows/text-editor.ico");
        resource.set("ProductName", "Text Editor").set("FileDescription", "Text Editor");
        resource.compile()?;
    }
    Ok(())
}
