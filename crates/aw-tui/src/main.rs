#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    aw_tui::runtime::run_cli().await
}
