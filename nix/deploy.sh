shopt -s inherit_errexit
: "${GHCR_USERNAME:?}" "${GHCR_TOKEN:?}" "${HOMELAB_REPO_TOKEN:?}"
ghcr_login="$GHCR_USERNAME:$GHCR_TOKEN"
homelab_token="$HOMELAB_REPO_TOKEN"
homelab_deploy_key="${HOMELAB_DEPLOY_KEY:-}"
cosign_private_key="${COSIGN_PRIVATE_KEY:-}"
cosign_password="${COSIGN_PASSWORD:-}"
unset GHCR_USERNAME GHCR_TOKEN HOMELAB_REPO_TOKEN HOMELAB_DEPLOY_KEY
unset COSIGN_PRIVATE_KEY COSIGN_PASSWORD

repository=ghcr.io/lorenzolfm/serialmint
admin_repository=ghcr.io/lorenzolfm/serialmint-admin
repository_uri=https://github.com/lorenzolfm/serialmint
builder_uri=https://github.com/lorenzolfm/garimpo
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

if [ -n "$cosign_password" ] && [ -z "$cosign_private_key" ]; then
  stop "COSIGN_PASSWORD is set, but COSIGN_PRIVATE_KEY is missing"
fi
if [ -n "$cosign_private_key" ] && [ -z "$cosign_password" ]; then
  stop "COSIGN_PRIVATE_KEY is set, but COSIGN_PASSWORD is missing"
fi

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

pins_admin() {
  local status=0
  grep --quiet --extended-regexp \
    "^[[:space:]]*(- )?image: ${admin_repository//./\\.}[:@]" "$1/$manifest" || status=$?
  if [ "$status" -gt 1 ]; then
    stop "cannot read $manifest in homelab"
  fi
  return "$status"
}

keep_build() {
  local roots=/nix/var/nix/gcroots/deploy
  if [ -d "$roots" ] && [ -w "$roots" ]; then
    ln -sfnT "$IMAGE" "$roots/serialmint"
    ln -sfnT "$ADMIN_IMAGE" "$roots/serialmint-admin"
  fi
}

copy_image() {
  skopeo --tmpdir "$work" copy --quiet --insecure-policy "$@" >&2
}

copy_commit_tag() {
  copy_image --retry-times 3 --retry-delay 2s "$@"
}

publish_image() {
  local archive="$1" repository="$2" digest
  copy_commit_tag --digestfile "$work/digest" "docker-archive:$archive" "docker://$repository:$sha"
  digest="$(<"$work/digest")"
  if [[ ! "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]; then
    echo "skopeo gave no digest for $repository:$sha: $digest" >&2
    return 1
  fi
  if [ -n "$cosign_private_key" ]; then
    write_provenance_predicate
    retry_registry_write "cosign attest" "$repository" "$digest"
  else
    echo "no COSIGN_PRIVATE_KEY: not signing or attesting $repository@$digest" >&2
  fi
  copy_commit_tag "docker://$repository@$digest" "docker://$repository:sha-$sha"
  retry_registry_write "main tag" "$repository" "$digest"
  echo "$repository@$digest"
}

write_provenance_predicate() {
  jq --null-input \
    --arg sha "$sha" \
    --arg revision "$revision" \
    --arg repository_uri "$repository_uri" \
    --arg builder_uri "$builder_uri" \
    '{
      buildDefinition: {
        buildType: ($repository_uri + "/blob/main/nix/deploy.sh"),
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
          id: $builder_uri
        }
      }
    }' >"$work/slsa-provenance.json"
}

retry_registry_write() {
  local operation="$1" repository="$2" digest="$3" delay status tip newer
  local log="$work/registry.log"
  local -a command
  for delay in 1 2 4 0; do
    case "$operation" in
      "main tag")
        tip="$(main_tip)"
        newer="$(mint_commits "$sha" "$tip")"
        if [ -n "$newer" ]; then
          echo "main has moved on to $tip: leaving the main tag alone" >&2
          return 0
        fi
        command=(copy_image "docker://$repository@$digest" "docker://$repository:main")
        ;;
      "cosign attest")
        command=(
          with_cosign_key cosign attest --yes --key env://COSIGN_PRIVATE_KEY
          --type slsaprovenance1 --predicate "$work/slsa-provenance.json" "$repository@$digest"
        )
        ;;
      *) stop "unknown registry operation: $operation" ;;
    esac
    if "${command[@]}" >"$log" 2>&1; then
      cat "$log" >&2
      return 0
    else
      status=$?
    fi
    cat "$log" >&2
    if [ "$delay" -eq 0 ] ||
      grep -Eiq -e 'unauthorized|forbidden|denied|invalid credentials' \
        -e 'authentication required|\b(401|403)\b' "$log" ||
      ! grep -Eiq -e 'timeout|timed out|deadline exceeded|broken pipe' \
        -e 'connection (reset|refused|aborted)|temporary failure in name resolution' \
        -e '\bEOF\b|\b(429|50[0234])\b' "$log"; then
      return "$status"
    fi
    echo "retrying $operation in ${delay}s" >&2
    sleep "$delay"
  done
}

for archive in "$IMAGE" "$ADMIN_IMAGE"; do
  revision="$(
    skopeo --tmpdir "$work" inspect --config "docker-archive:$archive" |
      jq --raw-output '.config.Labels["org.opencontainers.image.revision"]'
  )"
  if [ "$revision" != "$sha" ]; then
    stop "$archive is of $revision"
  fi
done
if [ -n "$cosign_private_key" ]; then
  if ! public_key="$(with_cosign_key cosign public-key --key env://COSIGN_PRIVATE_KEY)"; then
    stop "invalid cosign signing key"
  fi
  if [ "$public_key" != "$(<cosign.pub)" ]; then
    stop "the cosign signing key does not match cosign.pub"
  fi
fi

image_ref=""
admin_ref=""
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
    admin_ref="$(publish_image "$ADMIN_IMAGE" "$admin_repository")"
    image_ref="$(publish_image "$IMAGE" "$repository")"
  fi

  pins=(--pin "$manifest=$image_ref")
  if pins_admin "$homelab"; then
    pins+=(--pin "$manifest=$admin_ref")
  else
    echo "homelab doesn't run the admin page yet: published $admin_ref without a pin" >&2
  fi

  (
    cd "$homelab"
    HOMELAB_DEPLOY_KEY="$homelab_deploy_key" with_homelab_token \
      python3 .github/scripts/image_deploy.py \
      --app serialmint --source lorenzolfm/serialmint --sha "$sha" \
      "${pins[@]}"
  )
done
stop "homelab still pins $deployed after two tries"
