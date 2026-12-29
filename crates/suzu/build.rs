#[path = "../../assets/resources.rs"]
mod resources;

fn main() -> std::io::Result<()> {
    resources::add("suzu.exe", "Suzu")
}
