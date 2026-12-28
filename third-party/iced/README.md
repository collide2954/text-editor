# iced with the patches of text-editor

text-editor corrects faults of iced in iced itself and does not work around them in its own code. This folder contains the patches and the crates that they change. The [patch for cosmic-text](../cosmic-text/README.md) has the same form.

| Path | Content |
| --- | --- |
| `crates.txt` | The commit of iced with the released crates, and the version, the folder and the SHA-256 of each crate |
| `patches/` | One patch for each change, in the format of `git format-patch` |
| `iced_*/` | The released crates with the patches. A script writes these folders. |
| `LICENSE` | The MIT License of iced |

The root `Cargo.toml` uses the changed crates in its section `[patch.crates-io]`. All other crates of iced come from crates.io. A changed file starts with a comment that says so.

## The patches

| Patch | Effect |
| --- | --- |
| Send the cursor to an input method that opens | The candidate window opens at the cursor. Without the patch, an input method that opens after the first frame does not receive the position until the cursor moves. |
| Keep the light or dark mode after a window opens on Linux | iced keeps the mode that it has read from the desktop. Without the patch, it forgets the mode when a window opens, and reports the mode `None`. |
| Clip an image to its own area in the software renderer | A picture that has scrolled partly out of its area does not cover the lines next to it. |
| Join changed areas that overlap in the software renderer | The software renderer draws each pixel about once per frame. Without the patch, a key press with two files side by side drew the panes up to eight times. |
| Allow a method that futures has deprecated | The build shows no warnings from `iced_winit`. |

## Rules

- Do not change the files in the `iced_*` folders. Change a patch, then run the script. CI checks that the crates agree with the patches.
- A patch has its own tests, which fail without it. A patch that changes no behavior needs none.
- A patch that makes the documentation of iced wrong also corrects it.
- A patch is about one subject, so that it is easy to move to the next version.
- A new patch gets a row in the table above.
- If a correction is newer in iced, the patch keeps the name of its author, and its message has the commit.
- A patch cannot change a `Cargo.toml` file, because crates.io writes a different one.

## Change a patch

1. Clone iced with the patches. Each patch is one commit:

   ```sh
   bash .github/scripts/iced-patches.sh open iced ../iced-patched
   ```

   Make a new clone each time. An old one does not have the later changes to the patches, so they would be lost.

2. Change the code and its tests in the clone, and commit them. To change an existing patch, use `git commit --fixup` and `git rebase --interactive --autosquash`.
3. Run the tests in the clone:

   ```sh
   cargo test --locked --lib --package iced_graphics --package iced_tiny_skia --package iced_winit --features iced_tiny_skia/image
   ```

4. Write the commits into this folder:

   ```sh
   bash .github/scripts/iced-patches.sh save iced ../iced-patched
   ```

5. Run the tests of text-editor.

## Move to a new version of iced

1. Clone iced with the patches, as above.
2. Fetch the commit of the new release, and move the patches to it:

   ```sh
   git fetch --depth 1 origin NEW
   git rebase --onto NEW OLD
   ```

   `OLD` is the commit in `crates.txt`. The file `.cargo_vcs_info.json` in a released crate has the new one.

3. If Git stops at a conflict, correct the code, then run `git rebase --continue`. If iced has its own correction now, remove the patch with `git rebase --skip`, and remove its row from the table.
4. Write the new commit, the versions and the digests into `crates.txt`.
5. Run the tests, then save the patches, as above.
