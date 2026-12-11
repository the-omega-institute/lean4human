use lean4human_infra::{deploy, promotion, release, scope};

// verus-boundary 777d3d81e717912c5f4dde9a4b0e6a79025e271d4ec0fe82b7a2d31a13ec93c3 Dispatch CLI arguments to the registered Rust command and map its result to the process exit status.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((command, rest)) if command == "deploy" => deploy::run(rest),
        Some((command, rest)) if command == "promotion" => promotion::run(rest),
        Some((command, rest)) if command == "release" => release::run(rest),
        Some((command, rest)) if command == "scope" => scope::run(rest),
        _ => Err(anyhow::anyhow!(
            "Expected release, deploy, promotion or scope"
        )),
    };
    if let Err(error) = result {
        eprintln!("{error:#}");
        std::process::exit(if error.is::<deploy::Pending>() { 75 } else { 1 });
    }
}
