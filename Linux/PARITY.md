# The Mac app, feature by feature

Every file in `Sources/Search` of the Mac app, and what the Linux port does about it.

- **Here**: the Linux port has it.
- **Here, differently**: it does the same job another way, said how.
- **Not possible**: it rests on something only macOS or Apple has (Keychain, iCloud, AppKit, Apple's Passwords helper, Foundation Models), or on a WebKit hook WebKitGTK does not give.
- **Not yet**: could be done, isn't.

Plumbing with nothing to see (`App`, `Browser`, `Design`, `Prefs`, `Store`, `Registrable`, `Plate`, `PopoverSide`, `PopupGesture`, `DateOrder`, `MenuImages`, `Trim`, `WebProcess`, `TabDrag`, `TabGroup`, `TabGroups`, `BrowserPinFolders`, `CaptureChoices`, `PageDrafts`, `PageFind`, `PageHands`, `SettingsIndex`, `ExtensionFiles`, `ExtensionWorkerRecovery`, `ExtensionRedirectPolicy`, `ExtensionReturnNavigation`, `FilterRules`, `CustomFilters`, `Relaunch`, `SyncMerge`, `ICloudStandIn`, and the test benches `Bench`, `BenchSeams`, `FoldFrames`, `PaceFrames`, `ScrollFrames`, `PerfLog`) has its Linux counterpart wherever the feature it serves is here.

## The field, tabs and windows

| Mac | Linux |
|---|---|
| `Omnibox`, `Address`, `History`, `Fuzzy`, `Engine` | Here: one field, places or words, completion from history and bookmarks, every typed word in any order, a word with a letter wrong, missing or swapped still found below the exact matches (`fuzzy.rs`, as `Fuzzy.swift`), eight engines, and a custom one written as an address with `%s` or `{searchTerms}`, checked as the Mac's `Engine.written` checks it. |
| `AddressCommands` (menu commands typed in the field) | Here, the exact words (settings, new tab, private tab, new space, bookmarks, history, downloads, passwords, sidebar), offered as the first line while typing; Settings can turn it off. Part of one, an abbreviation or a typo (`down`, `dwn`, `downlaods`) is offered lower, never run on Return; and every enabled menu command, found by the words of its name in any order (`priv tab`, `hide el`, `zapper`), with its shortcut, and each Settings page by its name (`priv sett` for Privacy Settings). |
| `Keyword` (`yt cats`) | Here: Settings → General → Keywords. A word, then an `https` address with `%s`. |
| `SiteSearch` (Tab to search a site) | Here: the Mac's sixteen sites and their aliases (`yt`, `gh`, `wiki`…) and your keywords; type a name, Tab, then what to search. And sites learned as on the Mac: a site's https home page that names an OpenSearch description joins the list, named by its address (the description read from that site only, 64 KB at most, no cookies or redirects; never from a private tab; forty at most; forgotten with the history). |
| `EngineSuggest` | Here: the same eight endpoints, off until turned on in Settings, never in a private tab, never for an address, an email or what looks like a secret, no cookies, no redirects. |
| `AddressLine`, `AtRest`, `AtRestLine`, `SiteCard` | Here, differently: the field always shows the address; there is no site card. |
| `Side`, `TabBar`, `Fold`, `Toolbar`, `Tab`, `Session`, `Sleep` | Here: tabs down the left or across the top, folded away with `Ctrl+S`, last session back and asleep until clicked, put to sleep by hand, and by themselves after an hour not looked at (Settings; tabs playing sound and those in front stay awake). |
| `Pins`, `PinIconHome` | Here: pinned tabs. |
| `PinFolders`, `PinFolderViews`, `PinDrop`, `FolderPeek`, `MovePicked`, `LiveFolders` | Here, simpler (`folders.rs`): a pinned tab's menu → Move to Folder… puts it in a named folder among the pinned tabs, beside the folder's others; the sidebar draws the folder's line over them, a click folds or opens it (the tab in front still shows), and its menu renames or removes it. Kept with each tab in session.json. Folders in folders, dropping a tab in, peeking into a folded one, and live (feed) folders: not yet. |
| `Split`, `SplitView`, `SplitControls`, `SplitTabItem`, `PaneStage`, `MergeHint` | Here, two to four tabs side by side (`split.rs`): Show Beside This Tab adds one while there is room, a tab dragged from the sidebar onto the page goes beside it, and Tabs → Split Above and Below turns them one above the other. |
| `Spaces`, `SpaceSwipe`, `SpaceWheel`, `SpaceGradient`, `WashMix`, `SpacesSpread`, `SpacesExport`, `SpaceRoutes`, `LinkChooser`, `LinkChooserPanel` | Here: named spaces with their own tabs, `Ctrl+Alt+1`–`9` (`spaces.rs`). Cookies of their own come with a profile, as on the Mac, where a space shares its profile's. Each space's colour, the Mac's five (Spaces → Colour), washes the tab column and the bars above the page, never the page, 7% on a light desktop and 11% on a dark one, as on the Mac. Links sent to a space (the Mac's SpaceRoutes, Spaces → Sites for This Space…): a site and its subdomains, the most specific winning, each site in one space; a link from another program, and one a page opens in a new tab (target=_blank, Ctrl- or middle-click), switches to its space and opens there. A link followed in its tab, a typed address, private tabs and a window a script opens stay. A line of `*` in a space's sites is the Mac's "Everything else": a web link from another program that no site names opens there. A gradient of two or three colours, its strength and grain, swiping between spaces: not yet. |
| `Profiles`, `OneWindow`, `Windows`, `Twins`, `Little`, `PeekBeyond`, `ColumnCarry` | Here, differently: File → Profiles opens Personal or another profile, or makes a New Profile…, each a Search of its own (`--profile NAME`): its own window, folder under `profiles/`, spaces, tabs, history, bookmarks, cookies and site data, and a launcher of its own (`Search – Work`) so the desktop names and starts it. Passwords are shared, as the Mac's are; settings and extensions are each profile's own, where the Mac shares them. Two windows of one profile, and the Mac's one-window mode: not yet. |
| `TabSwitcher`, `TabJumps`, `TabShortcutHint` | Here, differently: `Ctrl+K` lists tabs by name; `Ctrl+1`–`9` jump. |
| `Closing`, `Archive` | Here: Settings → Close tabs left alone (12 hours to 30 days), into History → Archived Tabs for 30 days. As on the Mac, the time a tab was last looked at is kept in the session, so it goes on counting while Search is quit, and what is due closes at launch. |
| `PinPreview`, `TabMemory`, `UnreadBadge`, `TabLift`, `TabOffers`, `ColumnMenu`, `SideIcons`, `IconBackdrop`, `LiquidTab`, `Glass`, `WindowCorners`, `Lights`, `WindowTitle` | Not yet, or the desktop's own job (window corners, buttons and title are libadwaita's). |
| `Peek` | Here, differently: a Shift-clicked link opens over the page (82% by 86% of the window, the page dimmed); Escape or the close button ends it, Open as Tab (`Ctrl+Return`) keeps it as a tab beside, loaded again there. Pinch to grow it, and peeks that stay with their tab: not yet. |
| `Launcher`, `HotKey` | Not possible as such: a global hotkey is the desktop's to give. |
| `Stage`, `Stuck`, `DNSRetry`, `LoadTurns`, `KeptScroll`, `FrameZoom` | Here, differently: a page whose process ends is loaded again; WebKitGTK handles the rest itself. A site whose name didn't resolve is tried twice more, 2 and 4 seconds later. |
| `HomeGrid`, `HomeTiles` | Here, differently: a new tab shows your eight most visited sites as tiles. |
| `HomeTheme`, `ThemesPage` | Here, differently: the Mac's five gradients behind a new tab, a solid colour of yours, or a picture of yours copied into Search's folder, dimmed in a dark desktop, and an intensity that blends any of them into the plain page (Settings → New tab background). The Mac's own photographs and stickers: not yet. |
| `InternalPages` (`search://` pages) | Here, differently: Settings, history and the rest are windows, not tabs. |

## Pages

| Mac | Linux |
|---|---|
| `Shield`, `ShieldSettings`, `AdWalls`, `YouTubeAds`, `SoundCloudAds` | Here: the block list, off per site, off altogether in Settings. SoundCloud's audio ads and boxes as the Mac blocks them; the ad-wall fakes on the Mac's two sites, put on and taken off with the block list (`adwalls.js`); YouTube's page script, the ad schedule taken out of the player's data and its blocker tests answered in the page (`youtube.js`), and the mute while an ad plays all the same (`youtube-mute.js`), the Mac's own scripts. Restarting a held pre-roll is in the page script; the Shorts and ambient-light choices: not yet. |
| `CustomFilters` (your own filter lists) | Here: Settings → Privacy → Filter lists (EasyList and the like, fetched daily) and My filters, in AdBlock syntax, turned into WebKit content-blocker rules. WebKit can't do `$redirect`, `$csp`, `$removeparam` or procedural cosmetics (`:has-text`), so those lines are skipped. |
| `Curtain`, `Hidden` | Here: hide anything, for good, per site. |
| `Reader`, `Markdown` | Here: reading mode (a smaller article finder). |
| `Find` | Here. |
| `Dusk`, `SiteStyles` | Here, differently: View → Dark Pages on This Site (`Ctrl+Shift+K`) turns a light site dark with the Mac's fallback filter, pictures turned back, only while the desktop is dark and never on a page already dark (the Mac's nine-point test); View → Style This Site… keeps CSS of your own per site. |
| `DuskColours` | Not yet: Dusk inverts rather than repainting colour by colour. |
| `Translate`, `TidyTitles` | Not possible as on the Mac: Apple's on-device Translation framework, and Linux has no system translator. Sending pages to a web translator would break the Mac's “nothing is sent anywhere”. |
| `DataPages` | Here: JSON is shown as a tree to fold, with Raw to see it as sent. |
| `GoToSelection` | Here: right-click selected words for Go to the address they are and Search for them, each in a new tab (`selection.js`, `address::in_selection`). An address inside prose is found only when it is written with its scheme, or is localhost or a number: the Mac asks a data detector for bare names, which WebKitGTK has none of. |
| `LocalText` | Here: a file of this computer's that WebKit has no type for but reads as text (UTF-8, no NUL, 5 MB at most) is shown rather than downloaded (`extras::local_text`). |
| `ImageBackdrop` | Here: a picture opened in a tab of its own sits on dark grey, the Mac's script. |
| `ImageMenu` | Here, differently: the Mac's menu stands in for two items of its WebKit's that fail there; WebKitGTK's own (Open Image in New Window, Save Image As, Copy Image, Copy Image Address) works, Save Image As into Downloads and Copy Image pasting the picture. |
| `PDFUnclip`, `Snap` | Here, differently: Print to PDF, and Save Page As `.mhtml`. View → Capture… (`snap.rs`, `snap.js`): drag across an area, click an element, or Whole Page; Escape takes nothing. The picture goes on the clipboard and, but from a private tab, into Downloads as a PNG. An element taller than the window is cut at its edge. |
| `StatusLine` | Here: where a link goes, in the page's corner. |
| `Dialogs`, `HTTPAuthentication`, `ClientCertificates` | Here, differently: WebKitGTK's own alert, file and sign-in dialogs. |
| `Notifications`, `SiteLocation`, `PageQuestions`, `CaptureSign`, `PointerLock` | Here, differently: WebKitGTK asks for permissions itself; no per-tab camera indicator. |
| `Float`, `NativePiP`, `MeetPiP` | Not possible as on the Mac: WebKitGTK has no picture-in-picture, and on Wayland a window can't keep itself above other programs or move itself. A floating window inside Search: not yet. |
| `Player`, `MediaKeys`, `VideoKeys`, `LiveRate` | Here, differently: `Ctrl+Shift+M` mutes; media keys are the desktop's (MPRIS through WebKitGTK). |
| `FullScreenEscape`, `FullScreenLights`, `FullScreenReturn`, `FullScreenReveal`, `FullScreenTitle`, `FullScreenTransition` | Here, differently: `F11`, and a video in full screen takes the window. |
| `Swipe`, `WheelGlide`, `AutoScroll`, `Scrollbars`, `ModernKeys` | Here, differently: WebKitGTK's back/forward gesture and GTK's scrolling; scrolling with the middle button as on Windows, the Mac's own script, off until turned on in Settings. Single-key shortcuts on a page (J, K, D, V, / and Space, never in a field), off until turned on in Settings (`keys.js`). |
| `FrameRate` | Not possible: WebKitGTK follows the display. |
| `Substitutions`, `CompositionReturn`, `KeyLayout`, `SecureInput` | Here, differently: GTK's input methods; shortcuts already work on any layout. |
| `CleanLink` | Here: Edit › Copy Clean Link. |
| `Privacy`, `SessionCookies`, `Proxy` | Here, differently: third-party cookies blocked, WebKit's tracking prevention on, the desktop's proxy. Global Privacy Control as pages read it, `navigator.globalPrivacyControl` true in every frame (Settings → Privacy, on at first); the `Sec-GPC: 1` header WebKitGTK gives no way to add, not possible. A proxy of Search's own as on the Mac (Settings → Privacy → Proxy, `proxy.rs`): HTTP or SOCKS5, with a user name and a password kept in the keyring, applied with its button to every page session, private ones too, and to Search's own requests (suggestions, filter lists, extensions); this computer and .local names direct, and one that can't be reached fails rather than going direct. One quirk is WebKitGTK's: the first plain-http page through an HTTP proxy that asks for a password fails once (https and SOCKS5 don't). Per profile, as each profile is its own program. |
| `CaptivePortal`, `CaptivePortalBar` | Here, differently: off at first as on the Mac; turned on, a bar says “Wi-Fi sign-in required” when NetworkManager (through GIO) finds a portal, and opens the login page. |
| `Inspector`, `DevMode` | Here: WebKit's Web Inspector, `Ctrl+Shift+I`. |
| `DevToolsPackages`, and `Sources/DevToolsFull`, `DevToolsLite`, `DevToolsShared`, `SearchPluginAPI` | Not possible as such: the packages are macOS bundles. WebKit's Web Inspector covers Elements, Console, Sources, Network, Storage and Timelines. |
| `UserScripts` | Here, differently: extensions' `userScripts`; no userscript manager of Search's own. |
| `PageOutline`, `AgentControl`, `AgentTrust`, `AgentBanner` | Done: Settings › Privacy › "Let coding agents use Search" opens `agent.sock` in Search's folder (folder 0700, socket 0600, this user's programs only), and `./search-mcp` (the Mac's, with the Linux folder) speaks to it. Each connection asks Allow / Don't Allow, naming the program; allowed, a toast says so with Stop. Agents work only in tabs of their own (marked, never saved, never offered your logins), with the Mac's page scripts unchanged: outline, read, find, fill, click, type, press, scroll, wait, screenshot with secret fields and frames left out, secrets taken out of addresses, the Mac's selector rule. Not: seeing the person's tabs, "Always allow", spaces in hello. A click is the element's click() and keys are the page's own events, as GTK gives a program no way to press. |

## Bookmarks, history, downloads, data

| Mac | Linux |
|---|---|
| `Bookmarks`, `BookmarksFile`, `BookmarksExport` | Here: folders, the Bookmarks menu, HTML import and export (`bookmarks.rs`). |
| `BookmarksBar` | Here: View → Show Bookmarks Bar; bookmarks outside folders as buttons, each top folder as a menu. |
| `Recall`, `History` | Here: History panel, Clear History, Clear Browsing Data. |
| `Fetching`, `Loot`, `DownloadsFloat`, `DownloadFlight`, `Screenshots` | Here, differently: Downloads panel and a toast to open the file. |
| `Import`, `ImportFile`, `ImportPanel`, `ImportRecord`, `ImportSession`, `ImportArc`, `ImportZen`, `ImportGeckoTabs`, `ImportSidebars`, `ImportWebKit` | Here for bookmarks, from any browser's HTML file. Passwords from the CSV file Chrome, Firefox, Bitwarden and the like export, read by column name into the keyring (Settings → Import passwords…). Bookmarks read straight from other browsers on this computer (Bookmarks → Import From Another Browser…, `bookmarks.rs`): Chrome, Chromium, Brave, Edge, Vivaldi and Opera from their Bookmarks file, Firefox, LibreWolf, Zen and Floorp from their newest daily backup (LZ4-packed JSON), Flatpak and Snap installs too, every profile run together, the bar at the top and the rest in Other, Menu and Mobile, as on the Mac. Their history too, from a copy of each profile's SQLite file (Chromium's `History`, Firefox's `places.sqlite`) read through the system's libsqlite3: the newest 5000 pages a profile, web pages only, a page both browsers have visited as often as both say, Search's history kept newest first. Passwords and open tabs, in Chromium's encrypted store and session files: not yet. Safari's ZIP: not applicable. |
| `Sync`, `ICloudSync`, `SyncDefault`, `Handoff` | Not possible (iCloud, Handoff); syncing through a shared folder: not yet. |

## Passwords and forms

| Mac | Linux |
|---|---|
| `Forms`, `Vault`, `Passwords`, `Accounts`, `TypedPassword` | Here: offer to save on sign-in, fill next time, list, copy and remove, in the desktop's keyring through the Secret Service (`secrets.rs`, `passwords.rs`, `logins.js`). The caret in a sign-in box hangs the site's accounts under it, name and site, drawn by Search so the names never enter the page; a click, or ↓ ↑ and Return from the box itself, fills the form, reading only that password. A box of an address form hangs your card under it the same way (below). Passkeys: not yet. |
| `ApplePasswords`, `ApplePasswordsOffer`, `ApplePasswordsProtocol`, `ApplePasswordsSettings`, `AppleKeeper` | Not possible: Apple's Passwords app. |
| `Passkeys` | Not possible in WebKitGTK 2.42. |
| `Cards`, `CardsUI`, `MeCard`, `EmailTypo` | `MeCard` here: Linux has no Contacts card, so "Your card…" in Settings › Privacy keeps name, company, email, phone, address and country (`store::MeCard`). The caret in a box that takes one (by its autocomplete, or what it is called) hangs the card under it, drawn by Search; a click or ↓ and Return fills every empty, visible box of that form, selects too (`logins.js`, `passwords.rs`). Not in private or agent tabs. `EmailTypo` only checks the Mac app's own newsletter field: not applicable. Payment cards here too, off until turned on (Settings › Privacy › Save and fill payment cards, `cards.rs`): after a checkout with a number that passes the Luhn check is sent, a toast offers to keep it; the number, the name on it and the expiry go in the keyring, never the security code. Under a card box (by its autocomplete or what it is called) the cards hang by brand, last four digits and expiry; picked, that one is read and fills the form's empty card boxes, the expiry as the box writes it, and the caret goes to the security code's box. Only on https pages (a loopback page in a test build), never in a private or an agent's tab. Saved cards lists and removes them. The Mac's owner check (Touch ID) before a fill, the postal addresses kept beside cards, and cards inside a payment service's frame: not yet. |

## Extensions

| Mac | Linux |
|---|---|
| `Extensions`, `ExtensionsUI`, `ExtensionShims`, `ExtensionPopup`, `ExtensionNative`, `ExtensionOffscreen`, `ExtensionOptionalGrants`, `ExtensionSiteAccess`, `ExtensionWatch`, `ExtensionSandbox`, `ExtensionPageScript`, `SidePanel`, `Crx`, `StoreRelay` | Here, in Search's own extension host (`extensions.rs`, `ext_api.js`, `crx.rs`): Web Store install with the signature checked, popups, background pages and service workers, content scripts, the chrome.* calls, side panels, offscreen documents, native messaging, `declarativeNetRequest` blocks. |
| `ExtensionProxy` | Here, further than the Mac, which checks what an extension sets but routes nothing yet: `chrome.proxy.settings` with the `proxy` permission. `direct`, `system` and `fixed_servers` (one HTTP or SOCKS5 proxy, its bypass list) are followed, over the proxy in Settings as in Chrome, by pages and Search's own requests alike; a PAC script, auto-detection, an HTTPS or SOCKS4 proxy are refused so the extension hears so. `get` says whose it is. Turned off or removed, the extension's proxy goes with it. Different proxies per scheme, a proxy that asks for a password, and keeping it over a restart: not yet. |
| `ExtensionExternal` | Here: a website an extension lists under `externally_connectable` gets `chrome.runtime.sendMessage(extensionId, …)`, promise or callback, and the extension's `runtime.onMessageExternal` hears it with the tab's address and origin as the sender, read from the tab, never from what the page says. A page no extension lists gets no `chrome`, so no site is told this is Chrome; a message for an extension that isn't there or doesn't list the page fails with Chrome's "Receiving end does not exist". A website's `runtime.connect` (a lasting port): not yet. |
| `ExtensionDevtools`, `ExtensionCapture`, `RecordingIndicator`, `ExtensionFetch`, `ExtensionSocket` | Not yet, or not possible where WebKitGTK has no hook (`webRequest`, `devtools` panels, redirect rules). |
| `SafariApps` | Not possible: Safari extensions inside Mac apps. |

## The program

| Mac | Linux |
|---|---|
| `Settings` | Here: engine, tabs, downloads, ad blocker, cookies, passwords, JavaScript, auto-play, zoom, bookmarks and extensions (`prefs.rs`). The rest of the Mac app's settings follow the features above. |
| `Shortcuts`, `ShortcutsPage` | Here: the Mac app's shortcuts with Ctrl, and Settings → Shortcuts lists every command of the menu bar with its keys (`shortcuts.rs`). A click asks for new ones (Backspace for none, Reset for its own); keys another command had are taken from it, and Settings says so. Kept in settings.json; the menu bar shows them at once. |
| `Links`, `AppSites`, `Webmail` | Here, differently: Search can be the default browser; links to other apps go to the desktop. `mailto:` links open in Gmail, Outlook or Fastmail when chosen in Settings. |
| `Sharing`, `Scripting` | Not possible as such (macOS Share sheet, AppleScript). |
| `Updater`, `UpdateNotice`, `WhatsNew`, `Welcome`, `About`, `OptIn`, `IPhoneAsk` | Here, differently: About; updates come from the package. |
| `AI`, `AIAssist`, `AIClient`, `AIEngine`, `AIPage`, `AISignIn` | Not shipped on the Mac either: `AI.shipped = false` hides all of it there (“held back from 1.0.5”). Left out until the Mac ships it. |
