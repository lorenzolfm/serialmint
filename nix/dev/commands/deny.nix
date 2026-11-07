{ pkgs, toolchain, ... }:
{
  name = "deny";
  usage = "[args...]";
  help = "check Cargo.lock against RustSec's advisories, the banned crates and the allowed sources";
  tools = [
    toolchain
    pkgs.cargo-deny
    pkgs.git
  ];
  # `--workspace`, as it otherwise reads only what the root package depends on, so what only
  # another member depends on would go unchecked.
  text = ''
    cargo deny --locked --workspace check advisories bans sources "$@"
  '';
}
