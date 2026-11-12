{ pkgs, width }:
# Every line of every text file is `width` characters at most, as rustfmt's `max_width` is for the
# code it formats. rustfmt can't break a string, nor a line inside a macro, and nothing else breaks
# TOML, YAML, SQL or the strings in Nix, so this is what holds the limit for every file. It takes
# the paths to check, and passes over a binary file.
#
# Characters and not bytes, as a line of `—` is a third as wide as its bytes. Counted as the bytes
# that start a UTF-8 character, which are all but 0x80 to 0xBF, so that the count needs no locale,
# which a Darwin sandbox may not have. A tab is one character.
#
# Not a `KEY=value` line of a `.env`, whose value is one word that nothing can break, as its parser
# reads a line as one setting: a key's base64 is 88 characters of a 64-byte key, past what is left
# beside a key of its full name. A comment there is held to the width as anywhere else.
pkgs.writeShellApplication {
  name = "line-width";
  runtimeInputs = [
    pkgs.gawk
    pkgs.gnugrep
  ];
  text = ''
    # The files that grep reads as text. Not an empty file, which has no line, and which grep finds
    # nothing in. A file it can't read fails the check.
    text=()
    for file in "$@"; do
      status=0
      grep --quiet --binary-files=without-match "" -- "$file" || status=$?
      case "$status" in
        0) text+=("$file") ;;
        1) ;;
        *) exit "$status" ;;
      esac
    done

    if [ "''${#text[@]}" -eq 0 ]; then
      exit 0
    fi

    if ! LC_ALL=C awk -v width=${toString width} '
      FILENAME ~ /(^|\/)\.env$/ && /^[A-Z_][A-Z0-9_]*=/ { next }
      {
        line = $0
        gsub(/[\200-\277]/, "", line)
        if (length(line) > width) {
          printf "%s:%d: %d characters, more than %d\n", FILENAME, FNR, length(line), width
          over = 1
        }
      }
      END { exit over }
    ' "''${text[@]}"; then
      echo "each line above is more than ${toString width} characters: break it by hand" >&2
      exit 1
    fi
  '';
}
