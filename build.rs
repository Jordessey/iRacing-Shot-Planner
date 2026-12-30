fn main() {
    println!("cargo:rerun-if-changed=assets/shot-planner.rc");
    println!("cargo:rerun-if-changed=assets/shot-planner.ico");

    embed_resource::compile_for(
        "assets/shot-planner.rc",
        ["iracing-shot-planner"],
        embed_resource::ParamsIncludeDirs(["assets"]),
    )
    .manifest_required()
    .expect("could not embed the Windows application icon");
}
