{ lib, root }:
let
  inherit (lib) fileset;

  at = path: root + "/${path}";
  typed = extension: fileset.fileFilter (file: file.hasExt extension) root;
  named = name: fileset.fileFilter (file: file.name == name) root;
  present = paths: fileset.unions (map (path: fileset.maybeMissing (at path)) paths);
  namesIn = files: map (lib.path.removePrefix root) (fileset.toList files);

  crates = [ "." ] ++ (lib.importTOML (at "Cargo.toml")).workspace.members;
  testDirectories = lib.filter builtins.pathExists (map (crate: at "${crate}/tests") crates);

  fuzzDir = at "fuzz";
  nix = typed "nix";
  proto = at "proto";
  rust = fileset.difference (typed "rs") fuzzDir;
  tests = fileset.intersection rust (fileset.unions testDirectories);
  integrationTests = lib.filter (
    file: builtins.match "\\./([^/]+/)?tests/([^/]+|[^/]+/main)\\.rs" file != null
  ) (namesIn tests);

  manifests = fileset.difference (fileset.union (at "Cargo.lock") (named "Cargo.toml")) fuzzDir;

  program = {
    inherit manifests proto;
    lndProto = at "lnd_proto";
    migrations = at "migrations";
    rust = fileset.difference rust tests;
    settings = at ".env";
  };
  workspace = program // {
    inherit tests;
  };

  wholeTree = {
    devLint.tree = root;
    lineWidth.tree = root;
  };

  reads = {
    inherit (wholeTree) devLint lineWidth;
    adminWeb = {
      admin = at "admin";
      proto = at "proto/serialmint/admin/v1/admin.proto";
    };
    clippy = workspace // {
      clippyConfigs = named "clippy.toml";
    };
    deny = {
      inherit manifests;
      denyConfig = at "deny.toml";
    };
    fmtNix = {
      inherit nix;
    };
    fmtProto = {
      inherit proto;
    };
    fmtRust = {
      inherit manifests tests;
      inherit (program) rust;
      fuzz = fileset.unions [
        (at "fuzz/Cargo.toml")
        (at "fuzz/fuzz_targets")
      ];
      rustfmtConfig = at "rustfmt.toml";
    };
    fuzzBuilt = {
      fuzz = fuzzDir;
      workspace = fileset.unions [
        manifests
        program.rust
      ];
    };
    migrations = {
      inherit (program) migrations;
      dieselConfig = at "diesel.toml";
      schema = at "database/src/schema.rs";
    };
    mutantsWorkspace = {
      mutantsConfig = at ".cargo/mutants.toml";
      nextestConfig = at ".config/nextest.toml";
      workspace = fileset.unions [
        manifests
        rust
      ];
    };
    selectExpressionsAreOneValue = {
      inherit rust;
    };
    serialmint = program;
    testOnlyQueries = program;
    tests = workspace // {
      nextestConfig = at ".config/nextest.toml";
    };
  };

  readByNix = fileset.unions [
    (at ".cargo/mutants.toml")
    (at ".config/ast-grep/comments")
    (at ".config/migrations-last-release.toml")
    (at ".config/protocol-retired.toml")
    (at "ci.toml")
    (at "flake.lock")
    (at "garimpo.toml")
    (at "nix")
    (at "rust-toolchain.toml")
    (at "vulnix.toml")
  ];
  unread = fileset.union (typed "md") (present [
    ".config/ast-grep/rule-tests"
    ".config/ast-grep/rules"
    ".envrc"
    ".githooks"
    ".github"
    ".gitignore"
    "LICENSE"
    "buf.yaml"
    "cosign.pub"
    "docs"
    "sgconfig.yml"
    "site"
  ]);

  wholeTreeNames = lib.attrNames wholeTree;
  claimed = fileset.unions (
    lib.concatMap lib.attrValues (lib.attrValues (removeAttrs reads wholeTreeNames))
  );
  unclaimed = namesIn (
    fileset.difference root (
      fileset.unions [
        claimed
        readByNix
        unread
      ]
    )
  );
  contradictory = namesIn (fileset.intersection claimed unread);

  sourceOf =
    parts:
    fileset.toSource {
      inherit root;
      fileset = fileset.unions (lib.attrValues parts);
    };
in
{
  inherit
    integrationTests
    reads
    unread
    wholeTreeNames
    ;

  sources =
    assert lib.assertMsg (unclaimed == [ ]) (
      "nix/files.nix: no check says that it reads these. Add each to reads, or to unread "
      + "if only ${lib.concatStringsSep " and " wholeTreeNames} do: ${toString unclaimed}"
    );
    assert lib.assertMsg (contradictory == [ ]) (
      "nix/files.nix: a check reads these, and unread lists them too. Take each out of one: "
      + toString contradictory
    );
    lib.mapAttrs (_: sourceOf) reads;

  sourceWithout = check: part: sourceOf (removeAttrs reads.${check} [ part ]);
}
