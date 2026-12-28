# cosmic-text with the patch of text-editor

iced uses cosmic-text to shape and draw text. This folder has the same form as the one for [iced](../iced/README.md), which also has the rules and the steps to change a patch. The name of this project for the script is `cosmic-text`.

cosmic-text has the MIT License or the Apache License 2.0. Both are in the folder of the crate.

| Patch | Effect |
| --- | --- |
| fix: don't panic on lines with mixed-direction paragraph separators | A line with text from left to right, a character that ends a paragraph and text from right to left does not end the program. Nikita T. wrote the correction for cosmic-text ([1e0074c](https://github.com/pop-os/cosmic-text/commit/1e0074c83926041c16f9ee76afafe91819927013)), which is newer than version 0.15. |

Remove the patch when iced uses a version of cosmic-text with this correction.

Git LFS has the fonts and the pictures for the tests:

```sh
bash .github/scripts/iced-patches.sh open cosmic-text ../cosmic-text-patched
cd ../cosmic-text-patched
git lfs pull
cargo test
```
