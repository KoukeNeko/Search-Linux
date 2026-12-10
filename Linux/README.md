# Search for Linux

The Linux version of [Search](../README.md): one field, tabs down the left, nothing in the way.

This is an unofficial port. It is not made or supported by Office Commun, who make the Mac app; "Search" and the icon are theirs. It shares the Mac app's ideas, wording and block list, and none of its Swift code: it is a new, small Rust program around WebKitGTK, the same engine family the Mac app uses, so there is still no second browser engine to download.

## Install

On amd64. It is built and tested on Ubuntu 26.04. It uses nothing newer than GTK 4.12, libadwaita 1.5 and WebKitGTK 6.0, so Ubuntu 24.04 and Debian 13 should run it too, but nobody has tried.

```sh
curl -LO https://github.com/KoukeNeko/Search-Linux/releases/download/linux-continuous/search-browser_amd64.deb
sudo apt install ./search-browser_amd64.deb
```

The package is rebuilt on every push to `main`. It installs `/usr/bin/search-browser`, a desktop entry (`app.searchbrowser.Search`) and the icon, and it needs `libwebkitgtk-6.0-4`, `libadwaita-1-0` (1.5 or later) and `libgtk-4-1`. Search can be chosen as the default browser in your desktop's settings.

## What it does

- **One field.** Type an address and you go there; type words and you search. It finishes addresses from your own history and bookmarks, and nothing you type is sent anywhere until you press Return.
- **Chrome extensions.** Add one from the Chrome Web Store: open its page and press Add to Search, or paste its link in Extensions. Search downloads the package, checks the developer's signature against the extension's id, and asks before adding it, with what it will be able to do. Load Unpacked runs an extension from its folder, as Chrome's developer mode does. Extensions get their toolbar button and popup, pinned beside the field or in the puzzle menu, their options page, background page or service worker, content scripts and styles, context-menu items, keyboard commands, notifications, storage, messages and ports, alarms, cookies, tabs, scripting and user scripts, side panels, offscreen documents, native messaging hosts installed for Chrome or Chromium, `webRequest`, whose listeners hear a tab's requests and, in a Manifest V2 extension with `webRequestBlocking`, cancel or redirect them or change their headers, and `declarativeNetRequest`, whose block, allow and upgrade rules become WebKit content blockers. Web Store extensions are kept up to date. What WebKit can't give an extension it is told plainly: `declarativeNetRequest`'s redirect and header rules are skipped, and messages reach content scripts in a tab's top frame only.
- **A menu bar.** On a desktop with a global menu bar, as Nekoland, the menus are there and not in the window: File, Edit, View, Tabs, Spaces, Bookmarks, History and Extensions, each item with its shortcut, as the Mac app's. Elsewhere they stay in the window's menu.
- **Tabs down the left, or across the top.** `Ctrl+Shift+S` switches, `Ctrl+S` folds them away. Right-click a tab to pin, rename, duplicate, put to sleep or close it; a pinned tab stays put until it is unpinned or closed from that menu. `Ctrl+K` lists your open tabs by name. Close Other Tabs and Close Tabs Below are in the Tabs menu, and `Ctrl+Shift+M` mutes a tab.
- **Last session's tabs come back, and cost nothing until you click them.** A tab you have not looked at yet has no web view and no process, and a tab you close gives its process back at once. The same goes for a link you middle-click or Ctrl-click: it waits in a tab of its own and loads when you go to it.
- **Private tabs.** `Ctrl+Shift+N`. Each has its own cookie jar, is left out of the history and the session, and leaves nothing behind when it closes; what you hide on a page there is not remembered either.
- **An ad blocker that runs before the page.** The Mac app's list of trackers and ad networks, compiled once by WebKit and enforced in its networking. On by default; switch it off for a site in the menu, under Block Ads on This Site. On YouTube it takes the ads out of the player's own data, as the Mac app does, and mutes one that plays all the same.
- **Reading mode.** `Ctrl+Shift+R` strips a page down to the article; again brings the page back.
- **Hide anything, for good.** `Ctrl+Shift+H`, then click a cookie banner or an overlay. It is still gone on that site next time, before the page draws. `Ctrl+Shift+U` lists what is hidden on the site and brings things back.
- **Find on page.** `Ctrl+F`.
- **Split View.** `Ctrl+Shift+\` shows the tab in front and the next one side by side; again, apart. Right-click a tab for Show Beside This Tab. Both stay tabs in the list, and the side you click is the tab in front: the field, the buttons and the menus follow it.
- **Spaces.** Named sets of tabs, one shown at a time: New Space in the Spaces menu, `Ctrl+Alt+1`–`9` to go between them. Each keeps its tabs for when you come back; the sidebar's button names the one you are in.
- **Passwords.** When you sign in, Search offers to save the password, in your desktop's keyring (GNOME Keyring, KeePassXC, anything that speaks the Secret Service), never in its own files. Next time the page comes filled in, only on the very site it was saved for and only while the keyring is open; Fill Saved Password (`Ctrl+Shift+L`) unlocks it and fills. Settings lists them: click one to copy it, or remove it, and imports the CSV file another browser or password manager exports. Never in a private tab.
- **Bookmarks, history, downloads.** Each a searchable panel. Bookmarks go in folders (Edit Bookmark, `Ctrl+Alt+B`; a folder in a folder is written `Work / Docs`), the Bookmarks menu lists them, and they import from and export to the HTML file every browser reads. Clear History and Clear Browsing Data (`Ctrl+Shift+Delete`) are in the History menu.
- **Keywords and site search.** `yt cats` searches YouTube once `yt` is set up in Settings; any word, any site. Type a site's name (Reddit, `gh`, `wiki`…) and Tab to search it; a site whose home page says where its search is (OpenSearch) joins them by itself. Typing `history`, `settings` and the like runs them, and every menu command is offered by the words of its name (`priv tab`, `hide el`). A typo (`githbu`, `downlaods`) still finds what it meant. The search engine's suggestions can be turned on in Settings.
- **Scroll with the middle button,** as on Windows: turn it on in Settings, click the wheel on a page, and it scrolls towards the pointer. Single-key shortcuts can be turned on there too: on a page, J and K go to the next and previous tab, D closes it, V shows it in Split View, and / or Space starts a new search.
- **Peek.** Shift-click a link and it opens over the page; Open as Tab keeps it.
- **Split View of up to four tabs**, tabs that close by themselves after a while into History → Archived Tabs, a background for new tabs, and a bar when Wi-Fi wants a sign-in, each in Settings.
- **Your own filters.** Add EasyList or any AdBlock-style list in Settings, or write rules of your own; they join the built-in block list.
- **Dark pages, your own styles.** View → Dark Pages on This Site (`Ctrl+Shift+K`) turns a light site dark; Style This Site… keeps CSS of your own for it.
- **A new tab** shows your most visited sites. The bookmarks bar is in the View menu. JSON opens as a tree to fold. Tabs not looked at for an hour sleep by themselves. A site whose name didn't resolve is tried again. `mailto:` links can open in Gmail, Outlook or Fastmail.
- **Settings** (`Ctrl+,`): the search engine (or your own, as an address with `%s`) and keywords; whether last time's tabs come back, where new tabs open and whether the tabs are down the left; where downloads go; the ad blocker, third-party cookies and passwords; JavaScript, auto-play and page zoom; bookmarks import and export, and extensions.
- **Where a link goes,** in the page's corner while the pointer is on it. Save Page As keeps a page as one `.mhtml` file; Open File (`Ctrl+O`) opens one from disk; Copy as Markdown Link copies `[title](address)`.
- **Light or dark,** following the system; pages follow too.

## Keyboard

The Mac app's shortcuts, with Ctrl where it has ⌘.

| | |
|---|---|
| `Ctrl+L` address · `Ctrl+K` switch tab · `Ctrl+T` new tab · `Ctrl+W` close · `Ctrl+Shift+T` reopen | `Ctrl+[` `Ctrl+]` or `Alt+←` `Alt+→` back, forward · `Ctrl+Shift+[` `Ctrl+Shift+]` previous, next tab · `Ctrl+1`–`Ctrl+8` jump, `Ctrl+9` last tab |
| `Ctrl+Shift+S` tabs down the left or across the top · `Ctrl+S` fold the tabs away · `Ctrl+Shift+N` private tab | `Ctrl+Shift+R` reading mode · `Ctrl+Shift+H` hide something · `Ctrl+Shift+U` what is hidden here |
| `Ctrl+F` find · `Ctrl+D` duplicate tab · `Ctrl+Shift+C` copy address · `Ctrl+Shift+V` paste and go | `Ctrl+Shift+B` bookmark this page · `Ctrl+Shift+O` bookmarks · `Ctrl+Y` history · `Ctrl+Shift+J` downloads |
| `Ctrl+R` reload · `Ctrl+Alt+R` reload from origin · `Ctrl++` `Ctrl+-` `Ctrl+0` zoom | `Ctrl+P` print · `Ctrl+Shift+I` WebKit's Web Inspector · `Ctrl+Q` quit |
| `Ctrl+O` open file · `Ctrl+Shift+W` close window · `F11` full screen | `Ctrl+Shift+M` mute tab · `Ctrl+Shift+Delete` clear browsing data |
| `Ctrl+Shift+\` Split View · `Ctrl+Alt+1`–`9` spaces · `Ctrl+,` settings · `Ctrl+Shift+K` dark pages | `Ctrl+Alt+B` edit bookmark · `Ctrl+Shift+L` fill saved password |

`Esc` in the field puts the page's address back.

## What is not here

Left out of this port, on purpose or for now. [PARITY.md](PARITY.md) goes through the Mac app file by file.

- Sync with iCloud, and Handoff.
- Passkeys, password generation, and importing passwords from other browsers.
- Chrome themes, and the parts of extensions WebKit has no hook for (see above).
- The Mac app's own DevTools. WebKit's Web Inspector is there instead.
- Self-update. The package manager, or downloading the `.deb` again, updates it.
- The AI engine, page summaries and questions.
- Profiles, tab groups, pin folders, small windows, more than one window.
- Floating video, translation.
- The Mac app's YouTube and SoundCloud page scripts. Their network rules are in the block list; what only a script can skip is not skipped.
- The Mac app's settings WebKitGTK 2.42 has no hook for: HTTPS first, Global Privacy Control, and the like.

Reading mode is a small article finder, not the Mac app's.

## Where things are

| What | Where |
|---|---|
| Open tabs, spaces, history, bookmarks, hidden elements, downloads, site styles, settings | Small JSON files in `~/.local/share/search/`: `session.json`, `spaces.json`, `history.json`, `bookmarks.json`, `hidden.json`, `downloads.json`, `styles.json`, `settings.json` |
| Your filters, and the filter lists fetched | `my-filters.txt` and `lists/` in the same folder |
| Passwords | Your desktop's keyring, through the Secret Service |
| Cookies and site data | WebKit's own store, in `~/.local/share/search/webkit/` |
| Extensions | From the Web Store in `~/.local/share/search/Extensions/`, what they keep in `~/.local/share/search/extensions/`, the list in `extensions.json` |
| The compiled block lists | `~/.local/share/search/filters/` |
| Cache | `~/.cache/search/` |
| Anything else | Nowhere. There is no server, no account and no telemetry. |

## Without a GPU

In a virtual machine or under WSL, GTK and WebKit fall back to software OpenGL, which about doubles the memory Search uses. This starts it without:

```sh
GSK_RENDERER=cairo WEBKIT_DISABLE_COMPOSITING_MODE=1 search-browser
```

## Building it

```sh
sudo apt install cargo libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev
cd Linux
cargo test
cargo build --release
./package.sh        # search-browser_amd64.deb
```

Rust with the `gtk4`, `libadwaita` and `webkit6` crates, and `serde` for the JSON files. Native GTK widgets throughout: a libadwaita window, `AdwTabView` for the tabs, drawn either by `AdwTabBar` or as a list in the sidebar.

- `src/main.rs`: the window, the tabs, the field, the panels.
- `src/address.rs`: whether what you typed is a place or words (the Mac app's `Address.swift`).
- `src/shield.rs`: the block list, as WebKit content-blocker rules (the Mac app's `Shield.swift`).
- `src/store.rs`: the JSON files.
- `src/extensions.rs`: the extension host: `chrome-extension://`, background pages, content scripts, the chrome.* calls, the toolbar and the Extensions window.
- `src/ext_api.js`: chrome.* as extensions call it, run in each of an extension's pages and content-script worlds.
- `src/crx.rs`: the Web Store's CRX3 packages, their signatures checked before anything is unpacked (the Mac app's `Crx.swift`).
- `src/prefs.rs`: the settings window. `src/split.rs`: Split View. `src/spaces.rs`: spaces. `src/bookmarks.rs`: folders, the Bookmarks menu, and the HTML file.
- `src/filters.rs`: AdBlock lists to WebKit rules. `src/extras.rs` and `src/json.js`: Dusk, site styles, sleeping tabs, DNS retries, webmail, the JSON tree. `src/home.rs`: the new tab and the bookmarks bar.
- `src/secrets.rs`: the keyring, over D-Bus. `src/passwords.rs` and `src/logins.js`: offering, saving and filling passwords.
- `src/pick.js`, `src/reader.js`: hiding an element, and reading mode. Both run in a script world of their own, out of the page's reach.

## License

MIT, as the Mac app: see [LICENSE](../LICENSE).
