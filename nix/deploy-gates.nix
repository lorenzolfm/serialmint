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

  outputs = lib.mapAttrs' (name: lib.nameValuePair "packages.${system}.${name}") packages;
  built = map (lib.replaceStrings [ "{system}" ] [ system ]) ci.nix.extra_outputs;
  gates = lib.attrNames checks ++ built ++ lib.remove "deploy" (map (step: step.name) ci.steps);

  extra = name: outputs.${name} or (throw "ci.toml: unknown extra output ${name}");
  jobs = lib.attrValues checks ++ map extra built;
  paths = map (job: job.drvPath) jobs;
  distinct = lib.assertMsg (lib.allUnique paths) "ci.toml: two jobs build the same derivation";

  deployed = lib.attrNames (builtins.getContext packages.deploy.text);
  covered =
    name: package:
    lib.assertMsg (
      builtins.elem package.drvPath paths
      || (builtins.elem packages.deploy.drvPath paths && builtins.elem package.drvPath deployed)
    ) "ci.toml: no gate builds ${name}";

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
&& distinct
&& lib.all lib.id (lib.mapAttrsToList covered outputs)
&& same "the deploy step's needs" deploy.needs gates
