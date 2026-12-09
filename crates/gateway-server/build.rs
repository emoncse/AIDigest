//! Rebuilds the crate when the dashboard bundle changes.
//!
//! `rust-embed` reads `web-admin/dist` while the crate compiles, but Cargo
//! does not know that. Without this, `pnpm build` followed by `cargo build`
//! would link the previous bundle.

fn main() {
    println!("cargo:rerun-if-changed=../../web-admin/dist");
    println!("cargo:rerun-if-changed=../../migrations");
}
