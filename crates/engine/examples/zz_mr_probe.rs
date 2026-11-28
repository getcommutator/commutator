// Temporary probe; deleted after use.
#[tokio::main]
async fn main() {
    let cwd = std::env::args().nth(1).unwrap();
    let r = commutator_engine::source_control::ChangeRequestResolver::new();
    let source = r.inspect_checkout(std::path::Path::new(&cwd)).await;
    println!("source ok: {}", source.is_ok());
    if let Ok(source) = source {
        println!("remote: {:?} branch: {}", source.branch.remote_url, source.branch.local_branch);
        println!("{:?}", r.resolve_github_source(&source).await.map(|s| s.map(|s| (s.provider, s.number, s.title, s.signals.is_some()))));
    }
}
