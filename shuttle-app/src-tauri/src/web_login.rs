//! The sign-in window for networks whose login only exists as a web page (WorkAI, Messenger,
//! Instagram).
//!
//! The connector asks for it with an `auth.required` event, carrying the page to open. The page runs in its own private window: nothing it stores survives the window,
//! its label is in no capability file, so it gets no Tauri IPC, and the app never sees what is
//! typed.
//!
//! With method `web_login` the login sends the browser to a return address; that address (with
//! the one-time code) goes to the connector and the window closes. With method `web_cookies`,
//! which Messenger and Instagram use, there is no such address: the window closes once the site has
//! signed the browser in, and the session cookies go to the connector.

use crate::commands::AppState;
use crate::connectors::AppEvent;
use tauri::webview::WebviewWindowBuilder;
use std::time::Duration;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WindowEvent};

const WINDOW_LABEL: &str = "web-login";

fn label_for(account_id: &str) -> String {
    format!("{WINDOW_LABEL}-{}", crate::media_store::safe_dir_name(account_id))
}

/// Whether `url` is the return address, ignoring what the login appended to it.
fn is_return(url: &Url, redirect: &Url) -> bool {
    url.scheme() == redirect.scheme()
        && url.host_str() == redirect.host_str()
        && url.port_or_known_default() == redirect.port_or_known_default()
        && url.path().trim_end_matches('/') == redirect.path().trim_end_matches('/')
}

/// The page to open and the address it returns to, when both are plain HTTPS.
fn login_urls(raw: &str) -> Option<(Url, Url)> {
    let page = Url::parse(raw).ok()?;
    let redirect = page
        .query_pairs()
        .find(|(key, _)| key == "redirectURI" || key == "redirect_uri")
        .and_then(|(_, value)| Url::parse(&value).ok())?;
    (page.scheme() == "https" && redirect.scheme() == "https").then_some((page, redirect))
}

/// How the window knows that the login is over.
enum Finish {
    Return(Url),
    Cookies(&'static Site),
}

/// A website whose session cookies are the login.
struct Site {
    domain: &'static str,
    home: &'static str,
    /// The cookies the connector gets. The first three are there only once a login is complete.
    cookies: &'static [&'static str],
    /// Where the site lands once it has nothing left to ask. It sets the session cookies before
    /// its last questions (a code, "trust this device"), so only these pages count.
    signed_in: fn(&str) -> bool,
}

static SITES: [Site; 2] = [
    Site {
        domain: "facebook.com",
        home: "https://www.facebook.com/",
        cookies: &["c_user", "xs", "datr", "sb", "fr", "wd"],
        signed_in: |path| matches!(path, "/" | "/home.php" | "/messages") || path.starts_with("/messages/"),
    },
    Site {
        domain: "instagram.com",
        home: "https://www.instagram.com/",
        cookies: &["sessionid", "csrftoken", "ds_user_id", "datr", "mid", "ig_did", "rur", "shbid", "shbts"],
        // "Save your login info?" comes after the login and needs no answer.
        signed_in: |path| matches!(path, "/" | "/accounts/onetap/") || path.starts_with("/direct/"),
    },
];

impl Site {
    /// The site a page belongs to.
    fn of(url: &Url) -> Option<&'static Site> {
        let host = url.host_str().filter(|_| url.scheme() == "https")?;
        SITES.iter().find(|site| {
            host.strip_suffix(site.domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
    }

    fn is_signed_in_page(&self, url: &Url) -> bool {
        Site::of(url).is_some_and(|site| site.domain == self.domain) && (self.signed_in)(url.path())
    }

    /// What the connector gets, when the cookies make a complete login.
    fn login(&self, found: impl Iterator<Item = (String, String)>) -> Option<serde_json::Value> {
        let kept: serde_json::Map<_, _> = found
            .filter(|(name, value)| self.cookies.contains(&name.as_str()) && !value.is_empty())
            .map(|(name, value)| (name, value.into()))
            .collect();
        self.cookies[..3]
            .iter()
            .all(|name| kept.contains_key(*name))
            .then(|| serde_json::json!({ "cookies": kept }))
    }
}

/// Look at the window until the site has signed it in or it is gone.
async fn watch_cookies(app: AppHandle, account_id: String, label: String, site: &'static Site) {
    let home = Url::parse(site.home).expect("a constant address");
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        if !window.url().is_ok_and(|url| site.is_signed_in_page(&url)) {
            continue;
        }
        let Ok(cookies) = window.cookies_for_url(home.clone()) else {
            continue;
        };
        let pairs = cookies.iter().map(|c| (c.name().to_string(), c.value().to_string()));
        if let Some(login) = site.login(pairs) {
            submit(&app, &account_id, login);
            let _ = window.destroy();
            crate::main_window::show(&app);
            return;
        }
    }
}

/// Open the sign-in window when a connector asks for one.
pub fn note_event(app: &AppHandle, event: &AppEvent) {
    let field = |name: &str| event.payload.get(name).and_then(|v| v.as_str());
    if event.kind != "auth.required" {
        return;
    }
    let Some(account_id) = field("account_id") else {
        return;
    };
    let target = match field("method") {
        Some("web_login") => field("url")
            .and_then(login_urls)
            .map(|(page, redirect)| (page, Finish::Return(redirect))),
        Some("web_cookies") => field("url")
            .and_then(|raw| Url::parse(raw).ok())
            .and_then(|page| Site::of(&page).map(|site| (page, Finish::Cookies(site)))),
        _ => return,
    };
    let Some((page, finish)) = target else {
        tracing::warn!("refused a sign-in page that is not plain HTTPS");
        return;
    };
    let (handle, account_id) = (app.clone(), account_id.to_string());
    // Windows and WebKitGTK both want windows made on the main thread.
    let _ = app.run_on_main_thread(move || open(&handle, account_id, page, finish));
}

/// Close the sign-in window of an account that is going away.
pub fn close(app: &AppHandle, account_id: &str) {
    if let Some(window) = app.get_webview_window(&label_for(account_id)) {
        let _ = window.destroy();
    }
}

/// Hand the connector the address the login returned to, or an empty one when the user gave up.
fn answer(app: &AppHandle, account_id: &str, callback_url: &str) {
    submit(app, account_id, serde_json::json!({ "callback_url": callback_url }));
}

fn submit(app: &AppHandle, account_id: &str, answer: serde_json::Value) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // Straight to the connector: a one-time code has no business in the keyring.
    if let Err(e) = state.connectors.submit_auth(account_id, answer) {
        tracing::warn!("the sign-in could not reach its connector: {e}");
    }
}

fn open(app: &AppHandle, account_id: String, page: Url, finish: Finish) {
    let label = label_for(&account_id);
    if let Some(stale) = app.get_webview_window(&label) {
        // Its page belongs to an earlier attempt, whose code the connector would refuse.
        if stale.navigate(page).is_ok() {
            let _ = stale.set_focus();
        }
        return;
    }
    let watch = match finish {
        Finish::Cookies(site) => Some(site),
        Finish::Return(_) => None,
    };
    let handle = app.clone();
    let (account, closing) = (account_id.clone(), label.clone());
    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(page))
        .title("Sign in")
        .inner_size(480.0, 720.0)
        .min_inner_size(360.0, 480.0)
        .center()
        .always_on_top(true)
        .incognito(true)
        .on_navigation(move |url| {
            if matches!(&finish, Finish::Return(redirect) if is_return(url, redirect)) {
                answer(&handle, &account, url.as_str());
                // Closing here would drop the webview this callback runs in.
                let (app, label) = (handle.clone(), closing.clone());
                tauri::async_runtime::spawn(async move {
                    if let Some(window) = app.get_webview_window(&label) {
                        let _ = window.destroy();
                    }
                    crate::main_window::show(&app);
                });
                return false;
            }
            matches!(url.scheme(), "https" | "about" | "blob" | "data")
        })
        .build();
    match built {
        Ok(window) => {
            #[cfg(target_os = "linux")]
            {
                crate::show_composed_text_inline(&window);
                crate::draw_without_waiting(&window);
            }
            let handle = app.clone();
            let watched = account_id.clone();
            // Only the user closes it this way; the code above destroys it.
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { .. } = event {
                    answer(&handle, &account_id, "");
                }
            });
            let _ = window.set_focus();
            if let Some(site) = watch {
                tauri::async_runtime::spawn(watch_cookies(app.clone(), watched, label, site));
            }
        }
        Err(e) => {
            tracing::error!("could not open the sign-in window: {e}");
            answer(app, &account_id, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://id.example/authorize?clientID=a&redirectURI=https%3A%2F%2Fapp.example%2Fcallback";

    #[test]
    fn the_return_address_is_read_from_the_page() {
        let (page, redirect) = login_urls(PAGE).expect("urls");
        assert_eq!(page.host_str(), Some("id.example"));
        assert_eq!(redirect.as_str(), "https://app.example/callback");
    }

    #[test]
    fn only_https_pages_open() {
        assert!(login_urls(&PAGE.replacen("https", "http", 1)).is_none());
        assert!(login_urls("https://id.example/authorize").is_none());
        assert!(login_urls("file:///etc/passwd?redirectURI=https%3A%2F%2Fa.example").is_none());
    }

    #[test]
    fn a_login_ends_on_the_pages_of_its_own_site() {
        let done = |site: usize, raw: &str| SITES[site].is_signed_in_page(&Url::parse(raw).unwrap());
        assert!(done(0, "https://www.facebook.com/messages/t/123"));
        assert!(done(0, "https://www.facebook.com/?sk=welcome"));
        assert!(!done(0, "https://www.facebook.com/login.php?next=x"));
        assert!(!done(0, "https://www.facebook.com/two_step_verification/two_factor/"));
        assert!(!done(0, "https://www.facebook.com/checkpoint/1"));
        assert!(!done(0, "https://www.facebook.com.evil.test/messages/"));
        assert!(!done(0, "http://www.facebook.com/messages/"));
        assert!(done(1, "https://www.instagram.com/"));
        assert!(done(1, "https://www.instagram.com/accounts/onetap/?next=%2F"));
        assert!(done(1, "https://www.instagram.com/direct/inbox/"));
        assert!(!done(1, "https://www.instagram.com/accounts/login/"));
        assert!(!done(1, "https://www.instagram.com/accounts/login/two_factor?next=%2F"));
        assert!(!done(1, "https://www.instagram.com/challenge/1/"));
        assert!(!done(1, "https://www.facebook.com/"));
        assert!(!done(1, "https://eviLinstagram.com/"));
    }

    #[test]
    fn only_a_complete_login_is_handed_over() {
        let pair = |name: &str| (name.to_string(), "v".to_string());
        let facebook = &SITES[0];
        assert!(facebook.login([pair("datr"), pair("sb")].into_iter()).is_none());
        let login = facebook.login(["c_user", "xs", "datr", "sb", "presence"].map(pair).into_iter()).unwrap();
        assert_eq!(login["cookies"]["c_user"], "v");
        assert!(login["cookies"].get("presence").is_none());
        let instagram = &SITES[1];
        assert!(instagram.login(["csrftoken", "mid", "datr"].map(pair).into_iter()).is_none());
        let login = instagram.login(["sessionid", "csrftoken", "ds_user_id", "other"].map(pair).into_iter()).unwrap();
        assert_eq!(login["cookies"].as_object().unwrap().len(), 3);
    }

    #[test]
    fn only_the_return_address_ends_the_login() {
        let redirect = Url::parse("https://app.example/callback").unwrap();
        let is = |raw: &str| is_return(&Url::parse(raw).unwrap(), &redirect);
        assert!(is("https://app.example/callback?code=1&state=2"));
        assert!(is("https://app.example/callback/?code=1"));
        assert!(!is("https://app.example/other?code=1"));
        assert!(!is("https://app.example.evil.test/callback?code=1"));
        assert!(!is("http://app.example/callback?code=1"));
    }
}
