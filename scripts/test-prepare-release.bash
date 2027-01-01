#!/bin/bash
# Tests the version rules of prepare-release.bash on copies of this commit with made-up commits on top. The `rust` job of
# ci.yaml runs it. A stand-in takes the place of communique, which writes the changelog.

set -e -o pipefail

script="$(pwd)/scripts/prepare-release.bash"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

field() {
    sed -n "s/^version = \"\(.*\)\"$/\1/p" "crates/$1/Cargo.toml" | head -n 1
}
current="$(field arbitre)"
internal="$(field arbitre-core)"
IFS=. read -r major minor patch <<< "$current"
next_internal="0.0.$((${internal##*.} + 1))"

# The variables of a git hook would point git at the repository that is being committed to
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_PREFIX
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
commit() {
    git add -A
    git -c core.hooksPath=/dev/null -c commit.gpgSign=false commit -q --no-verify -m "$1"
}

mkdir "$work/base"
git archive HEAD | tar -x -C "$work/base"
cp "$script" "$work/base/scripts/"
cd "$work/base"
git init -q
commit 'chore: release'
git -c tag.gpgSign=false tag "v${current}"
printf '#!/bin/bash\necho "$*"\n' > "$work/communique"
chmod +x "$work/communique"
export COMMUNIQUE="$work/communique"

fail() {
    echo "FAIL ${name}: $1" >&2
    exit 1
}

# check NAME VERSION [FILE MESSAGE]...: the version after these commits, or "none"
check() {
    name="$1"
    local want="$2" dir
    shift 2
    dir="$(mktemp -d "$work/case.XXXXXX")"
    git clone -q --shared "$work/base" "$dir/repo"
    cd "$dir/repo"
    while [ "$#" -gt 0 ]; do
        echo >> "$1"
        commit "$2"
        shift 2
    done
    export COMMUNIQUE_VERSION_FILE="$dir/version" COMMUNIQUE_NOTES_FILE="$dir/notes"
    bash scripts/prepare-release.bash > "$dir/log" 2>&1 || { cat "$dir/log" >&2; fail 'the script failed'; }

    if [ "$want" = none ]; then
        if [ -e "$dir/version" ] || [ -n "$(git status --porcelain)" ]; then fail 'it made a release'; fi
        echo "ok   ${name}"
        return
    fi
    [ "$(cat "$dir/version" 2>/dev/null)" = "$want" ] || fail "want ${want}, got $(cat "$dir/version" 2>/dev/null)"
    [ "$(cat "$dir/notes")" = "changelog write ${want}" ] || fail 'the changelog was not written'
    local crate version manifest
    for manifest in crates/*/Cargo.toml; do
        crate="$(basename "$(dirname "$manifest")")"
        version="$next_internal"
        case "$crate" in
            arbitre) version="$want" ;;
            arbitre-wasm | xtask) version=0.0.0 ;;
            *) grep -q "^${crate} = { path = \"crates/${crate}\", version = \"${version}\"" Cargo.toml ||
                fail "the workspace does not require ${crate} ${version}" ;;
        esac
        [ "$(field "$crate")" = "$version" ] || fail "${crate} is not ${version}"
        grep -A1 -x "name = \"${crate}\"" Cargo.lock | grep -qx "version = \"${version}\"" ||
            fail "Cargo.lock does not have ${crate} ${version}"
    done
    for manifest in action.yml docs/ci.md docs/.vitepress/version.ts; do
        grep -q "${want}.*x-release-version" "$manifest" || fail "${manifest} does not name ${want}"
    done
    echo "ok   ${name}"
}

lib=crates/arbitre-rules/src/lib.rs
breaking="$((major + 1)).0.0"
check 'no commit' none
check 'a chore' none "$lib" 'chore: tidy up'
check 'a breaking chore alone' none "$lib" 'chore!: drop a helper'
check 'a fix outside the crates' none docs/ci.md 'fix(docs): correct a word'
check 'a fix' "${major}.${minor}.$((patch + 1))" "$lib" 'fix(rules): accept a key'
check 'a feature and a fix' "${major}.$((minor + 1)).0" "$lib" 'feat(rules): add a rule' "$lib" 'fix: accept a key'
check 'a breaking title' "$breaking" "$lib" 'fix(rules)!: report a key'
check 'a breaking footer' "$breaking" "$lib" $'fix: report a key\n\nBREAKING CHANGE: it was accepted'
