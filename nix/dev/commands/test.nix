{
  pkgs,
  buildTools,
  testRun,
  nextestRun,
  doctestLimit,
  testTools,
  ...
}:
{
  name = "test";
  usage = "[args...]";
  help = "the tests on nextest, then the doctests";
  tools = buildTools ++ testTools ++ [ pkgs.git ];
  text = ''
    case "''${TERM:-dumb}" in
      dumb) export NEXTEST_SHOW_PROGRESS="''${NEXTEST_SHOW_PROGRESS:-counter}" ;;
    esac
    cargo nextest run --locked ${nextestRun} "$@"
    # exec, as a `timeout` under a script moves to a process group of its own, where ctrl-c can't
    # reach it. In this process it leads the group that the terminal signals.
    exec ${doctestLimit} cargo test --doc --locked ${testRun}
  '';
}
