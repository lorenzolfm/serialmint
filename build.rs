use std::{env, error::Error, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    // A script that names nothing runs again when any file of the package changes, a README too.
    // tonic-prost-build's `emit_rerun_if_changed` reads as if it did this, but nothing reads it.
    println!("cargo::rerun-if-changed=proto");

    #[expect(clippy::disallowed_methods, reason = "where cargo tells a build script to write")]
    let out_dir = env::var("OUT_DIR")?;

    tonic_prost_build::configure()
        // Only the tests call the service, so the client stays out of the binary, and `tonic`
        // builds it without `channel`.
        .client_mod_attribute(".", "#[cfg(test)]")
        // What reflection answers from.
        .file_descriptor_set_path(Path::new(&out_dir).join("scaffold.v1.bin"))
        .compile_protos(&["proto/scaffold/v1/scaffold.proto"], &["proto"])?;

    Ok(())
}
