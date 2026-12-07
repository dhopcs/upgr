#!/usr/bin/env bash
# Create the release for a tag, or reuse it if it exists, and upload the
# assets it doesn't have yet. Safe to run again after a partial failure.
#
# Usage: publish-release.sh forgejo|github TAG NOTES_FILE PRERELEASE FILE...
# Env:   TOKEN   API token for that forge
#        REPO    owner/name
#        SERVER  base URL of the Forgejo instance (forgejo only)
set -euo pipefail

forge=$1 tag=$2 notes=$3 prerelease=$4
shift 4

case $forge in
  forgejo)
    api="$SERVER/api/v1/repos/$REPO"
    auth="Authorization: token $TOKEN"
    ;;
  github)
    api="https://api.github.com/repos/$REPO"
    auth="Authorization: Bearer $TOKEN"
    ;;
  *)
    echo "unknown forge: $forge" >&2
    exit 2
    ;;
esac

call() {
  curl --proto '=https' --fail-with-body -sS -H "$auth" -H 'Accept: application/json' "$@"
}

if release=$(call "$api/releases/tags/$tag" 2> /dev/null); then
  echo "$forge: release $tag exists, adding any missing assets"
else
  echo "$forge: creating release $tag"
  body=$(jq -n --arg tag "$tag" --rawfile notes "$notes" --argjson pre "$prerelease" \
    '{tag_name: $tag, name: $tag, body: $notes, prerelease: $pre, draft: false}')
  release=$(call -X POST -H 'Content-Type: application/json' --data "$body" "$api/releases")
fi

id=$(jq -r .id <<< "$release")
existing=$(jq -r '.assets[]?.name' <<< "$release")

for file in "$@"; do
  name=$(basename "$file")
  if grep -qxF "$name" <<< "$existing"; then
    echo "  $name (already there)"
    continue
  fi
  echo "  $name"
  case $forge in
    forgejo)
      call -X POST -F "attachment=@$file" "$api/releases/$id/assets?name=$name" > /dev/null
      ;;
    github)
      call -X POST -H 'Content-Type: application/octet-stream' --data-binary "@$file" \
        "https://uploads.github.com/repos/$REPO/releases/$id/assets?name=$name" > /dev/null
      ;;
  esac
done
