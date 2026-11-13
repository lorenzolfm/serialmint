BEGIN {
  RS = "^$"
  quote = "\047"
  space = "[[:space:]]+"
  failed = 0
  asserted = 0
}

{
  IGNORECASE = 0
  sql = blank($0)
  IGNORECASE = 1

  find(sql, "\\<(small|big)?serial[248]?\\>",
    "SERIAL is a default: use INT GENERATED ALWAYS AS IDENTITY")
  find(without(sql, "\\<drop" space "default\\>"), "\\<default\\>",
    "DEFAULT decides for the code, which writes each value; an identity is GENERATED ALWAYS")
  find(sql, "\\<if" space "(not" space ")?exists\\>",
    "IF EXISTS hides a schema that isn't the one the migration was written for")
  find(sql, "\\<comment" space "on\\>",
    "COMMENT ON is a comment: say it in a name, a type or a check")
  if (!outside_transaction(FILENAME)) {
    find(without(sql, "\\<refresh" space "materialized" space "view" space "concurrently\\>"),
      "\\<concurrently\\>",
      "CONCURRENTLY can't run in a transaction: set run_in_transaction = false in metadata.toml")
  }
}

END {
  if (asserted) {
    exit 2
  }
  exit failed
}

function assert(condition, message) {
  if (!condition) {
    printf "migrations.awk: %s: assertion failed: %s\n", FILENAME, message > "/dev/stderr"
    asserted = 1
    exit 2
  }
}

function report(text, at, message) {
  assert(at >= 1, "a report is at " at ", before the text")
  assert(at <= length(text), "a report is at " at ", past the text")
  printf "%s:%d: %s\n", FILENAME, line(text, at), message
  failed = 1
}

function line(text, at,    before) {
  before = substr(text, 1, at - 1)
  return gsub(/\n/, "", before) + 1
}

function find(text, pattern, message,    offset, rest) {
  offset = 0
  rest = text
  while (match(rest, pattern)) {
    assert(RLENGTH > 0, "the pattern " pattern " matches no empty text")
    report(text, offset + RSTART, message)
    offset += RSTART + RLENGTH - 1
    rest = substr(rest, RSTART + RLENGTH)
  }
}

function without(text, pattern,    out, rest) {
  out = ""
  rest = text
  while (match(rest, pattern)) {
    assert(RLENGTH > 0, "the pattern " pattern " matches no empty text")
    out = out substr(rest, 1, RSTART - 1) spaces(substr(rest, RSTART, RLENGTH))
    rest = substr(rest, RSTART + RLENGTH)
  }
  out = out rest
  assert(length(out) == length(text), "the text without " pattern " is as long as the text")
  return out
}

function outside_transaction(file,    directory, path, contents, lines, count, index_, setting,
    outside, ignorecase) {
  directory = file
  if (!sub(/\/[^\/]*$/, "", directory)) {
    directory = "."
  }
  path = directory "/metadata.toml"
  ignorecase = IGNORECASE
  IGNORECASE = 0
  outside = 0
  setting = "^[[:space:]]*run_in_transaction[[:space:]]*=[[:space:]]*false[[:space:]]*(#.*)?$"
  contents = ""
  if ((getline contents < path) > 0) {
    count = split(contents, lines, "\n")
    for (index_ = 1; index_ <= count; index_++) {
      if (lines[index_] ~ /^[[:space:]]*\[/) {
        break
      }
      if (lines[index_] ~ setting) {
        outside = 1
      }
    }
  }
  close(path)
  IGNORECASE = ignorecase
  return outside
}

function spaces(text) {
  gsub(/[^\n]/, " ", text)
  return text
}

function blank(text,    out, at, length_, char, next_, tag, end_, kept, span) {
  assert(IGNORECASE == 0, "a dollar quote's tag is matched by case")
  out = ""
  at = 1
  length_ = length(text)
  while (at <= length_) {
    char = substr(text, at, 1)
    next_ = substr(text, at + 1, 1)
    tag = char == "$" ? dollar_tag(text, at) : ""
    kept = 0
    if (char == "-" && next_ == "-") {
      end_ = line_comment_end(text, at)
    } else if (char == "/" && next_ == "*") {
      end_ = block_comment_end(text, at)
    } else if (char == quote) {
      end_ = literal_end(text, at)
    } else if (tag != "") {
      end_ = dollar_body_end(text, at, tag)
    } else if (char == "\"") {
      end_ = identifier_end(text, at)
      kept = 1
    } else {
      end_ = at + 1
      kept = 1
    }
    assert(end_ > at, "a span ends past where it starts")
    span = substr(text, at, end_ - at)
    out = out (kept ? span : spaces(span))
    at = end_
  }
  assert(length(out) == length_, "the text blanked is as long as the text")
  return out
}

function line_comment_end(text, at,    newline) {
  assert(substr(text, at, 2) == "--", "a line comment starts at " at)
  newline = index(substr(text, at), "\n")
  if (newline == 0) {
    return length(text) + 1
  }
  return at + newline - 1
}

function block_comment_end(text, at,    length_, depth, end_) {
  assert(substr(text, at, 2) == "/*", "a block comment starts at " at)
  length_ = length(text)
  depth = 1
  end_ = at + 2
  while (end_ <= length_ && depth > 0) {
    if (substr(text, end_, 2) == "/*") {
      depth++
      end_ += 2
    } else if (substr(text, end_, 2) == "*/") {
      depth--
      end_ += 2
    } else {
      end_++
    }
  }
  return end_
}

function literal_end(text, at,    length_, escapes, end_) {
  assert(substr(text, at, 1) == quote, "a string literal starts at " at)
  length_ = length(text)
  escapes = at > 1 && substr(text, at - 1, 1) ~ /[eE]/ && \
    (at == 2 || substr(text, at - 2, 1) !~ /[[:alnum:]_$]/)
  end_ = at + 1
  while (end_ <= length_) {
    if (escapes && substr(text, end_, 1) == "\\") {
      end_ += 2
    } else if (substr(text, end_, 2) == quote quote) {
      end_ += 2
    } else if (substr(text, end_, 1) == quote) {
      return end_ + 1
    } else {
      end_++
    }
  }
  return end_
}

function identifier_end(text, at,    length_, end_) {
  assert(substr(text, at, 1) == "\"", "a quoted identifier starts at " at)
  length_ = length(text)
  end_ = at + 1
  while (end_ <= length_) {
    if (substr(text, end_, 2) == "\"\"") {
      end_ += 2
    } else if (substr(text, end_, 1) == "\"") {
      return end_ + 1
    } else {
      end_++
    }
  }
  return end_
}

function dollar_tag(text, at) {
  assert(substr(text, at, 1) == "$", "a dollar sign is at " at)
  if (at > 1 && substr(text, at - 1, 1) ~ /[[:alnum:]_$]/) {
    return ""
  }
  if (!match(substr(text, at), /^\$([[:alpha:]_][[:alnum:]_]*)?\$/)) {
    return ""
  }
  return substr(text, at, RLENGTH)
}

function dollar_body_end(text, at, tag,    body) {
  assert(substr(text, at, length(tag)) == tag, "the tag " tag " opens at " at)
  body = index(substr(text, at + length(tag)), tag)
  if (body == 0) {
    return length(text) + 1
  }
  return at + length(tag) + body - 1 + length(tag)
}
