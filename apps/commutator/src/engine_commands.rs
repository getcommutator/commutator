//! The subcommands that run the engine's own code ([`commutator_cli::EngineCommand`]),
//! in a binary that links it: `commutator` itself, and `commutator-engine`, the helper
//! an interface without the engine hands them to. Logging is set up by
//! [`commutator_cli::run`] before these run.

use commutator_cli::EngineCommand;

use crate::{auth_cli, engine_config_from_env, ipc_cli, mcp_cli};

pub fn run_engine_command(command: EngineCommand) -> anyhow::Result<()> {
    match command {
        EngineCommand::Headless => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(async {
                let engine = commutator_engine::Engine::new(engine_config_from_env());
                engine.run().await
            })
        }
        EngineCommand::Login { server, paste, code } => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::login(engine_config_from_env(), server, paste, code))
        }
        EngineCommand::Logout => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::logout(engine_config_from_env()))
        }
        EngineCommand::Status => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(auth_cli::status(engine_config_from_env()))
        }
        EngineCommand::Sync => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(ipc_cli::sync_cli(config.ipc_port, &config.data_dir))
        }
        EngineCommand::Mcp => crate::run_mcp(),
        EngineCommand::McpServers(command) => {
            let runtime = tokio::runtime::Runtime::new()?;
            let config = engine_config_from_env();
            runtime.block_on(mcp_cli::run(command, config.ipc_port, &config.data_dir))
        }
        EngineCommand::Engine => crate::background::run(),
    }
}
