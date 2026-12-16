pub(super) struct App;
impl cherrystore_sdk::Product for App {
    const GATEWAY: &'static str = "https://store.czyt.eu.org";
    const NAME: &'static str = "lune";
    const ID: &'static str = "81c1822e-0ae1-47da-be08-a0ec84e716db";
    const PUBLIC_KEY: &'static str = include_str!("lune.pub");
    const VERSION: (&'static str, &'static str, &'static str) = (
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    );
}
pub(super) type Purchase = cherrystore_sdk::Purchase<App>;
