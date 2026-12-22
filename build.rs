fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/Texture.acf");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/icon.ico", "1");
        res.set("ProductName", "R15 Minitela");
        res.set(
            "FileDescription",
            "Monitor de métricas para a minitela do Positivo Vision R15",
        );
        res.set("OriginalFilename", "r15-minitela.exe");
        res.compile()
            .expect("Failed to compile Windows resources with assets/icon.ico");
    }
}
