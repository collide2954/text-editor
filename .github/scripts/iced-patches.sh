#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

root="$(cd "$(dirname "$0")/../.." && pwd)"
temporary="$(mktemp -d)"
trap 'rm -rf "${temporary}"' EXIT

usage() {
  cat >&2 << 'EOF'
Usage: iced-patches.sh COMMAND
  build                Write the changed crates from the official releases and the patches.
  check                Compare the crates and the README with the patches.
  open PROJECT FOLDER  Clone PROJECT into FOLDER, with one commit for each patch.
  save PROJECT FOLDER  Write the patches from the commits in FOLDER, then build.
PROJECT is iced or cosmic-text.
EOF
  exit 1
}

fail() {
  echo "$1" >&2
  exit 1
}

# Selects the project that the other functions use.
use() {
  folder="${root}/third-party/$1"
  crates="${folder}/crates.txt"
  [[ -f "${crates}" ]] || usage
  read -r _ upstream commit < "${crates}"
  patches=("${folder}"/patches/*.patch)
  notice="// text-editor changed this file. See third-party/$1/README.md."
  # The crates with the patches, in the folders of the upstream repository.
  tree="${temporary}/$1"
}

# Prints the name, the version, the upstream folder and the digest of each changed crate.
list() {
  grep -v '^#\|^source ' "${crates}"
}

write_tree() {
  local name version path digest file patch
  while read -r name version path digest; do
    file="${temporary}/${name}.crate"
    curl -fsSL -o "${file}" "https://static.crates.io/crates/${name}/${name}-${version}.crate"
    if [[ "$(sha256sum "${file}" | cut -d ' ' -f 1)" != "${digest}" ]]; then
      fail "The digest of ${name} ${version} is not the one in crates.txt."
    fi
    mkdir -p "${tree}/${path}"
    tar -xzf "${file}" -C "${tree}/${path}" --strip-components 1
  done < <(list)
  for patch in "${patches[@]}"; do
    # A patch can only change the crates in crates.txt. Git reports an error for any other file.
    (cd "${tree}" && GIT_CEILING_DIRECTORIES="${temporary}" git apply --whitespace=nowarn "${patch}")
  done
  sed -n 's|^+++ b/||p' /dev/null "${patches[@]}" | sort -u | while read -r file; do
    { echo "${notice}"; cat "${tree}/${file}"; } > "${temporary}/changed"
    mv "${temporary}/changed" "${tree}/${file}"
  done
  # Without the tests, their fonts and the examples, which only the upstream repository needs. The fonts
  # of iced_graphics stay, because its source includes them.
  while read -r _ _ path _; do
    find "${tree}/${path}" -mindepth 1 -maxdepth 1 \
      ! -name src ! -name Cargo.toml ! -name 'LICENSE*' ! -name fonts -exec rm -rf {} +
    if ! grep -rqF 'include_bytes!("../fonts/' "${tree}/${path}/src"; then
      rm -rf "${tree}/${path}/fonts"
    fi
  done < <(list)
}

build() {
  local name path
  write_tree
  while read -r name _ path _; do
    rm -rf "${folder:?}/${name}"
    cp -R "${tree}/${path}" "${folder}/${name}"
  done < <(list)
}

# Prints the subject of a patch, which can take two lines.
subject() {
  sed -n '/^Subject: /,/^$/p' "$1" | tr -d '\n' | sed 's/^Subject: \[PATCH\] //'
}

check() {
  local name path patch
  for patch in "${patches[@]}"; do
    if ! grep -qF "| $(subject "${patch}") |" "${folder}/README.md"; then
      fail "The table in ${folder#"${root}/"}/README.md has no row for \"$(subject "${patch}")\"."
    fi
  done
  write_tree
  while read -r name _ path _; do
    if ! diff -r "${tree}/${path}" "${folder}/${name}"; then
      fail "${name} differs from its patches. Change a patch and not the crate, then run iced-patches.sh build."
    fi
    if grep -A 2 -x "name = \"${name}\"" "${root}/Cargo.lock" | grep -q '^source'; then
      fail "Cargo.lock has the official ${name}, without the patches."
    fi
  done < <(list)
}

open() {
  git init --quiet "$1"
  git -C "$1" config user.name "The text-editor Authors"
  git -C "$1" config user.email "text-editor@localhost"
  git -C "$1" remote add origin "${upstream}"
  git -C "$1" fetch --quiet --depth 1 origin "${commit}"
  git -C "$1" switch --quiet --create text-editor FETCH_HEAD
  [[ ${#patches[@]} -eq 0 ]] || git -C "$1" am --quiet "${patches[@]}"
}

save() {
  rm -f "${patches[@]}"
  git -C "$1" format-patch --quiet --zero-commit --no-signature --no-stat --no-numbered \
    --output-directory "${folder}/patches" "${commit}"
  patches=("${folder}"/patches/*.patch)
  build
}

case "${1:-} $#" in
  "build 1" | "check 1")
    for project in "${root}"/third-party/*/; do
      use "$(basename "${project}")"
      "$1"
    done
    [[ "$1" == "build" ]] || echo "The changed crates agree with the patches."
    ;;
  "open 3" | "save 3")
    use "$2"
    "$1" "$3"
    ;;
  *) usage ;;
esac
