// Make sure the embedded web UI folder exists so the crate also builds before `npm run build`.
fn main() {
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><title>platen</title><p>Web UI not built. Run <code>npm --prefix web ci && npm --prefix web run build</code> and rebuild platend.</p>",
        )
        .unwrap();
    }
    println!("cargo:rerun-if-changed=../../web/dist");
}
