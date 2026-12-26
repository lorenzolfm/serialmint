mod sealed {
    pub trait Tool {}
}

pub trait Tool: sealed::Tool + 'static {
    const NAME: database::queries::mcp_calls::Tool;

    const PERMISSION: crate::admin_permissions::Permission;
}

const fn named(name: &'static str) -> database::queries::mcp_calls::Tool {
    match database::queries::mcp_calls::Tool::new(name) {
        Ok(tool) => tool,
        #[expect(
            clippy::panic,
            reason = "a tool's name is read as the crate is built, so a wrong one never runs"
        )]
        Err(_) => panic!("a tool's name is one of mcp_tool"),
    }
}

macro_rules! tools {
    ($($tool:ident: $name:literal, $permission:expr;)+) => {
        $(
            pub enum $tool {}

            impl sealed::Tool for $tool {}

            impl Tool for $tool {
                const NAME: database::queries::mcp_calls::Tool = named($name);

                const PERMISSION: crate::admin_permissions::Permission = $permission;
            }
        )+
    };
}

tools! {
    GetSolvency: "get_solvency", crate::admin_permissions::Permission::GET_SOLVENCY;
    GetActivity: "get_activity", crate::admin_permissions::Permission::GET_ACTIVITY;
    ListPendingMelts: "list_pending_melts",
        crate::admin_permissions::Permission::LIST_PENDING_MELTS;
    ListKeysets: "list_keysets", crate::admin_permissions::Permission::LIST_KEYSETS;
    ListCrons: "list_crons", crate::admin_permissions::Permission::LIST_CRONS;
    ListDeadMessages: "list_dead_messages",
        crate::admin_permissions::Permission::LIST_DEAD_MESSAGES;
    ListAdminLogs: "list_admin_logs", crate::admin_permissions::Permission::LIST_ADMIN_LOGS;
    GetControls: "get_controls", crate::admin_permissions::Permission::GET_CONTROLS;
}

#[cfg(test)]
mod tests {
    fn mirrors<T: crate::mcp_tools::Tool>(tool: &str, rpc: &str) {
        assert_eq!(T::NAME.name(), tool);
        assert_eq!(T::PERMISSION.method().name(), rpc);
        let mirrored = crate::admin_permissions::Rpc::named(rpc).unwrap();
        assert!(!mirrored.is_mutation(), "{tool}: a tool changes nothing");
    }

    #[test]
    fn each_tool_takes_the_permission_of_the_read_it_mirrors() {
        mirrors::<crate::mcp_tools::GetSolvency>("get_solvency", "GetSolvency");
        mirrors::<crate::mcp_tools::GetActivity>("get_activity", "GetActivity");
        mirrors::<crate::mcp_tools::ListPendingMelts>("list_pending_melts", "ListPendingMelts");
        mirrors::<crate::mcp_tools::ListKeysets>("list_keysets", "ListKeysets");
        mirrors::<crate::mcp_tools::ListCrons>("list_crons", "ListCrons");
        mirrors::<crate::mcp_tools::ListDeadMessages>("list_dead_messages", "ListDeadMessages");
        mirrors::<crate::mcp_tools::ListAdminLogs>("list_admin_logs", "ListAdminLogs");
        mirrors::<crate::mcp_tools::GetControls>("get_controls", "GetControls");
    }
}
