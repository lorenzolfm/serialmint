{ pkgs, ... }:
{
  name = "admin";
  usage = "<install | run | check | fmt | audit>";
  help = "install, serve, check, format or audit the admin page in admin/";
  tools = [
    pkgs.bash
    pkgs.coreutils
    pkgs.git
    pkgs.nodejs_24
  ];
  text = ''
    usage() {
      echo "usage: dev admin <install | run | check | fmt | audit>" >&2
      exit 2
    }
    if [ "$#" -ne 1 ]; then
      usage
    fi
    cd "$(git rev-parse --show-toplevel)/admin"
    case "$1" in
      install) exec npm ci --ignore-scripts ;;
      audit) exec npm audit --package-lock-only ;;
      run) scripts=(dev) ;;
      check) scripts=(check lint test build) ;;
      fmt) scripts=(format) ;;
      *) usage ;;
    esac
    if [ ! -d node_modules ]; then
      echo "dev admin: admin/node_modules is missing: run 'dev admin install' first" >&2
      exit 1
    fi
    for script in "''${scripts[@]}"; do
      npm run "$script"
    done
  '';
}
