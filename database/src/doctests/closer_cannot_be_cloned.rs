fn require_clone<T: Clone>() {}

fn clone_closer() {
    require_clone::<database::Closer>();
}
