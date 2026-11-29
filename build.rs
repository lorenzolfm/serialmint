const PROTO_ROOT: &str = "proto";

const LND_PROTO_ROOT: &str = "lnd_proto";

const PACKAGES: [(&str, bool); 2] = [
    ("proto/cashu_mint/v1/cashu_mint.proto", true),
    ("proto/cashu_mint/admin/v1/admin.proto", false),
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed={PROTO_ROOT}");
    println!("cargo::rerun-if-changed={LND_PROTO_ROOT}");
    for &(file, debug) in &PACKAGES {
        let configured = tonic_prost_build::configure().build_server(false);
        let configured = if debug { configured } else { configured.skip_debug(["."]) };
        configured.compile_protos(&[file], &[PROTO_ROOT])?;
    }
    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .skip_debug([".lnrpc.Payment"])
        .compile_protos(
            &["lnd_proto/lnrpc.proto", "lnd_proto/routerrpc.proto"],
            &[LND_PROTO_ROOT],
        )?;
    Ok(())
}
