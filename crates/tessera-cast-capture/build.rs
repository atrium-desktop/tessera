fn main() {
    println!("cargo:rerun-if-changed=src/capture.c");

    let libs = [
        "libpipewire-0.3",
        "libva",
        "libdrm",
        "libavcodec",
        "libavutil",
        "libswscale",
    ];

    let mut build = cc::Build::new();
    build
        .file("src/capture.c")
        .flag_if_supported("-std=gnu11")
        .flag_if_supported("-Wall")
        .flag_if_supported("-Wextra")
        .flag_if_supported("-Werror")
        .flag_if_supported("-Wno-unused-parameter");

    for lib in libs {
        let probed = pkg_config::Config::new()
            .probe(lib)
            .unwrap_or_else(|err| panic!("failed to probe {lib} via pkg-config: {err}"));
        for include in probed.include_paths {
            build.include(include);
        }
    }

    build.compile("tessera_cast_capture");
}
