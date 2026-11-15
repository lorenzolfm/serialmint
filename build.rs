fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=proto");

    #[expect(clippy::disallowed_methods, reason = "where cargo tells a build script to write")]
    let out_dir = std::env::var("OUT_DIR")?;

    tonic_prost_build::configure()
        .client_mod_attribute(".", "#[cfg(test)]")
        .file_descriptor_set_path(std::path::Path::new(&out_dir).join("scaffold.v1.bin"))
        .compile_protos(&["proto/scaffold/v1/scaffold.proto"], &["proto"])?;

    let mut named = tonic_prost_build::Config::new();
    named.enable_type_names();
    tonic_prost_build::configure()
        .client_mod_attribute(".", "#[cfg(test)]")
        .skip_debug(["."])
        .file_descriptor_set_path(std::path::Path::new(&out_dir).join("scaffold.admin.v1.bin"))
        .compile_with_config(named, &["proto/scaffold/admin/v1/admin.proto"], &["proto"])?;

    Ok(())
}
