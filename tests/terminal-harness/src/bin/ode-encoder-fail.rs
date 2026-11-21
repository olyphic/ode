//! Test-only encoder: prove optional encoder invocation without shell/Python dependencies.
fn main() {
    if std::fs::write("encoder-failure-invoked", b"invoked").is_err() {
        std::process::exit(126);
    }
    std::process::exit(127);
}
