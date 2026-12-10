fn main() {
    println!("cargo:rerun-if-changed=vendor/cavacore");
    println!("cargo:rerun-if-changed=src/spectrum/dsp.c");
    let fftw = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("fftw3")
        .expect("FFTW3 development files are required");
    let mut build = cc::Build::new();
    build.flag("-include").flag("stdio.h");
    build
        .file("vendor/cavacore/cavacore.c")
        .file("src/spectrum/dsp.c")
        .include("vendor/cavacore");
    for path in fftw.include_paths {
        build.include(path);
    }
    build.compile("ormancy_cavacore");
    for path in fftw.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for lib in fftw.libs {
        println!("cargo:rustc-link-lib={lib}");
    }
    println!("cargo:rustc-link-lib=m");
}
