//! View › Clear Site Data and Reload… (the Mac's SiteDataReload.swift): the site in front's
//! cookies, storage and cached files cleared in the page's own session, after asking, then the
//! page loaded again from the network. Other sites are left as they are.

use crate::{Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::glib::{self, translate::{IntoGlib, ToGlibPtr}};
use std::rc::Rc;
use webkit::prelude::*;

/// The site a web page's data is kept under: its registrable domain (example.co.uk for
/// a.example.co.uk), as WebKit groups its website data records; an address or a local name as it is.
pub fn site(url: &str) -> Option<String> {
    let parsed = glib::Uri::parse(url, glib::UriFlags::NONE).ok()?;
    if !["http", "https"].contains(&parsed.scheme().to_ascii_lowercase().as_str()) {
        return None;
    }
    let host = parsed.host()?.to_lowercase();
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    (!host.is_empty()).then(|| domain(host))
}

fn domain(host: &str) -> String {
    // libsoup loads its suffix list on first use without a lock; the tests ask from several threads.
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| unsafe {
        soup::ffi::soup_tld_get_base_domain(c"example.com".as_ptr(), std::ptr::null_mut());
    });
    let Ok(name) = std::ffi::CString::new(host) else { return host.to_string() };
    // The answer points into the name it was given; soup3's binding reads it after freeing its copy.
    let base = unsafe { soup::ffi::soup_tld_get_base_domain(name.as_ptr(), std::ptr::null_mut()) };
    if base.is_null() {
        return host.to_string();
    }
    unsafe { std::ffi::CStr::from_ptr(base) }.to_string_lossy().into_owned()
}

/// WebKit's own record names are already registrable domains; an IP address is itself.
fn includes(record: &str, site: &str) -> bool {
    domain(&record.to_lowercase()) == site
}

/// Everything a session keeps, cookies, storage and caches, removed.
pub fn clear_all(network: &webkit::NetworkSession) {
    // And the session cookies kept for the next launch.
    crate::session_cookies::forget(network);
    if let Some(manager) = network.website_data_manager() {
        // Not in webkit6's bindings; a time span of 0 is everything.
        unsafe { webkit::ffi::webkit_website_data_manager_clear(manager.to_glib_none().0, webkit::WebsiteDataTypes::ALL.into_glib(), 0, std::ptr::null_mut(), None, std::ptr::null_mut()) };
    }
}

impl Browser {
    pub fn clear_site_and_reload(self: &Rc<Self>) {
        let Some(view) = self.current_view() else { return };
        let address = view.uri().map(String::from).unwrap_or_default();
        let Some(site) = site(&address) else { return };
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Clear data for {site} and reload?"))
            .body("This clears cookies, storage and cached files. You may lose unsaved work or have to sign in again, even in other tabs.")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear and Reload")]);
        dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.connect_response(Some("clear"), move |_, _| {
            // Reloaded once the data is gone, if the tab still shows the page it was asked over.
            let (v, address) = (view.downgrade(), address.clone());
            remove(&view, &site, webkit::WebsiteDataTypes::ALL, move || {
                if let Some(view) = v.upgrade().filter(|v| v.uri().as_deref() == Some(address.as_str())) {
                    view.reload_bypass_cache();
                }
            });
        });
        dialog.present(Some(&self.window));
    }
}

/// `types` of `site`'s data removed from the view's own session (a private tab's is its own),
/// then `done`.
pub fn remove(view: &webkit::WebView, site: &str, types: webkit::WebsiteDataTypes, done: impl FnOnce() + 'static) {
    let Some(manager) = view.network_session().and_then(|s| s.website_data_manager()) else { return done() };
    let site = site.to_string();
    manager.clone().fetch(types, NO_CANCEL, move |records| {
        let gone: Vec<webkit::WebsiteData> = records.unwrap_or_default().into_iter().filter(|r| r.name().is_some_and(|n| includes(&n, &site))).collect();
        // WebKit refuses an empty list and never answers.
        if gone.is_empty() {
            return done();
        }
        type Done = Box<dyn FnOnce()>;
        let done = Box::into_raw(Box::new(Box::new(done) as Done));
        unsafe extern "C" fn removed(source: *mut glib::gobject_ffi::GObject, result: *mut gtk::gio::ffi::GAsyncResult, data: glib::ffi::gpointer) {
            let done = *Box::from_raw(data as *mut Done);
            webkit::ffi::webkit_website_data_manager_remove_finish(source as *mut _, result, std::ptr::null_mut());
            done();
        }
        // Not in webkit6's bindings. WebKit reads the list during the call.
        unsafe {
            let mut list: *mut glib::ffi::GList = std::ptr::null_mut();
            for record in &gone {
                let record: *mut webkit::ffi::WebKitWebsiteData = record.to_glib_none().0;
                list = glib::ffi::g_list_prepend(list, record as glib::ffi::gpointer);
            }
            webkit::ffi::webkit_website_data_manager_remove(manager.to_glib_none().0, types.into_glib(), list, std::ptr::null_mut(), Some(removed), done as glib::ffi::gpointer);
            glib::ffi::g_list_free(list);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites() {
        assert_eq!(site("https://a.b.example.co.uk/x?y").as_deref(), Some("example.co.uk"));
        assert_eq!(site("http://www.example.com/").as_deref(), Some("example.com"));
        assert_eq!(site("http://127.0.0.1:8771/wr.html").as_deref(), Some("127.0.0.1"));
        assert_eq!(site("http://localhost:3000/").as_deref(), Some("localhost"));
        assert_eq!(site("file:///tmp/a.html"), None);
        assert_eq!(site("about:blank"), None);
        assert!(includes("example.co.uk", "example.co.uk") && includes("127.0.0.1", "127.0.0.1") && !includes("other.co.uk", "example.co.uk"));
    }
}
