use std::path::Path;
use std::process::Command;

use crate::grammar::Result;

/// Checks the comments, the messages and the README with the rules of the `prose-style` repository.
pub fn check(root: &Path, rules: &Path) -> Result<String> {
    let manifest = rules.join("pixi.toml");
    if !manifest.is_file() {
        return Err(format!(
            "no prose-style repository in {}, so pass its folder: cargo xtask prose FOLDER",
            rules.display()
        )
        .into());
    }
    let pixi = || {
        let mut command = Command::new("pixi");
        command.args(["run", "--manifest-path"]).arg(&manifest);
        command
    };
    let folders = ["crates", "plugins", "xtask"].map(|folder| root.join(folder));
    let code = pixi().arg("source").args(folders).status()?;
    let config = rules.join(".vale.ini");
    let mut vale = pixi();
    vale.args(["vale", "--no-global", "--config"]).arg(config).arg(root.join("README.md"));
    if code.success() && vale.status()?.success() {
        Ok("The prose follows the rules".into())
    } else {
        Err("The prose check failed".into())
    }
}
