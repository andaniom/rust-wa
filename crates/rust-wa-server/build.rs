use std::path::Path;

fn main() {
    let dist_dir = Path::new("../../frontend/dist");
    let index_html = dist_dir.join("index.html");

    println!("cargo:rerun-if-changed=../../frontend/dist");
    println!("cargo:rerun-if-changed=../../frontend/dist/index.html");

    if !index_html.is_file() {
        panic!(
            "Embedded frontend assets missing: '{}' was not found. \
             Please run `npm --prefix frontend run build` before building `rust-wa-server`.",
            index_html.display()
        );
    }
}
