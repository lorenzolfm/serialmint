use prost::Message as _;
use std::fmt::Write as _;

const ADMIN_PACKAGE: &str = "scaffold.admin.v1";

const ADMIN_SERVICE: &str = "AdminService";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=proto");

    #[expect(clippy::disallowed_methods, reason = "where cargo tells a build script to write")]
    let out_dir = std::env::var("OUT_DIR")?;
    let out_dir = std::path::Path::new(&out_dir);

    tonic_prost_build::configure()
        .client_mod_attribute(".", "#[cfg(test)]")
        .file_descriptor_set_path(out_dir.join("scaffold.v1.bin"))
        .compile_protos(&["proto/scaffold/v1/scaffold.proto"], &["proto"])?;

    let admin_descriptors = out_dir.join("scaffold.admin.v1.bin");
    tonic_prost_build::configure()
        .client_mod_attribute(".", "#[cfg(test)]")
        .skip_debug(["."])
        .file_descriptor_set_path(&admin_descriptors)
        .compile_protos(&["proto/scaffold/admin/v1/admin.proto"], &["proto"])?;

    let rpcs = admin_rpcs(&std::fs::read(&admin_descriptors)?)?;
    std::fs::write(out_dir.join("admin_rpcs.rs"), rpc_enum(&rpcs)?)?;
    std::fs::write(out_dir.join("admin_requests.rs"), request_impls(&rpcs)?)?;

    Ok(())
}

struct Rpc {
    name: String,
    request: String,
}

fn admin_rpcs(descriptors: &[u8]) -> Result<Vec<Rpc>, Box<dyn std::error::Error>> {
    let set = prost_types::FileDescriptorSet::decode(descriptors)?;
    let services: Vec<prost_types::ServiceDescriptorProto> = set
        .file
        .into_iter()
        .filter(|file| file.package() == ADMIN_PACKAGE)
        .flat_map(|file| file.service)
        .filter(|service| service.name() == ADMIN_SERVICE)
        .collect();
    let [service] = services.as_slice() else {
        return Err(
            format!("{} services named {ADMIN_PACKAGE}.{ADMIN_SERVICE}", services.len()).into()
        );
    };
    let prefix = format!(".{ADMIN_PACKAGE}.");
    let mut rpcs = Vec::with_capacity(service.method.len());
    for method in &service.method {
        let name = method.name().to_owned();
        let Some(request) = method.input_type().strip_prefix(&prefix) else {
            return Err(
                format!("{name}: an Admin RPC asks with a message of {ADMIN_PACKAGE}").into()
            );
        };
        if request.contains('.') {
            return Err(format!("{name}: an Admin RPC asks with a message of its own").into());
        }
        rpcs.push(Rpc { name, request: request.to_owned() });
    }
    if rpcs.is_empty() {
        return Err(format!("{ADMIN_PACKAGE}.{ADMIN_SERVICE} has no RPC").into());
    }
    Ok(rpcs)
}

fn rpc_enum(rpcs: &[Rpc]) -> Result<String, std::fmt::Error> {
    let mut out = String::new();
    writeln!(out, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]")?;
    writeln!(out, "pub enum Rpc {{")?;
    for rpc in rpcs {
        writeln!(out, "    {},", rpc.name)?;
    }
    writeln!(out, "}}")?;
    writeln!(out)?;
    writeln!(out, "impl Rpc {{")?;
    writeln!(out, "    pub const ALL: [Self; {}] = [", rpcs.len())?;
    for rpc in rpcs {
        writeln!(out, "        Self::{},", rpc.name)?;
    }
    writeln!(out, "    ];")?;
    writeln!(out)?;
    writeln!(out, "    #[must_use]")?;
    writeln!(out, "    pub const fn name(self) -> &'static str {{")?;
    writeln!(out, "        match self {{")?;
    for rpc in rpcs {
        writeln!(out, "            Self::{name} => \"{name}\",", name = rpc.name)?;
    }
    writeln!(out, "        }}")?;
    writeln!(out, "    }}")?;
    writeln!(out, "}}")?;
    Ok(out)
}

fn request_impls(rpcs: &[Rpc]) -> Result<String, std::fmt::Error> {
    let mut out = String::new();
    for rpc in rpcs {
        writeln!(
            out,
            "impl crate::grpc::admin::Called for crate::proto::admin::{} {{",
            rpc.request
        )?;
        writeln!(
            out,
            "    const RPC: scaffold::features::admin_permissions::Rpc = \
             scaffold::features::admin_permissions::Rpc::{};",
            rpc.name
        )?;
        writeln!(out, "}}")?;
        writeln!(out)?;
    }
    Ok(out)
}
