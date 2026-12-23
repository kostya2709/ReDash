// dragonfly_rust (feature `dragonfly`) calls XXH3_64bits from the system's libxxhash, the
// library Dragonfly's Dashtable is measured with. The runtime package (libxxhash0) has no
// development symlink, so the shared object is named explicitly.
fn main() {
    if std::env::var_os("CARGO_FEATURE_DRAGONFLY").is_some() {
        println!("cargo:rustc-link-arg-bin=dragonfly_rust=-l:libxxhash.so.0");
    }
}
