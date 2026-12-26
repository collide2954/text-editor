use std::fs;
use std::path::Path;

use text_editor_plugin::{Head, file_name, hex, pack_folder, sha256};

use crate::grammar::{self, Result};

/// Writes the release files of a plugin and returns the file name of its package.
pub fn pack(plugins: &Path, id: &str, out: &Path) -> Result<String> {
    grammar::check_all(plugins)?;
    let folder = plugins.join(id);
    let (package, bytes) = pack_folder(&folder)?;
    if package.manifest.id != id {
        return Err(format!("the id in {} is {}", folder.display(), package.manifest.id).into());
    }
    let name = file_name(id, &package.manifest.version);
    let manifest = fs::read(folder.join("plugin.toml"))?;
    let line = |name: &str, bytes: &[u8]| format!("{}  {name}\n", hex(&sha256(bytes)));
    let sums = line(&name, &bytes) + &line("plugin.toml", &manifest);
    fs::create_dir_all(out)?;
    fs::write(out.join(&name), bytes)?;
    fs::write(out.join("plugin.toml"), manifest)?;
    fs::write(out.join("SHA256SUMS"), sums)?;
    Ok(name)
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
        let name = pack(&plugins(), "rust", &first).unwrap();
        assert_eq!(pack(&plugins(), "rust", &second).unwrap(), name);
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
        let text = fs::read_to_string(plugins().join("rust/plugin.toml")).unwrap();
        fs::write(&file, &text).unwrap();
        assert!(fits(&file).is_ok());
        fs::write(&file, text.replace("^1.2", "^9.0")).unwrap();
        assert!(fits(&file).unwrap_err().to_string().contains("^9.0"));
    }

    #[test]
    fn a_plugin_that_is_not_there_is_an_error() {
        let out = tempfile::tempdir().unwrap();
        assert!(pack(&plugins(), "other", out.path()).is_err());
    }
}
