//! Compiles the C bridge and links FFmpeg, libplacebo and libass, all found through pkg-config.

/// pkg-config as it is asked here. The libraries made for Android name the folder they were
/// made in, in full, in their .pc files: with `relocated` each is read as lying where its
/// .pc file is found, so the folder can be moved or its disk renamed.
fn pkg(relocated: bool) -> pkg_config::Config {
    let mut config = pkg_config::Config::new();
    if relocated {
        config.arg("--define-prefix");
    }
    config
}

fn main() {
    println!("cargo:rerun-if-changed=c/bsv.c");
    println!("cargo:rerun-if-changed=c/bsv.h");
    println!("cargo:rerun-if-changed=c/expand.c");
    println!("cargo:rerun-if-changed=c/expand.h");
    println!("cargo:rerun-if-changed=c/sub_text.c");
    println!("cargo:rerun-if-changed=c/sub_text.h");
    println!("cargo:rerun-if-changed=c/between.h");
    println!("cargo:rerun-if-changed=c/between_vt.m");
    println!("cargo:rerun-if-changed=c/vt_frames.m");
    println!("cargo:rerun-if-changed=c/vt_frames.h");
    println!("cargo:rerun-if-changed=c/d3d_frames.c");
    println!("cargo:rerun-if-changed=c/d3d_frames.h");
    println!("cargo:rerun-if-changed=c/between_rife.cpp");
    println!("cargo:rerun-if-changed=c/motion.h");
    println!("cargo:rerun-if-changed=c/motion_vt.m");
    println!("cargo:rerun-if-changed=c/motion_draw.inc");
    println!("cargo:rerun-if-changed=c/motion_rife.c");
    println!("cargo:rerun-if-changed=rife");
    println!("cargo:rustc-check-cfg=cfg(bsv_rife)");
    println!("cargo:rerun-if-env-changed=BSV_SKIP_NATIVE");

    // For type-checking the Rust side for a system whose libraries are not on this machine
    // (`BSV_SKIP_NATIVE=1 cargo check --target ...`). Nothing built this way can link.
    if std::env::var_os("BSV_SKIP_NATIVE").is_some() {
        return;
    }

    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    let apple = std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple");
    println!("cargo:rerun-if-changed=c/bsv_android.inc");
    println!("cargo:rerun-if-changed=c/bsv_android_raise.inc");
    println!("cargo:rerun-if-changed=c/bsv_android_fonts.inc");
    let mut libraries = vec!["libass"];
    if !android {
        // On Android the device's own decoder draws the picture: no renderer of ours.
        libraries.push("libplacebo");
    }
    libraries.extend([
        "libavfilter",
        "libavformat",
        "libavcodec",
        "libswresample",
        "libavutil",
    ]);
    if !windows && !android {
        // Windows renders through Direct3D 11, which is part of the system.
        libraries.push("vulkan");
    }
    // Where the libraries made for Android lie, when it is for Android that this is built.
    let mut made_for_android = None;
    if android {
        // The libraries are the ones scripts/android/build-libraries.sh made for this kind of
        // processor, under $BSV_ANDROID_HOME/prefix/<abi>, and go into our own library whole.
        let abi = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64-v8a",
            Ok("arm") => "armeabi-v7a",
            Ok("x86_64") => "x86_64",
            other => panic!("no Android libraries for {other:?}"),
        };
        println!("cargo:rerun-if-env-changed=BSV_ANDROID_HOME");
        let home = std::env::var("BSV_ANDROID_HOME")
            .unwrap_or_else(|_| format!("{}/../../target/android", env!("CARGO_MANIFEST_DIR")));
        let found = format!("{home}/prefix/{abi}/lib/pkgconfig");
        assert!(
            std::path::Path::new(&found).is_dir(),
            "{found} is missing: run scripts/android/build-libraries.sh first"
        );
        // SAFETY: a build script is one thread.
        unsafe {
            std::env::set_var("PKG_CONFIG_LIBDIR", &found);
            std::env::set_var("PKG_CONFIG_PATH", "");
            std::env::set_var("PKG_CONFIG_ALLOW_CROSS", "1");
            std::env::set_var("PKG_CONFIG_ALL_STATIC", "1");
        }
        // Searched before whatever the .pc files name: FreeType's names the folder it was made
        // in outright, on its line for the linker, and reading it where it lies does not
        // change that.
        let lib = format!("{home}/prefix/{abi}/lib");
        println!("cargo:rustc-link-search=native={lib}");
        // Built again in the same place (a new version of FFmpeg, say), the core is linked
        // again with what is there now: it holds the libraries whole.
        println!("cargo:rerun-if-changed={lib}");
        made_for_android = std::fs::canonicalize(&lib).ok();
        for system in [
            "mediandk",
            "android",
            "log",
            "nativewindow",
            "EGL",
            "GLESv3",
        ] {
            println!("cargo:rustc-link-lib={system}");
        }
    }

    // The libraries the Mac app is given out with (scripts/build-libraries-macos.sh: FFmpeg
    // without its GPL parts, all of them for the oldest macOS the app runs on) are in a folder
    // of their own, named by BSV_MAC_LIBS; their .pc files are found before any others.
    // Without it, whatever pkg-config finds is taken: Homebrew's, for development.
    // The Windows player's are the same (scripts/build-libraries-windows.sh), named by
    // BSV_WINDOWS_LIBS; without it, MSYS2's.
    let (named_by, made_by) = if windows {
        ("BSV_WINDOWS_LIBS", "scripts/build-libraries-windows.sh")
    } else {
        ("BSV_MAC_LIBS", "scripts/build-libraries-macos.sh")
    };
    println!("cargo:rerun-if-env-changed={named_by}");
    if let Some(prefix) = std::env::var_os(named_by).filter(|_| !android) {
        let found = std::path::Path::new(&prefix).join("lib/pkgconfig");
        // Built again in the same place (a new version of FFmpeg, say), the player is linked
        // again with what is there now.
        println!("cargo:rerun-if-changed={}", found.display());
        assert!(
            found.join("libavcodec.pc").is_file(),
            "{named_by} names {}, which has no lib/pkgconfig/libavcodec.pc: run {made_by}",
            found.display()
        );
        // The pkg-config crate reads the first of these that is set (see its targeted_env_var),
        // so that is the one the folder goes in front of.
        let target = std::env::var("TARGET").unwrap_or_default();
        let kind = if std::env::var("HOST").ok().as_deref() == Some(&target) {
            "HOST"
        } else {
            "TARGET"
        };
        let names = [
            format!("PKG_CONFIG_PATH_{target}"),
            format!("PKG_CONFIG_PATH_{}", target.replace('-', "_")),
            format!("{kind}_PKG_CONFIG_PATH"),
            "PKG_CONFIG_PATH".to_string(),
        ];
        let read = names
            .iter()
            .find(|name| std::env::var_os(name).is_some())
            .unwrap_or(&names[3]);
        let mut path = std::ffi::OsString::from(&found);
        if let Some(rest) = std::env::var_os(read).filter(|p| !p.is_empty()) {
            path.push(if cfg!(windows) { ";" } else { ":" });
            path.push(rest);
        }
        for name in &names {
            println!("cargo:rerun-if-env-changed={name}");
        }
        // SAFETY: a build script is one thread.
        unsafe { std::env::set_var(read, path) };
        // Searched before any folder another library's .pc file names, where libraries of
        // Homebrew's may lie as well.
        println!(
            "cargo:rustc-link-search=native={}",
            found.parent().unwrap().display()
        );
    }

    // The neural network that makes frames in between runs through ncnn. A machine without
    // that library builds a player without that one method.
    let ncnn = pkg(android).cargo_metadata(false).probe("ncnn").ok();
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");

    let mut build = cc::Build::new();
    if ncnn.is_some() {
        build.define("BSV_HAVE_RIFE", None);
    }
    build
        .file("c/bsv.c")
        .file("c/expand.c")
        .file("c/sub_text.c")
        .include("c")
        .std("c11")
        .warnings(true)
        .flag_if_supported("-Wno-unused-parameter");
    if windows {
        // The video decoder's pictures drawn from the graphics card's memory, and RTX Video.
        build.file("c/d3d_frames.c");
        if ncnn.is_some() {
            build.file("c/motion_rife.c");
        }
    }
    // libplacebo's FFmpeg helpers are a header we compile into the bridge; its own code is not ours to lint.
    build.flag_if_supported("-Wno-deprecated-declarations");

    // First pass: include paths only, so the bridge is named to the linker before the
    // libraries it needs (linkers that resolve left to right depend on that order).
    for lib in &libraries {
        let found = pkg(android)
            .cargo_metadata(false)
            .probe(lib)
            .unwrap_or_else(|e| panic!("{lib} not found through pkg-config: {e}"));
        for path in &found.include_paths {
            build.include(path);
        }
        // A folder the libraries were made in that is still there is searched as well, after
        // the one they lie in: what is missing from this one would be taken from that.
        if let Some(here) = &made_for_android {
            for path in &found.link_paths {
                if std::fs::canonicalize(path).is_ok_and(|there| !there.starts_with(here)) {
                    println!(
                        "cargo:warning={lib} also names {} to the linker, outside {}",
                        path.display(),
                        here.display()
                    );
                }
            }
        }
    }
    build.compile("bsv");

    // The system's maker of frames in between is Objective-C, built apart from the C; so is
    // the handing of the video decoder's pictures to the renderer as Metal textures.
    if apple {
        let mut objc = cc::Build::new();
        objc.file("c/between_vt.m")
            .file("c/motion_vt.m")
            .file("c/vt_frames.m")
            .include("c")
            .flag("-fobjc-arc")
            .warnings(true)
            .flag_if_supported("-Wno-unused-parameter");
        for lib in &libraries {
            let found = pkg(android)
                .cargo_metadata(false)
                .probe(lib)
                .expect("probed a moment ago");
            for path in &found.include_paths {
                objc.include(path);
            }
        }
        objc.compile("bsv_between_vt");
        for framework in [
            "VideoToolbox",
            "CoreVideo",
            "CoreMedia",
            "Foundation",
            "Metal",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }

    if let Some(ncnn) = &ncnn {
        let mut rife = cc::Build::new();
        rife.cpp(true)
            .std("c++17")
            .file("c/between_rife.cpp")
            .file("rife/warp.cpp")
            .include("c")
            .include("rife")
            .warnings(false);
        for path in &ncnn.include_paths {
            // ncnn's headers are used both as <ncnn/net.h> and, by the code that came with
            // the model, as "net.h".
            rife.include(path).include(path.join("ncnn"));
        }
        for lib in &libraries {
            let found = pkg(android)
                .cargo_metadata(false)
                .probe(lib)
                .expect("probed a moment ago");
            for path in &found.include_paths {
                rife.include(path);
            }
        }
        rife.compile("bsv_between_rife");
        println!("cargo:rustc-cfg=bsv_rife");
        pkg(android).probe("ncnn").expect("probed a moment ago");
    }

    for lib in &libraries {
        pkg(android).probe(lib).expect("probed a moment ago");
    }
}
