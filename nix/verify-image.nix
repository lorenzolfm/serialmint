{
  pkgs,
  name,
  uncheckedImage,
  expectedEntrypoint,
  expectedEnv ? [ ],
  expectedUser ? "65532:65532",
  expectedWorkingDir ? null,
  requiredDirs ? [ "tmp" ],
  checkJobRun ? false,
  recordRawEntries ? false,
  extraRuntimeInputs ? [ ],
  extraChecks ? "",
}:
let
  inherit (pkgs) lib;

  isNonEmptySingleLine = s: builtins.isString s && s != "" && !(lib.hasInfix "\n" s);

  isSafeName = builtins.isString name && builtins.match "[a-z][a-z0-9-]*" name != null;

  isValidImage = lib.isDerivation uncheckedImage || builtins.isPath uncheckedImage;

  isValidEntrypoint =
    builtins.isList expectedEntrypoint
    && expectedEntrypoint != [ ]
    && lib.all isNonEmptySingleLine expectedEntrypoint
    && lib.hasPrefix "/" (builtins.head expectedEntrypoint);

  isValidEnv =
    builtins.isList expectedEnv
    && lib.all (
      entry: isNonEmptySingleLine entry && lib.hasInfix "=" entry && !(lib.hasPrefix "=" entry)
    ) expectedEnv
    && lib.allUnique expectedEnv;

  isValidUser =
    isNonEmptySingleLine expectedUser
    && builtins.match "[^[:space:]]+" expectedUser != null
    && (
      let
        account = lib.head (lib.splitString ":" expectedUser);
      in
      account != "" && account != "root" && builtins.match "0+" account == null
    );

  isValidWorkingDir =
    expectedWorkingDir == null
    || (isNonEmptySingleLine expectedWorkingDir && lib.hasPrefix "/" expectedWorkingDir);

  isRelativeDirPath =
    dir:
    isNonEmptySingleLine dir
    && !(lib.hasPrefix "/" dir)
    && !(lib.hasSuffix "/" dir)
    && !(lib.hasInfix "//" dir)
    && !(lib.any (segment: segment == "." || segment == "..") (lib.splitString "/" dir));

  isValidRequiredDirs =
    builtins.isList requiredDirs
    && lib.all isRelativeDirPath requiredDirs
    && lib.allUnique requiredDirs;

  isValidFlags =
    builtins.isBool checkJobRun
    && builtins.isBool recordRawEntries
    && builtins.isList extraRuntimeInputs
    && builtins.isString extraChecks
    && (!recordRawEntries || extraChecks != "");

  scriptName = "verify-serialmint-${name}-image";
  imageName = "serialmint-${name}-image.tar.gz";
  checkedDirs = lib.unique (requiredDirs ++ [ "tmp" ]);

  workingDirCheck = lib.optionalString (expectedWorkingDir != null) ''
    expected_workdir=${lib.escapeShellArg expectedWorkingDir}
    workdir="$(jq -r '.config.WorkingDir // ""' "$config")"
    if [ "$workdir" != "$expected_workdir" ]; then
      echo "expected ${name} image WorkingDir $expected_workdir, got: $workdir" >&2
      exit 1
    fi
  '';

  envCheck = lib.optionalString (expectedEnv != [ ]) ''
    for expected_env in ${lib.escapeShellArgs expectedEnv}; do
      if ! jq -e --arg v "$expected_env" \
        '(.config.Env | type == "array") and (.config.Env | index($v) != null)' \
        "$config" >/dev/null
      then
        echo "${name} image missing expected Env entry: $expected_env" >&2
        exit 1
      fi
    done
  '';

  initRawEntries = lib.optionalString recordRawEntries ''
    : > "$work/raw-entries"
  '';

  recordLayerEntries = lib.optionalString recordRawEntries ''
    tar --list --file "$layer_path" >> "$work/raw-entries"
  '';

  jobRunCheck = lib.optionalString checkJobRun ''
    resolved_bin_dir="$(resolve_in_rootfs "$rootfs/bin")"
    resolved_job_run="$(resolve_in_rootfs "$resolved_bin_dir/garimpo-job-run")"
    if [ ! -x "$resolved_job_run" ]; then
      echo "${name} image missing executable /bin/garimpo-job-run" >&2
      exit 1
    fi
  '';

  verifyScript = pkgs.writeShellApplication {
    name = scriptName;
    runtimeInputs = [
      pkgs.coreutils
      pkgs.findutils
      pkgs.gnugrep
      pkgs.gnutar
      pkgs.gzip
      pkgs.jq
    ]
    ++ extraRuntimeInputs;
    text = ''
      if [ "$#" -ne 1 ]; then
        echo "usage: ${scriptName} <image.tar.gz>" >&2
        exit 2
      fi

      tarball="$1"
      if [ ! -f "$tarball" ]; then
        echo "${name} image tarball not found: $tarball" >&2
        exit 1
      fi

      work="$(mktemp --directory)"
      trap 'chmod --recursive u+w "$work" 2>/dev/null || true; rm --recursive --force "$work"' EXIT
      work="$(realpath "$work")"

      tar --extract --gzip --file "$tarball" --directory "$work"

      manifest_ok='type == "array" and length == 1'
      manifest_ok+=' and (.[0].Config | type == "string" and length > 0)'
      manifest_ok+=' and (.[0].Layers | type == "array" and length > 0'
      manifest_ok+='   and all(type == "string" and length > 0))'
      if ! jq -e "$manifest_ok" "$work/manifest.json" >/dev/null; then
        echo "${name} image manifest.json is missing expected Config or Layers" >&2
        exit 1
      fi

      config_rel="$(jq -r '.[0].Config' "$work/manifest.json")"
      case "$config_rel" in
        /*)
          echo "${name} image Config path must be relative: $config_rel" >&2
          exit 1
          ;;
      esac
      config="$(realpath --no-symlinks --canonicalize-missing "$work/$config_rel")"
      case "$config" in
        "$work"/*) ;;
        *)
          echo "${name} image Config path escapes archive: $config_rel" >&2
          exit 1
          ;;
      esac
      if [ ! -f "$config" ] || [ -L "$config" ]; then
        echo "${name} image Config file not found: $config_rel" >&2
        exit 1
      fi

      expected_user=${lib.escapeShellArg expectedUser}
      user="$(jq -r '.config.User // ""' "$config")"
      if [ "$user" != "$expected_user" ]; then
        echo "expected ${name} image default User $expected_user, got: $user" >&2
        exit 1
      fi

      ${workingDirCheck}
      entrypoint="$(jq -c '.config.Entrypoint // []' "$config")"
      if ! jq -e --argjson expected ${lib.escapeShellArg (builtins.toJSON expectedEntrypoint)} \
        '(.config.Entrypoint // []) == $expected' "$config" >/dev/null
      then
        echo "unexpected ${name} image Entrypoint: $entrypoint" >&2
        exit 1
      fi

      ${envCheck}
      service_version_ok='(.config.Env | type == "array")'
      service_version_ok+=' and (.config.Env | any(type == "string"'
      service_version_ok+='   and startswith("SERVICE_VERSION=") and length > 16))'
      if ! jq -e "$service_version_ok" "$config" >/dev/null; then
        echo "${name} image missing non-empty SERVICE_VERSION Env entry" >&2
        exit 1
      fi

      for expected_label in \
        'org.opencontainers.image.revision' \
        'org.opencontainers.image.source'; do
        if ! jq -e --arg k "$expected_label" \
          '(.config.Labels | type == "object")
            and (.config.Labels[$k] | type == "string" and length > 0)' \
          "$config" >/dev/null
        then
          echo "${name} image missing non-empty OCI label: $expected_label" >&2
          exit 1
        fi
      done

      rootfs="$work/rootfs"
      mkdir --parents "$rootfs"
      ${initRawEntries}
      while IFS= read -r layer; do
        case "$layer" in
          /*)
            echo "${name} image layer path must be relative: $layer" >&2
            exit 1
            ;;
        esac
        layer_path="$(realpath --no-symlinks --canonicalize-missing "$work/$layer")"
        case "$layer_path" in
          "$work"/*) ;;
          *)
            echo "${name} image layer path escapes archive: $layer" >&2
            exit 1
            ;;
        esac
        if [ ! -f "$layer_path" ] || [ -L "$layer_path" ]; then
          echo "${name} image layer tarball not found: $layer" >&2
          exit 1
        fi
        ${recordLayerEntries}
        tar --extract --preserve-permissions --file "$layer_path" --directory "$rootfs"
      done < <(jq -r '.[0].Layers[]' "$work/manifest.json")
      wait "$!"

      resolve_in_rootfs() {
        if [ "$#" -ne 1 ] || [ -z "$1" ]; then
          echo "${name} image resolve_in_rootfs requires one non-empty path" >&2
          return 1
        fi
        local current target hops=0 max_hops=40
        current="$(realpath --no-symlinks --canonicalize-missing "$1")"
        case "$current" in
          "$rootfs" | "$rootfs"/*) ;;
          *)
            echo "${name} image path escapes rootfs: $1" >&2
            return 1
            ;;
        esac
        while [ -L "$current" ]; do
          hops=$((hops + 1))
          if [ "$hops" -gt "$max_hops" ]; then
            echo "${name} image symlink chain exceeds $max_hops hops: $1" >&2
            return 1
          fi
          target="$(readlink "$current")"
          case "$target" in
            /*) current="$rootfs$target" ;;
            *) current="$(dirname "$current")/$target" ;;
          esac
          current="$(realpath --no-symlinks --canonicalize-missing "$current")"
          case "$current" in
            "$rootfs" | "$rootfs"/*) ;;
            *)
              echo "${name} image symlink escapes rootfs: $1 -> $target" >&2
              return 1
              ;;
          esac
        done
        printf '%s\n' "$current"
      }

      ${jobRunCheck}
      for required_dir in ${lib.escapeShellArgs checkedDirs}; do
        if [ ! -d "$rootfs/$required_dir" ] || [ -L "$rootfs/$required_dir" ]; then
          echo "${name} image missing required directory: $required_dir" >&2
          exit 1
        fi
      done

      tmp_mode="$(stat --format '%a' "$rootfs/tmp")"
      if [ "$tmp_mode" != "1777" ]; then
        echo "expected ${name} image /tmp mode 1777, got: $tmp_mode" >&2
        exit 1
      fi

      ${extraChecks}
    '';
  };

  image = pkgs.runCommand imageName { } ''
    set -euo pipefail
    ${lib.getExe verifyScript} ${uncheckedImage}
    ln --symbolic ${uncheckedImage} "$out"
  '';
in
assert lib.assertMsg isSafeName "nix/verify-image.nix: name must match [a-z][a-z0-9-]*";
assert lib.assertMsg isValidImage
  "nix/verify-image.nix (${name}): uncheckedImage must be a derivation or path";
assert lib.assertMsg isValidEntrypoint (
  "nix/verify-image.nix (${name}): expectedEntrypoint must be a non-empty list"
  + " starting with an absolute path"
);
assert lib.assertMsg isValidEnv
  "nix/verify-image.nix (${name}): expectedEnv must be a list of unique KEY=VALUE strings";
assert lib.assertMsg isValidUser
  "nix/verify-image.nix (${name}): expectedUser must be a non-empty non-root user";
assert lib.assertMsg isValidWorkingDir
  "nix/verify-image.nix (${name}): expectedWorkingDir must be null or an absolute path";
assert lib.assertMsg isValidRequiredDirs
  "nix/verify-image.nix (${name}): requiredDirs must be unique clean relative paths";
assert lib.assertMsg isValidFlags
  "nix/verify-image.nix (${name}): invalid verifier flags or recordRawEntries without extraChecks";
{
  inherit verifyScript image;
}
