//! Gives FreeCut.exe its icon and version details. Skipped, with a warning, when the machine has
//! no resource compiler: the program works the same without them.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico");
        r.set("ProductName", "FreeCut");
        r.set("FileDescription", "FreeCut video editor");
        if let Err(e) = r.compile() {
            println!("cargo:warning=building without an icon: {e}");
        }
    }
}
