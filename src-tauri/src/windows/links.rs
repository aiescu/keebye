//! Where a link may lead. A window shows the pages of the app and nothing
//! else: a website in its place would have no address, no way back and the
//! look of Keebye.
//!
//! The pages open their own links in the browser. This is for every other way
//! out of a page, such as the middle button or the menu of the right one.

use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Url, WebviewWindowBuilder, Wry};
use tauri_plugin_opener::OpenerExt;

use super::on_main;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Page,
    Browser,
    Nowhere,
}

/// The addresses that the pages of the app have. `dev`: the server they come
/// from while the app is developed.
fn home(windows: bool, dev: Option<Url>) -> Vec<Url> {
    let packed: &[&str] = if windows {
        &["http://tauri.localhost", "https://tauri.localhost"]
    } else {
        &["tauri://localhost"]
    };
    let packed = packed.iter().filter_map(|url| url.parse().ok());
    packed.chain(dev).collect()
}

fn way(to: &Url, home: &[Url]) -> Way {
    // Not `origin()`: no two addresses with a scheme like `tauri` share one.
    let place = |url: &Url| {
        let host = url.host_str().map(str::to_owned);
        (url.scheme().to_owned(), host, url.port_or_known_default())
    };
    if home.iter().any(|own| place(own) == place(to)) {
        Way::Page
    } else if matches!(to.scheme(), "http" | "https") {
        Way::Browser
    } else {
        Way::Nowhere
    }
}

/// Every window of the app is built with this.
///
/// On a Mac, wry 0.55.1 ends the app if a window that is on no screen asks for
/// a new one. So no page may do that by itself. A person who picks it from the
/// menu of a link has the window on the screen.
pub(crate) fn stay_home<'a>(
    app: &AppHandle,
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let dev = app.config().build.dev_url.clone();
    let home = home(cfg!(windows), dev.filter(|_| tauri::is_dev()));
    let app = app.clone();
    let follow = move |to: &Url| {
        let way = way(to, &home);
        if way == Way::Browser {
            open_outside(&app, to.clone());
        }
        way == Way::Page
    };
    builder
        .on_navigation(follow.clone())
        .on_new_window(move |to, _| {
            follow(&to);
            NewWindowResponse::Deny
        })
}

/// In a turn of its own, since the page waits for the answer meanwhile.
fn open_outside(app: &AppHandle, url: Url) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let opened = on_main(&app, move |app| app.opener().open_url(url, None::<&str>)).await;
        if !matches!(opened, Ok(Ok(()))) {
            // The error can hold the address.
            eprintln!("keebye: could not open a link in the browser");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ways(home: &[Url], to: &[&str]) -> Vec<Way> {
        let way = |to: &&str| way(&to.parse().unwrap(), home);
        to.iter().map(way).collect()
    }

    #[test]
    fn a_window_shows_only_the_pages_of_the_app() {
        for (windows, pages) in [
            (false, &["tauri://localhost/terminals.html#a"][..]),
            (
                true,
                &[
                    "http://tauri.localhost/terminals.html?a=1",
                    "https://tauri.localhost/settings.html",
                ],
            ),
        ] {
            let home = home(windows, None);
            assert_eq!(ways(&home, pages), vec![Way::Page; pages.len()]);
            let outside = [
                "https://example.com/a",
                "http://127.0.0.1:1420/settings.html",
                "http://localhost:1420/settings.html",
                "http://tauri.localhost:8080/settings.html",
                "https://tauri.localhost.example.com/settings.html",
                "https://tauri.localhost@example.com/settings.html",
            ];
            assert_eq!(ways(&home, &outside), [Way::Browser; 6]);
            let nowhere = [
                "file:///etc/hosts",
                "javascript:alert(1)",
                "data:text/html,a",
                "about:blank",
                "blob:tauri://localhost/a",
                "keebye://auth/callback?token=a",
                "mailto:somebody@example.com",
                "tauri://example.com/settings.html",
            ];
            assert_eq!(ways(&home, &nowhere), [Way::Nowhere; 8]);
        }
        // A Mac knows the address of Windows as a website.
        let to = ["http://tauri.localhost/settings.html"];
        assert_eq!(ways(&home(false, None), &to), [Way::Browser]);
    }

    #[test]
    fn the_server_of_the_developer_is_a_page_only_when_the_app_comes_from_it() {
        let dev = "http://localhost:1420".parse().ok();
        let to = [
            "http://localhost:1420/settings.html",
            "http://localhost:1421/settings.html",
        ];
        assert_eq!(ways(&home(false, dev), &to), [Way::Page, Way::Browser]);
        assert_eq!(ways(&home(false, None), &to), [Way::Browser; 2]);
    }

    #[test]
    fn every_window_of_the_app_stays_on_its_pages() {
        for (made, code) in [
            (
                "WebviewWindowBuilder::new(",
                include_str!("../windows.rs").split("mod tests").next(),
            ),
            ("PanelBuilder::<", Some(include_str!("../overlay/macos.rs"))),
            (
                "WebviewWindowBuilder::new(",
                Some(include_str!("../overlay/windows.rs")),
            ),
        ] {
            let code = code.unwrap();
            assert_eq!(code.matches(made).count(), 1);
            assert_eq!(code.matches("stay_home(").count(), 1, "{made}");
        }
        // And there is no other place that makes one.
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut makers = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|kind| kind == "rs")
                    && !path.ends_with("windows/links.rs")
                {
                    let code = std::fs::read_to_string(&path).unwrap();
                    if code.contains("WindowBuilder::") || code.contains("PanelBuilder::") {
                        makers.push(path);
                    }
                }
            }
        }
        assert_eq!(makers.len(), 3, "{makers:?}");
    }
}
