#[tokio::main]
async fn main() -> anyhow::Result<()> {
    agentacle_cli::run().await
}
