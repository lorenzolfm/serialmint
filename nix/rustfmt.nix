{ pkgs, toolchain }:
pkgs.writeShellScript "rustfmt" ''
  ${toolchain}/bin/rustfmt "$@" || exit
''
