use std::{env, error::Error, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=proto");

    #[expect(clippy::disallowed_methods, reason = "where cargo tells a build script to write")]
    let out_dir = env::var("OUT_DIR")?;

    tonic_prost_build::configure()
        .client_mod_attribute(".", "#[cfg(test)]")
        .file_descriptor_set_path(Path::new(&out_dir).join("scaffold.v1.bin"))
        .compile_protos(&["proto/scaffold/v1/scaffold.proto"], &["proto"])?;

    Ok(())
}
