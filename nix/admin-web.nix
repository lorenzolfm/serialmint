{
  pkgs,
  source,
  src,
}:
pkgs.buildNpmPackage {
  pname = "serialmint-admin-web";
  version = "0.0.1";
  inherit src;
  sourceRoot = "source/admin";
  nodejs = pkgs.nodejs_24;
  npmDepsHash = "sha256-gnqPCzYQ+eGh31aEG+ZwW7ideNHIor0xufHTqumNfuk=";
  npmFlags = [ "--ignore-scripts" ];
  env = {
    BUF_CACHE_DIR = "/tmp/buf";
    CI = "1";
  };
  preBuild = ''
    npm run check
    npm run lint
    npm run test -- --maxWorkers "$NIX_BUILD_CORES"
  '';
  installPhase = ''
    runHook preInstall
    cp --recursive build "$out"
    runHook postInstall
  '';
  dontFixup = true;
  meta.homepage = source;
}
