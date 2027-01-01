#!/bin/bash
# Sets the next version for `communique release start`, which runs this on the commit that the release is made from
# and commits what it changed. It changes nothing when there is nothing to release. See "Cut a release" in
# CONTRIBUTING.md.
#
# The crates have two versions. The one of `arbitre`, the command, follows semver and is the version of the release.
# The internal crates promise nothing and share a 0.0.x version, which every release raises by one.
#
# It compiles nothing, so no build script of a dependency runs next to the token of the release.

set -e -o pipefail

field() {
    sed -n "s/^$1 = \"\(.*\)\"$/\1/p" "$2" | head -n 1
}

current="$(field version crates/arbitre/Cargo.toml)"
internal="$(field version crates/arbitre-core/Cargo.toml)"
if [[ ! "$current" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "arbitre has the version ${current}. This script only continues after a finished version" >&2
    exit 1
fi
if [[ ! "$internal" =~ ^0\.0\.[0-9]+$ ]]; then
    echo "The internal crates have the version ${internal}, not 0.0.x. Decide here how it goes on" >&2
    exit 1
fi
previous="v${current}"
if ! git merge-base --is-ancestor "refs/tags/${previous}" HEAD; then
    echo "${previous} is not a release in the history of this commit" >&2
    exit 1
fi

# Everything that ends up in a published crate. The readme is part of each of them.
packages="$(cargo metadata --format-version 1 --no-deps --locked)"
paths=(Cargo.toml Cargo.lock README.md)
while IFS= read -r name; do
    paths+=("crates/${name}")
done < <(jq -r '.packages[] | select(.publish == null) | .name' <<< "$packages")

subjects="$(git log --format=%s "refs/tags/${previous}..HEAD" -- "${paths[@]}")"
bodies="$(git log --format=%b "refs/tags/${previous}..HEAD" -- "${paths[@]}")"
# Only a change that users notice calls for a release
if ! grep -Eq '^(feat|fix|perf|security|revert)(\([^)]*\))?!?: ' <<< "$subjects"; then
    echo "Nothing to release since ${previous}"
    exit 0
fi

IFS=. read -r major minor patch <<< "$current"
if grep -Eq '^[a-z]+(\([^)]*\))?!: ' <<< "$subjects" || grep -Eq '^BREAKING[ -]CHANGE: ' <<< "$bodies"; then
    next="$((major + 1)).0.0"
elif grep -Eq '^feat(\([^)]*\))?: ' <<< "$subjects"; then
    next="${major}.$((minor + 1)).0"
else
    next="${major}.${minor}.$((patch + 1))"
fi
next_internal="0.0.$((${internal##*.} + 1))"

while IFS= read -r name; do
    version="$next_internal"
    if [[ "$name" == arbitre ]]; then version="$next"; fi
    VERSION="$version" perl -pi -e '
        $package = /^\[package\]/ if /^\[/;
        s/^version = "[^"]*"/version = "$ENV{VERSION}"/ if $package;
    ' "crates/${name}/Cargo.toml"
done < <(jq -r '.packages[] | select(.publish == null) | .name' <<< "$packages")
VERSION="$next_internal" perl -pi -e \
    's/^(arbitre-[a-z]+ = \{ path = "[^"]*", version = ")[^"]*"/$1$ENV{VERSION}"/' Cargo.toml
cargo update --workspace --quiet

# Every published crate has its new version, and the crates require each other in it
cargo metadata --format-version 1 --no-deps --locked | jq -e --arg next "$next" --arg internal "$next_internal" '
    def version_of(name): if name == "arbitre" then $next else $internal end;
    [.packages[] | select(.publish == null) | select(.version != version_of(.name)) | "\(.name) is \(.version)"] +
    [.packages[] | select(.publish == null) | .name as $crate | .dependencies[]
        | select(.path and (.kind != "dev" or .req != "*") and .req != "^" + version_of(.name))
        | "\($crate) requires \(.name) \(.req)"]
    | if . == [] then true else error(join(", ")) end' > /dev/null

# The tagged commit names its own version in the lines with this marker: `uses: jdx/arbitre@vX.Y.Z` downloads the
# default `version` of action.yml
for file in action.yml docs/.vitepress/version.ts docs/ci.md; do
    sed -i.bak -E "/x-release-version/ s/[0-9]+\.[0-9]+\.[0-9]+/${next}/" "$file"
    rm "${file}.bak"
    grep -q "${next}.*x-release-version" "$file"
done

# release-start runs this with its own communique
"${COMMUNIQUE:-communique}" changelog write "$next" > "$COMMUNIQUE_NOTES_FILE"
printf '%s\n' "$next" > "$COMMUNIQUE_VERSION_FILE"
