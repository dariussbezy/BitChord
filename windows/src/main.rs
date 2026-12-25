#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|a| a == "--sign-in") {
        std::process::exit(bitchord::system::sign_in_process());
    }
    if !bitchord::system::first_instance(|| bitchord::app::on_ui(|app| app.show())) {
        return;
    }
    let hidden = arguments.iter().any(|a| a == "--hidden");
    if let Err(why) = bitchord::app::run(hidden) {
        eprintln!("{why}");
        std::process::exit(1);
    }
}
