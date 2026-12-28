#!/usr/bin/env bash
set -euo pipefail

scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0

fail() {
  echo "Failed: $1."
  failures=$((failures + 1))
}

export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@localhost
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@localhost

# A repository with two releases of the crate "one". The second release adds a line above the
# changed line.
upstream="${work}/upstream"
mkdir -p "${upstream}/first/src" "${upstream}/second" "${work}/files" "${work}/bin"
git init --quiet "${upstream}"
publish() {
  git -C "${upstream}" add --all
  git -C "${upstream}" commit --quiet --message "Version $1"
  rm -rf "${work}/one-$1"
  cp -R "${upstream}/first" "${work}/one-$1"
  echo "[package]" > "${work}/one-$1/Cargo.toml"
  echo "a lock file" > "${work}/one-$1/Cargo.lock"
  tar -czf "${work}/files/one-$1.crate" -C "${work}" "one-$1"
}
printf 'one\ntwo\nthree\nfour\nfive\n' > "${upstream}/first/src/lib.rs"
echo 'other' > "${upstream}/first/src/other.rs"
echo 'the terms' > "${upstream}/first/LICENSE-MIT"
echo 'a picture' > "${upstream}/first/picture"
echo 'second' > "${upstream}/second/lib.rs"
publish 1.0.0
old="$(git -C "${upstream}" rev-parse HEAD)"
printf 'zero\none\ntwo\nthree\nfour\nfive\n' > "${upstream}/first/src/lib.rs"
publish 1.1.0
new="$(git -C "${upstream}" rev-parse HEAD)"

cat > "${work}/bin/curl" << EOF
#!/usr/bin/env bash
cp "${work}/files/\$(basename "\${*: -1}")" "\$3"
EOF
chmod +x "${work}/bin/curl"
export PATH="${work}/bin:${PATH}"

list() {
  echo "source file://${upstream} $1"
  echo "# crate version folder sha256"
  echo "one $2 first $(sha256sum "${work}/files/one-$2.crate" | cut -d ' ' -f 1)"
}

root="${work}/editor"
folder="${root}/third-party/iced"
mkdir -p "${root}/.github/scripts" "${folder}/patches"
cp "${scripts}/iced-patches.sh" "${root}/.github/scripts/"
script="${root}/.github/scripts/iced-patches.sh"
list "${old}" 1.0.0 > "${folder}/crates.txt"
cat > "${folder}/patches/0001-Change-a-line.patch" << 'EOF'
From 0000000000000000000000000000000000000000 Mon Sep 17 00:00:00 2001
From: Another Author <another@localhost>
Date: Mon, 28 Dec 2026 08:00:00 +0000
Subject: [PATCH] Change a line and use a subject that is so long that it takes
 two lines

diff --git a/first/src/lib.rs b/first/src/lib.rs
--- a/first/src/lib.rs
+++ b/first/src/lib.rs
@@ -1,5 +1,5 @@
 one
 two
 three
-four
+changed
 five
EOF
subject="Change a line and use a subject that is so long that it takes two lines"
echo "| ${subject} | The effect. |" > "${folder}/README.md"
lock() {
  printf '[[package]]\nname = "one"\nversion = "1.0.0"\n%s' "$1" > "${root}/Cargo.lock"
}
lock ""
notice="// text-editor changed this file. See third-party/iced/README.md."

bash "${script}" build
[[ "$(cat "${folder}/one/src/lib.rs")" == "$(printf '%s\none\ntwo\nthree\nchanged\nfive' "${notice}")" ]] \
  || fail "a changed file has the patch and a notice"
[[ "$(cat "${folder}/one/src/other.rs")" == "other" ]] || fail "other files stay the same"
[[ "$(ls "${folder}/one")" == "$(printf 'Cargo.toml\nLICENSE-MIT\nsrc')" ]] \
  || fail "a crate has only its source, its manifest and its license"

bash "${script}" check > /dev/null || fail "crates that agree with the patches are correct"

mv "${folder}/README.md" "${work}/README.md"
echo "| Another patch | The effect. |" > "${folder}/README.md"
if bash "${script}" check > /dev/null 2>&1; then fail "a patch without a row in the README is an error"; fi
mv "${work}/README.md" "${folder}/README.md"

echo "by hand" >> "${folder}/one/src/other.rs"
if bash "${script}" check > /dev/null 2>&1; then fail "a change by hand is an error"; fi
bash "${script}" build

lock 'source = "registry+https://github.com/rust-lang/crates.io-index"'
if bash "${script}" check > /dev/null 2>&1; then fail "the use of an official crate is an error"; fi
lock ""

sed -i 's/[0-9a-f]*$/0000/' "${folder}/crates.txt"
if bash "${script}" build 2> /dev/null; then fail "a file with a different digest is an error"; fi
list "${old}" 1.0.0 > "${folder}/crates.txt"

sed 's|first/|second/|g; s|src/||g' "${folder}/patches/0001-Change-a-line.patch" > "${folder}/patches/0002-Other.patch"
if bash "${script}" build 2> /dev/null; then fail "a patch for a crate that is not in the list is an error"; fi
rm "${folder}/patches/0002-Other.patch"

clone="${work}/clone"
bash "${script}" open iced "${clone}"
[[ "$(git -C "${clone}" log --format='%an: %s' "${old}..HEAD")" == "Another Author: ${subject}" ]] \
  || fail "a clone has one commit for each patch, with its author"

git -C "${clone}" fetch --quiet --depth 1 origin "${new}"
git -C "${clone}" rebase --quiet --onto "${new}" "${old}"
list "${new}" 1.1.0 > "${folder}/crates.txt"
bash "${script}" save iced "${clone}"
[[ "$(cat "${folder}/one/src/lib.rs")" == "$(printf '%s\nzero\none\ntwo\nthree\nchanged\nfive' "${notice}")" ]] \
  || fail "the new release has the patch"
grep -q -x 'From: Another Author <another@localhost>' "${folder}"/patches/0001-*.patch \
  || fail "a saved patch keeps its author"
bash "${script}" check > /dev/null || fail "the saved patches agree with the crates"

cp -R "${folder}" "${root}/third-party/cosmic-text"
bash "${script}" build
[[ "$(head -n 1 "${root}/third-party/cosmic-text/one/src/lib.rs")" == "${notice/iced/cosmic-text}" ]] \
  || fail "the notice names the folder of the project"
echo "by hand" >> "${root}/third-party/cosmic-text/one/src/other.rs"
if bash "${script}" check > /dev/null 2>&1; then fail "a check includes all projects"; fi

if bash "${script}" 2> /dev/null; then fail "the script needs a command"; fi
if bash "${script}" open iced 2> /dev/null; then fail "the command needs a folder"; fi
if bash "${script}" open other "${work}/other" 2> /dev/null; then fail "a project that is not known is an error"; fi

if [[ "${failures}" -ne 0 ]]; then
  echo "${failures} patch tests failed."
  exit 1
fi
echo "All patch tests passed."
