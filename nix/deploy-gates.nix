{
  lib,
  ci,
  system,
  checks,
  packages,
}:
let
  deploy = lib.findSingle (
    step: step.name == "deploy"
  ) (throw "ci.toml has no deploy step") (throw "ci.toml has two deploy steps") ci.steps;

  packageOutputs = map (name: "packages.${system}.${name}") (lib.attrNames packages);
  built = map (lib.replaceStrings [ "{system}" ] [ system ]) ci.nix.extra_outputs;
  gates =
    lib.attrNames checks ++ packageOutputs ++ lib.remove "deploy" (map (step: step.name) ci.steps);

  same =
    list: listed: expected:
    let
      missing = lib.subtractLists listed expected;
      unknown = lib.subtractLists expected listed;
    in
    lib.assertMsg (missing == [ ] && unknown == [ ]) (
      "ci.toml: ${list} misses [${lib.concatStringsSep ", " missing}]"
      + " and has the unknown [${lib.concatStringsSep ", " unknown}]"
    );

  mayFail = map (step: step.name) (lib.filter (step: step.allow_failure or false) ci.steps);
  noneMayFail = lib.assertMsg (mayFail == [ ]) (
    "ci.toml: the deploy would pass over a failure of [${lib.concatStringsSep ", " mayFail}]:"
    + " remove allow_failure"
  );
in
noneMayFail
&& same "nix.extra_outputs" built packageOutputs
&& same "the deploy step's needs" deploy.needs gates
