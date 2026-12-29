fn main() {
    // Indique explicitement au linker de lier la bibliothèque SDL2_gfx
    println!("cargo:rustc-link-lib=SDL2_gfx");
    println!("cargo:rustc-link-lib=SDL2_ttf");
}
