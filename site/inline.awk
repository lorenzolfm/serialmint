function inline(file, line, status, lines) {
  while ((status = (getline line < file)) > 0) {
    print line
    lines += 1
  }
  close(file)
  if (status < 0 || lines == 0) {
    print "inline.awk: can't read " file > "/dev/stderr"
    failed = 1
    exit 1
  }
}
$0 == "<link rel=\"stylesheet\" href=\"styles.css\">" {
  print "<style>"
  inline("styles.css")
  print "</style>"
  styles += 1
  next
}
/^<script src="[a-z]+\.js"><\/script>$/ {
  split($0, part, "\"")
  print "<script>"
  inline(part[2])
  print "</script>"
  scripts += 1
  next
}
{ print }
END {
  if (!failed && (styles != 1 || scripts != 2)) {
    print "inline.awk: expected 1 stylesheet and 2 scripts to inline" > "/dev/stderr"
    exit 1
  }
}
