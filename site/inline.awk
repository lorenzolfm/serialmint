function fail(message) {
  print "inline.awk: " message > "/dev/stderr"
  failed = 1
  exit 1
}
function inline(file, line, status, lines) {
  while ((status = (getline line < file)) > 0) {
    if (tolower(line) ~ /<\/(script|style)|<!--/) {
      fail(file " holds a tag that would end or change the element around it")
    }
    print line
    lines += 1
  }
  close(file)
  if (status < 0 || lines == 0) {
    fail("can't read " file)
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
    fail("expected 1 stylesheet and 2 scripts to inline")
  }
}
