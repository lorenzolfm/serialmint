{ pkgs, ... }:
{
  name = "vulnix";
  usage = "[args...]";
  help = "check the runtime closure of the package, which the image holds, against NVD";
  tools = [
    pkgs.nix
    pkgs.vulnix
  ];
  # `--closure`, as without it vulnix walks the build-time tools too, which the image doesn't hold.
  # It is the package's closure and not the image's, as the image is a tarball, whose closure is
  # the tools that packed it. A step and not a flake check, as `dev deny` is: a derivation has no
  # network, so it would check against the advisories of when it built.
  #
  # `nix build` and not `nix path-info`, which fails on a package that isn't built yet. On the
  # lock as it is, so that what this scans is what's pinned.
  text = ''
    package="$(nix build --no-update-lock-file --no-link --print-out-paths .#default)"
    vulnix --closure --whitelist vulnix.toml "$@" "$package"
  '';
}
