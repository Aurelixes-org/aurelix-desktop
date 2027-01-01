fn main() {
    println!("cargo:rerun-if-changed=../../config/endpoints.json");
    for key in [
        "AURELIX_API_BASE_URL",
        "AURELIX_PRICING_URL",
        "AURELIX_REGISTER_URL",
        "AURELIX_RELEASES_BASE_URL",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
}
