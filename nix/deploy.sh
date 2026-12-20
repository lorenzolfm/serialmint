shopt -s inherit_errexit
: "${GHCR_USERNAME:?}" "${GHCR_TOKEN:?}" "${HOMELAB_REPO_TOKEN:?}"
ghcr_login="$GHCR_USERNAME:$GHCR_TOKEN"
homelab_token="$HOMELAB_REPO_TOKEN"
unset GHCR_USERNAME GHCR_TOKEN HOMELAB_REPO_TOKEN

repository=ghcr.io/lorenzolfm/serialmint
manifest=apps/serialmint/app.yaml
export GIT_TERMINAL_PROMPT=0

cd "$(git rev-parse --show-toplevel)"
sha="$(git rev-parse HEAD)"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT

stop() {
  echo "not deploying $sha: $*" >&2
  exit 1
}

with_homelab_token() {
  GH_TOKEN="$homelab_token" \
    GIT_CONFIG_COUNT=1 \
    GIT_CONFIG_KEY_0=credential.https://github.com.helper \
    GIT_CONFIG_VALUE_0='!gh auth git-credential' \
    "$@"
}

main_tip() {
  git fetch --quiet --no-tags https://github.com/lorenzolfm/serialmint.git refs/heads/main
  git rev-parse FETCH_HEAD
}

is_ancestor() {
  git merge-base --is-ancestor "$1" "$2" 2>/dev/null
}

mint_commits() {
  git log --full-history --format=%H "$1..$2" -- \
    . ':(exclude)site/**' ':(exclude).github/workflows/site.yml'
}

pinned_commit() {
  local lines status=0 pin
  lines="$(
    cd "$1"
    grep --recursive --extended-regexp --include='*.yaml' --include='*.yml' \
      "^[^#]*${repository//./\\.}([^a-z0-9._-]|\$)" apps
  )" || status=$?
  if [ "$status" -gt 1 ]; then
    return "$status"
  fi
  pin="$(
    sed --regexp-extended \
      "s#^$manifest:[[:space:]]*(- )?image: $repository:([^@]+)@([^[:space:]]+)\$#\2 \3#" \
      <<<"$lines" | sort --unique
  )"
  if [[ ! "$pin" =~ ^([0-9a-f]{40})\ sha256:[0-9a-f]{64}$ ]]; then
    printf 'homelab has no single pin of %s in %s:\n%s\n' "$repository" "$manifest" "$lines" >&2
    return 1
  fi
  echo "${BASH_REMATCH[1]}"
}

keep_build() {
  local roots=/nix/var/nix/gcroots/deploy
  if [ -d "$roots" ] && [ -w "$roots" ]; then
    ln -sfnT "$IMAGE" "$roots/serialmint"
  fi
}

copy_image() {
  skopeo --tmpdir "$work" copy --quiet --insecure-policy "$@" >&2
}

push_image() {
  local digest tip newer
  copy_image --digestfile "$work/digest" "docker-archive:$IMAGE" "docker://$repository:$sha"
  digest="$(<"$work/digest")"
  if [[ ! "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]; then
    echo "skopeo gave no digest for $repository:$sha: $digest" >&2
    return 1
  fi
  copy_image "docker://$repository@$digest" "docker://$repository:sha-$sha"

  tip="$(main_tip)"
  newer="$(mint_commits "$sha" "$tip")"
  if [ -z "$newer" ]; then
    copy_image "docker://$repository@$digest" "docker://$repository:main"
  else
    echo "main has moved on to $tip: leaving the main tag alone" >&2
  fi
  echo "$repository@$digest"
}

revision="$(
  skopeo --tmpdir "$work" inspect --config "docker-archive:$IMAGE" |
    jq --raw-output '.config.Labels["org.opencontainers.image.revision"]'
)"
if [ "$revision" != "$sha" ]; then
  stop "the image is of $revision"
fi

image_ref=""
for attempt in 1 2 3; do
  homelab="$work/homelab-$attempt"
  with_homelab_token git clone --quiet --depth 1 --branch main \
    https://github.com/lorenzolfm/homelab.git "$homelab"
  deployed="$(pinned_commit "$homelab")"
  tip="$(main_tip)"

  if ! is_ancestor "$sha" "$tip"; then
    stop "it is not on main"
  fi
  if [ "$deployed" = "$sha" ]; then
    keep_build
    echo "homelab pins $sha"
    exit 0
  fi
  if ! is_ancestor "$deployed" "$tip"; then
    stop "homelab pins $deployed, which is not on main"
  fi
  if ! is_ancestor "$deployed" "$sha"; then
    if [ -n "$image_ref" ]; then
      echo "homelab already moved on from $sha to $deployed"
      exit 0
    fi
    stop "homelab pins $deployed, which is not in its history"
  fi
  undeployed="$(mint_commits "$deployed" "$sha")"
  if [ -z "$undeployed" ]; then
    echo "only the site changed since $deployed, which homelab pins: nothing to deploy"
    exit 0
  fi
  if ! migrations-grow --against "$deployed"; then
    stop "its migrations don't only grow from $deployed, which homelab pins"
  fi
  if [ "$attempt" -eq 3 ]; then
    break
  fi

  if [ -z "$image_ref" ]; then
    export REGISTRY_AUTH_FILE="$work/auth.json"
    printf '{"auths":{"ghcr.io":{"auth":"%s"}}}\n' \
      "$(printf '%s' "$ghcr_login" | base64 --wrap=0)" >"$REGISTRY_AUTH_FILE"
    image_ref="$(push_image)"
  fi

  (
    cd "$homelab"
    with_homelab_token python3 .github/scripts/image_deploy.py \
      --app serialmint --source lorenzolfm/serialmint --sha "$sha" \
      --pin "$manifest=$image_ref"
  )
done
stop "homelab still pins $deployed after two tries"
