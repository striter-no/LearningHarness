use learningharness::ui;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    ui::tokio_runtime(); // start the HTTP runtime early
    gpui_platform::application().run(|cx: &mut gpui::App| {
        ui::load_fonts(cx);
        ui::open_window(cx);
    });
}
