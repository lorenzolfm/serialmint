shopt -s inherit_errexit
: "${GHCR_USERNAME:?}" "${GHCR_TOKEN:?}" "${HOMELAB_REPO_TOKEN:?}" \
  "${COSIGN_PRIVATE_KEY:?}" "${COSIGN_PASSWORD:?}"
ghcr_login="$GHCR_USERNAME:$GHCR_TOKEN"
homelab_token="$HOMELAB_REPO_TOKEN"
cosign_private_key="$COSIGN_PRIVATE_KEY"
cosign_password="$COSIGN_PASSWORD"
unset GHCR_USERNAME GHCR_TOKEN HOMELAB_REPO_TOKEN COSIGN_PRIVATE_KEY COSIGN_PASSWORD

repository=ghcr.io/lorenzolfm/serialmint
repository_uri=https://github.com/lorenzolfm/serialmint
manifest=apps/serialmint/app.yaml
export GIT_TERMINAL_PROMPT=0

cd "$(git rev-parse --show-toplevel)"
sha="$(git rev-parse HEAD)"
started_on="$(date --utc +%Y-%m-%dT%H:%M:%SZ)"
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

with_cosign_key() {
  COSIGN_PRIVATE_KEY="$cosign_private_key" \
    COSIGN_PASSWORD="$cosign_password" \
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

write_provenance_predicate() {
  local finished_on
  finished_on="$(date --utc +%Y-%m-%dT%H:%M:%SZ)"
  jq --null-input \
    --arg sha "$sha" \
    --arg revision "$revision" \
    --arg repository_uri "$repository_uri" \
    --arg started_on "$started_on" \
    --arg finished_on "$finished_on" \
    '{
      buildDefinition: {
        buildType: ($repository_uri + "/nix/deploy"),
        externalParameters: {
          repository: $repository_uri,
          commit: $sha,
          imageRevisionLabel: $revision
        },
        internalParameters: {
          builder: "garimpo",
          imageRevisionVerified: true
        },
        resolvedDependencies: [
          {
            uri: ("git+" + $repository_uri),
            digest: {
              gitCommit: $sha
            }
          }
        ]
      },
      runDetails: {
        builder: {
          id: "garimpo"
        },
        metadata: {
          startedOn: $started_on,
          finishedOn: $finished_on
        }
      }
    }' >"$1"
}

attest_image() {
  local predicate="$work/slsa-provenance.json"
  write_provenance_predicate "$predicate"
  with_cosign_key cosign attest \
    --yes \
    --key env://COSIGN_PRIVATE_KEY \
    --type slsaprovenance1 \
    --predicate "$predicate" \
    "$1" >&2
}

revision="$(
  skopeo --tmpdir "$work" inspect --config "docker-archive:$IMAGE" |
    jq --raw-output '.config.Labels["org.opencontainers.image.revision"]'
)"
if [ "$revision" != "$sha" ]; then
  stop "the image is of $revision"
fi
if ! with_cosign_key cosign public-key --key env://COSIGN_PRIVATE_KEY >/dev/null; then
  stop "invalid cosign signing key"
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
    export DOCKER_CONFIG="$work/docker"
    install -d -m 700 "$DOCKER_CONFIG"
    export REGISTRY_AUTH_FILE="$DOCKER_CONFIG/config.json"
    (
      umask 077
      printf '{"auths":{"ghcr.io":{"auth":"%s"}}}\n' \
        "$(printf '%s' "$ghcr_login" | base64 --wrap=0)" >"$REGISTRY_AUTH_FILE"
    )
    image_ref="$(push_image)"
    attest_image "$image_ref"
  fi

  (
    cd "$homelab"
    with_homelab_token python3 .github/scripts/image_deploy.py \
      --app serialmint --source lorenzolfm/serialmint --sha "$sha" \
      --pin "$manifest=$image_ref"
  )
done
stop "homelab still pins $deployed after two tries"
