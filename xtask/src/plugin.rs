use std::path::Path;
use std::process::Command;
use std::{env, fs};

use text_editor_plugin::{
    Head, Manifest, SOURCE, file_name, files_in, hex, pack, plugin_folder, sha256,
};

use crate::grammar::{self, Result};

/// The platform of the code of a plugin.
const TARGET: &str = "wasm32-wasip2";
/// The file with the licenses of the crates in the code of a plugin.
const LICENSES: &str = "LICENSES";

/// Writes the release files of a plugin and returns the file name of its package. The code of a plugin
/// is the crate `wasm-plugin-ID` in its folder.
pub fn release(plugins: &Path, id: &str, out: &Path) -> Result<String> {
    grammar::check_all(plugins)?;
    let folder = plugin_folder(plugins, id)?;
    let mut files = files_in(&folder)?;
    let manifest = fs::read(folder.join("plugin.toml"))?;
    let Manifest { id: own, version, code, .. } = Manifest::read(str::from_utf8(&manifest)?)?;
    if own != id {
        return Err(format!("the id in {} is {own}", folder.display()).into());
    }
    if let Some(code) = code {
        let root = plugins.parent().unwrap_or(plugins);
        files.insert(code.wasm, build(root, id)?);
        files.insert(LICENSES.into(), licenses(root, &folder, id)?);
    }
    let (_, bytes) = pack(&files)?;
    let name = file_name(id, &version);
    let line = |name: &str, bytes: &[u8]| format!("{}  {name}\n", hex(&sha256(bytes)));
    let sums = line(&name, &bytes) + &line("plugin.toml", &manifest);
    fs::create_dir_all(out)?;
    fs::write(out.join(&name), bytes)?;
    fs::write(out.join("plugin.toml"), manifest)?;
    fs::write(out.join("SHA256SUMS"), sums)?;
    Ok(name)
}

/// Returns the code of a plugin.
fn build(root: &Path, id: &str) -> Result<Vec<u8>> {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    let package = format!("wasm-plugin-{id}");
    cargo.args(["build", "--locked", "--release", "--package", &package, "--target", TARGET]);
    if !cargo.current_dir(root).status()?.success() {
        return Err(format!("the build of {package} failed").into());
    }
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), Into::into);
    let name = format!("{}.wasm", package.replace('-', "_"));
    Ok(fs::read(root.join(target).join(TARGET).join("release").join(name))?)
}

/// Returns the licenses of all crates in the code of a plugin.
fn licenses(root: &Path, folder: &Path, id: &str) -> Result<Vec<u8>> {
    let manifest = folder.join(SOURCE).join("Cargo.toml");
    let mut about = Command::new("cargo-about");
    about.args(["generate", "--locked", "--fail", "--target", TARGET, "--manifest-path"]);
    let output = about.arg(manifest).arg("about.hbs").current_dir(root).output();
    let output = output.map_err(|error| format!("cargo-about cannot run: {error}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("the licenses of {id} are not complete:\n{error}").into());
    }
    // `cargo about` uses a template without names if it cannot download a license.
    if String::from_utf8_lossy(&output.stdout).contains("<year>") {
        return Err(format!("a license of {id} lacks its names").into());
    }
    Ok(output.stdout)
}

/// Checks whether the plugin of a manifest is compatible with this version of the editor.
pub fn fits(manifest: &Path) -> Result<String> {
    let head = Head::read(&fs::read_to_string(manifest)?)?;
    match head.misfit() {
        Some(misfit) => Err(misfit.into()),
        None => Ok(format!("{} {} is compatible with this editor", head.id, head.version)),
    }
}

#[cfg(test)]
mod tests {
    use text_editor_plugin::Package;

    use super::*;

    fn plugins() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins")
    }

    #[test]
    fn a_plugin_is_packed_the_same_way_twice() {
        let out = tempfile::tempdir().unwrap();
        let (first, second) = (out.path().join("1"), out.path().join("2"));
        let name = release(&plugins(), "rust", &first).unwrap();
        assert_eq!(release(&plugins(), "rust", &second).unwrap(), name);
        for file in [name.as_str(), "plugin.toml", "SHA256SUMS"] {
            let bytes = fs::read(first.join(file)).unwrap();
            assert_eq!(bytes, fs::read(second.join(file)).unwrap(), "{file}");
        }
        let bytes = fs::read(first.join(&name)).unwrap();
        let package = Package::read(&bytes).unwrap();
        assert_eq!(name, format!("rust-{}.tar.gz", package.manifest.version));
        assert!(package.file("grammar/LICENSE").is_ok() && package.file("LICENSE").is_ok());
        let sums = fs::read_to_string(first.join("SHA256SUMS")).unwrap();
        assert!(sums.contains(&format!("{}  {name}\n", hex(&sha256(&bytes)))));
    }

    #[test]
    fn a_plugin_for_another_interface_does_not_fit() {
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("plugin.toml");
        let text = fs::read_to_string(plugins().join("languages/rust/plugin.toml")).unwrap();
        fs::write(&file, &text).unwrap();
        assert!(fits(&file).is_ok());
        fs::write(&file, text.replace("^1.2", "^9.0")).unwrap();
        assert!(fits(&file).unwrap_err().to_string().contains("^9.0"));
    }

    #[test]
    fn a_plugin_that_is_not_there_is_an_error() {
        let out = tempfile::tempdir().unwrap();
        assert!(release(&plugins(), "other", out.path()).is_err());
    }
}
