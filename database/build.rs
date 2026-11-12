fn main() {
    // `embed_migrations!` reads `migrations/`, but cargo tracks only the files that a crate's
    // sources name, so a new migration, which names none of them, would leave `database` fresh and
    // the binary without it. A script that names a directory runs again when anything under it
    // changes, and then `database` builds again too.
    println!("cargo::rerun-if-changed=../migrations");
}
