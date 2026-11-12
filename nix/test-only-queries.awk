# What `test-only-queries` runs over a file of `database::queries`, which it writes back with a
# probe above each item that another crate can name: one at the top level, as rustfmt leaves it,
# `pub` and on a line of its own. Each probe is two attributes, which go with the item wherever a
# `cfg` takes it: a `deprecated` whose note the compiler gives with each use of the item, and an
# `expect` that nothing fulfils, so that the compiler says the item is there. Both carry the item's
# id.
#
# Each item is a line of `items`: its id, its file, its first and last lines in the probed file,
# its line in the file as it was, and its kind and name. Each impl is a line of `impls`: its file,
# and its first line, the last of its header, and its last line in the probed file. What the
# compiler says of the probed file is by those lines. Above each impl goes a `cfg(all())`, which
# keeps it, for `test-only-queries` to turn into a `cfg(any())` when it takes out the impl's type.
#
# An item or an impl runs until the next line at the top level that starts something else: a name,
# an attribute or a comment, which a doc comment is. Not `where`, nor the `)`, `{` or `}` that
# rustfmt puts at the top level within one, nor a blank line, which it leaves inside a body.
#
# A `pub` line of a kind this doesn't know fails the file, so that an item can't go unprobed. Not
# `pub(crate)`, which no other crate names, and which `dead_code` holds.
#
# Takes `file`, `items`, `impls` and `last`, the id of the item before this file's first.
BEGIN {
    id = last
    probed = 0
    item_line = "^pub (const |async )*(fn|struct|enum|union|type|trait|const|static) " \
        "([A-Za-z_][A-Za-z0-9_]*)"
}

function close_open() {
    if (open_item != "") {
        printf "%s\t%d\t%s\n", open_item, probed, open_rest >> items
        open_item = ""
    }
    if (open_impl != "") {
        printf "%s\t%d\n", open_impl, probed >> impls
        open_impl = ""
    }
}

$0 ~ /^[A-Za-z#\/]/ && $0 !~ /^where([^A-Za-z0-9_]|$)/ {
    close_open()
}

{
    if (match($0, item_line, item)) {
        id++
        print "#[deprecated = \"test-only-queries " id "\"]"
        print "#[expect(unstable_features, reason = \"test-only-queries " id "\")]"
        probed += 2
        open_item = id "\t" file "\t" (probed + 1)
        open_rest = FNR "\t" item[2] " " item[3]
    } else if ($0 ~ /^pub / && $0 !~ /^pub (mod|use) /) {
        printf "%s:%d: test-only-queries knows no item of this kind: %s\n", file, FNR, $0 \
            > "/dev/stderr"
        unknown = 1
    } else if ($0 ~ /^(unsafe )?impl[ <]/) {
        print "#[cfg(all())]"
        probed++
        impl_start = probed + 1
        in_header = 1
    }
    print
    probed++
    if (in_header && $0 ~ /[{}]$/) {
        open_impl = file "\t" impl_start "\t" probed
        in_header = 0
    }
}

END {
    close_open()
    exit unknown
}
