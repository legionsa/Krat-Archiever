#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(feature = "zpaq")]
    {
        let mut args = std::env::args().skip(1);
        if args.next().as_deref() == Some("--krat-zpaq-helper") {
            let rest: Vec<String> = args.collect();
            std::process::exit(krat_formats::zpaq_helper_run(&rest));
        }
    }
    krat_gui_lib::run()
}
