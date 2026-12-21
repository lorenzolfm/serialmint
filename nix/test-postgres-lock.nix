{
  pkgs,
  command,
  mode,
}:
''
  for attempt in {1..10}; do
    directory="$(${command} directory)"
    if { exec 8< "$directory"; } 2>/dev/null; then
      ${pkgs.flock}/bin/flock --${mode} --timeout 120 8
      if [[ /dev/fd/8 -ef "$directory" ]]; then
        break
      fi
    fi
    if [ "$attempt" = 10 ]; then
      echo "could not lock $directory" >&2
      exit 1
    fi
  done
''
