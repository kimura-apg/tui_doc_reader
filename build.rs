use std::process::Command;

fn main() {
    let commit = Command::new("git").args(["rev-parse", "--short", "HEAD"]).output().ok().filter(|o| o.status.success());
    let commit = commit.map_or_else(String::new, |o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    println!("cargo:rustc-env=TDR_COMMIT={commit}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=.git/logs/HEAD");
}
