#!/bin/bash
# Points main at a release that is out: the default version of the download script, the action examples of the docs,
# which pin the commit of the tag, and the Homebrew cask, which holds the checksums of the files. None of them can be
# part of the release commit. release-plz.yaml runs it after a release. Running it again changes nothing.
#
# USAGE: bash update-released-version.bash VERSION COMMIT CHECKSUMS
#
#   VERSION      the version of the release, such as 3.0.0
#   COMMIT       the full hash of the commit that the tag names
#   CHECKSUMS    the checksums file of the release, arbitre_VERSION_checksums.txt

set -e -o pipefail

if [[ "$#" -ne 3 || ! "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$2" =~ ^[0-9a-f]{40}$ ]]; then
    sed -n '2,/^$/s/^# \{0,1\}//p' "$0" >&2
    exit 1
fi

version="$1"
commit="$2"

replace() {
    sed -i.bak -E "$1" "$2"
    rm "$2.bak"
}

replace "s/^version=\"[0-9]+\.[0-9]+\.[0-9]+\"/version=\"${version}\"/" scripts/download-arbitre.bash
grep -qxF "version=\"${version}\"" scripts/download-arbitre.bash
for file in README.md docs/index.md docs/ci.md; do
    # The delimiter of the s command is | because the pattern contains a #
    replace "s|(uses: jdx/arbitre@)[0-9a-f]{40}( # v)[0-9]+\.[0-9]+\.[0-9]+|\1${commit}\2${version}|" "$file"
    grep -q "uses: jdx/arbitre@${commit} # v${version}" "$file"
done
cask="$(bash ./scripts/homebrew-cask.bash "$version" v "$3")"
printf '%s\n' "$cask" > Casks/arbitre.rb
