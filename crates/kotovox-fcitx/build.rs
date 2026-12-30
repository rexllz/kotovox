use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=cpp");
    // An existing target directory can move between pkg-config environments.
    // The installer also checks for packages added or removed in place.
    for key in [
        "KOTOVOX_BUILD_ROOT",
        "KOTOVOX_ARCHIVE_COMMIT",
        "PKG_CONFIG_PATH",
        "PKG_CONFIG_LIBDIR",
        "PKG_CONFIG_SYSROOT_DIR",
        "KOTOVOX_XCB_VERSIONS",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    // A Wayland-only installation does not need X11 development packages.
    let mut packages = vec!["Fcitx5Core", "Fcitx5Utils"];
    let x11 = Command::new("pkg-config")
        .args(["--exists", "Fcitx5Module", "xcb"])
        .status()
        .is_ok_and(|s| s.success());
    if x11 {
        packages.extend(["Fcitx5Module", "xcb"]);
    }
    let run = |args: &[&str]| {
        let out = Command::new("pkg-config").args(args).args(&packages).output();
        let out = out.expect("pkg-config is needed to find fcitx5");
        assert!(out.status.success(), "fcitx5 development files were not found by pkg-config");
        String::from_utf8(out.stdout).unwrap()
    };
    let mut build = cc::Build::new();
    build.cpp(true).std("c++20").file("cpp/addon.cpp").flag_if_supported("-fvisibility=hidden");
    if x11 {
        build.define("KOTOVOX_XCB", None);
    }
    for flag in run(&["--cflags"]).split_whitespace() {
        match flag.strip_prefix("-I") {
            // System headers, so their warnings are not ours.
            Some(path) => build.flag("-isystem").flag(path),
            None => build.flag(flag),
        };
    }
    build.compile("kotovox_addon");
    for flag in run(&["--libs"]).split_whitespace() {
        println!("cargo:rustc-link-arg={flag}");
    }
}
