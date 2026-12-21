//! アイコン（res/app.ico）・manifest（res/app.manifest）・版数を exe に埋め込む

fn main() {
    println!("cargo:rerun-if-changed=res/resource.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/app.ico");
    // 版数は Cargo.toml の version から渡す
    let version: Vec<String> = ["MAJOR", "MINOR", "PATCH"]
        .iter()
        .map(|part| {
            let value = std::env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap();
            format!("APP_VER_{part}={value}")
        })
        .collect();
    embed_resource::compile("res/resource.rc", &version).manifest_required().unwrap();
}
