//! Links the `lyite` program at a fixed address on Linux.
//!
//! A position-independent program is moved to a random address when it starts, and every pointer in its read-only
//! tables (string constants, vtables, the ICU and regex tables) is rewritten to match. Each rewritten page becomes
//! the process's own copy: about half a megabyte per process that every server would otherwise share from the
//! file. Linked at a fixed address there is nothing to rewrite, so those pages stay the file's.
//!
//! Only the program is linked this way. The library, and the build tools Cargo runs on the way, are unchanged.

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "linux" && env == "gnu" {
        println!("cargo:rustc-link-arg-bin=lyite=-no-pie");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
