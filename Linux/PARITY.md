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
| `Omnibox`, `Address`, `History`, `Fuzzy`, `Engine` | Here: one field, places or words, completion from history and bookmarks (typo-tolerant matching: not yet), eight engines. Custom engine templates: not yet. |
| `AddressCommands` (menu commands typed in the field) | Not yet. |
| `Keyword` (`yt cats`) | Here: Settings → General → Keywords. A word, then an `https` address with `%s`. |
| `SiteSearch` (Tab to search a site), `EngineSuggest` | Not yet. |
| `AddressLine`, `AtRest`, `AtRestLine`, `SiteCard` | Here, differently: the field always shows the address; there is no site card. |
| `Side`, `TabBar`, `Fold`, `Toolbar`, `Tab`, `Session`, `Sleep` | Here: tabs down the left or across the top, folded away with `Ctrl+S`, last session back and asleep until clicked, put to sleep by hand, and by themselves after an hour not looked at (Settings; tabs playing sound and those in front stay awake). |
| `Pins`, `PinIconHome` | Here: pinned tabs. |
| `PinFolders`, `PinFolderViews`, `PinDrop`, `FolderPeek`, `MovePicked`, `LiveFolders` | Not yet. |
| `Split`, `SplitView`, `SplitControls`, `SplitTabItem`, `PaneStage`, `MergeHint` | Here, for two tabs side by side (`split.rs`). Three or four, and dropping a tab on another to split: not yet. |
| `Spaces`, `SpaceSwipe`, `SpaceWheel`, `SpaceGradient`, `WashMix`, `SpacesSpread`, `SpacesExport`, `SpaceRoutes`, `LinkChooser`, `LinkChooserPanel` | Here: named spaces with their own tabs, `Ctrl+Alt+1`–`9` (`spaces.rs`). Each space's own cookies, colours, swiping between them, routing links to a space: not yet. |
| `Profiles`, `OneWindow`, `Windows`, `Twins`, `Little`, `PeekBeyond`, `ColumnCarry` | Not yet: one window, one profile. |
| `TabSwitcher`, `TabJumps`, `TabShortcutHint` | Here, differently: `Ctrl+K` lists tabs by name; `Ctrl+1`–`9` jump. |
| `Closing`, `Archive` | Not yet. |
| `PinPreview`, `TabMemory`, `UnreadBadge`, `TabLift`, `TabOffers`, `ColumnMenu`, `SideIcons`, `IconBackdrop`, `LiquidTab`, `Glass`, `WindowCorners`, `Lights`, `WindowTitle` | Not yet, or the desktop's own job (window corners, buttons and title are libadwaita's). |
| `Peek` | Not yet. |
| `Launcher`, `HotKey` | Not possible as such: a global hotkey is the desktop's to give. |
| `Stage`, `Stuck`, `DNSRetry`, `LoadTurns`, `KeptScroll`, `FrameZoom` | Here, differently: a page whose process ends is loaded again; WebKitGTK handles the rest itself. A site whose name didn't resolve is tried twice more, 2 and 4 seconds later. |
| `HomeGrid`, `HomeTiles` | Here, differently: a new tab shows your eight most visited sites as tiles. |
| `HomeTheme`, `ThemesPage` | Not yet. |
| `InternalPages` (`search://` pages) | Here, differently: Settings, history and the rest are windows, not tabs. |

## Pages

| Mac | Linux |
|---|---|
| `Shield`, `ShieldSettings`, `AdWalls`, `YouTubeAds`, `SoundCloudAds` | Here: the block list, off per site, off altogether in Settings. The YouTube and SoundCloud page scripts and the ad-wall fakes: not yet. |
| `CustomFilters` (your own filter lists) | Here: Settings → Privacy → Filter lists (EasyList and the like, fetched daily) and My filters, in AdBlock syntax, turned into WebKit content-blocker rules. WebKit can't do `$redirect`, `$csp`, `$removeparam` or procedural cosmetics (`:has-text`), so those lines are skipped. |
| `Curtain`, `Hidden` | Here: hide anything, for good, per site. |
| `Reader`, `Markdown` | Here: reading mode (a smaller article finder). |
| `Find` | Here. |
| `Dusk`, `SiteStyles` | Here, differently: View → Dark Pages on This Site (`Ctrl+Shift+K`) turns a light site dark with an invert filter, pictures turned back; View → Style This Site… keeps CSS of your own per site. |
| `DuskColours` | Not yet: Dusk inverts rather than repainting colour by colour. |
| `Translate`, `TidyTitles` | Not possible: Apple's on-device models. |
| `DataPages` | Here: JSON is shown as a tree to fold, with Raw to see it as sent. |
| `LocalText`, `ImageBackdrop`, `ImageMenu`, `GoToSelection` | Not yet. |
| `PDFUnclip`, `Snap` | Here, differently: Print to PDF, and Save Page As `.mhtml`. Screenshots of an area: not yet. |
| `StatusLine` | Here: where a link goes, in the page's corner. |
| `Dialogs`, `HTTPAuthentication`, `ClientCertificates` | Here, differently: WebKitGTK's own alert, file and sign-in dialogs. |
| `Notifications`, `SiteLocation`, `PageQuestions`, `CaptureSign`, `PointerLock` | Here, differently: WebKitGTK asks for permissions itself; no per-tab camera indicator. |
| `Float`, `NativePiP`, `MeetPiP` | Not yet. |
| `Player`, `MediaKeys`, `VideoKeys`, `LiveRate` | Here, differently: `Ctrl+Shift+M` mutes; media keys are the desktop's (MPRIS through WebKitGTK). |
| `FullScreenEscape`, `FullScreenLights`, `FullScreenReturn`, `FullScreenReveal`, `FullScreenTitle`, `FullScreenTransition` | Here, differently: `F11`, and a video in full screen takes the window. |
| `Swipe`, `WheelGlide`, `AutoScroll`, `Scrollbars`, `ModernKeys` | Here, differently: WebKitGTK's back/forward gesture and GTK's scrolling. Middle-click autoscroll, single-key shortcuts: not yet. |
| `FrameRate` | Not possible: WebKitGTK follows the display. |
| `Substitutions`, `CompositionReturn`, `KeyLayout`, `SecureInput` | Here, differently: GTK's input methods; shortcuts already work on any layout. |
| `CleanLink` | Here: Edit › Copy Clean Link. |
| `Privacy`, `SessionCookies`, `Proxy` | Here, differently: third-party cookies blocked, WebKit's tracking prevention on, the desktop's proxy. Global Privacy Control, a proxy of Search's own: not yet. |
| `CaptivePortal`, `CaptivePortalBar` | Not yet (NetworkManager knows; WebKitGTK doesn't). |
| `Inspector`, `DevMode` | Here: WebKit's Web Inspector, `Ctrl+Shift+I`. |
| `DevToolsPackages`, and `Sources/DevToolsFull`, `DevToolsLite`, `DevToolsShared`, `SearchPluginAPI` | Not possible as such: the packages are macOS bundles. WebKit's Web Inspector covers Elements, Console, Sources, Network, Storage and Timelines. |
| `UserScripts` | Here, differently: extensions' `userScripts`; no userscript manager of Search's own. |
| `PageOutline`, `AgentControl`, `AgentTrust`, `AgentBanner` | Not yet. |

## Bookmarks, history, downloads, data

| Mac | Linux |
|---|---|
| `Bookmarks`, `BookmarksFile`, `BookmarksExport` | Here: folders, the Bookmarks menu, HTML import and export (`bookmarks.rs`). |
| `BookmarksBar` | Here: View → Show Bookmarks Bar; bookmarks outside folders as buttons, each top folder as a menu. |
| `Recall`, `History` | Here: History panel, Clear History, Clear Browsing Data. |
| `Fetching`, `Loot`, `DownloadsFloat`, `DownloadFlight`, `Screenshots` | Here, differently: Downloads panel and a toast to open the file. |
| `Import`, `ImportFile`, `ImportPanel`, `ImportRecord`, `ImportSession`, `ImportArc`, `ImportZen`, `ImportGeckoTabs`, `ImportSidebars`, `ImportWebKit` | Here for bookmarks, from any browser's HTML file. Reading other browsers' profiles directly, passwords CSV, open tabs: not yet. |
| `Sync`, `ICloudSync`, `SyncDefault`, `Handoff` | Not possible (iCloud, Handoff); syncing through a shared folder: not yet. |

## Passwords and forms

| Mac | Linux |
|---|---|
| `Forms`, `Vault`, `Passwords`, `Accounts`, `TypedPassword` | Here: offer to save on sign-in, fill next time, list, copy and remove, in the desktop's keyring through the Secret Service (`secrets.rs`, `passwords.rs`, `logins.js`). The dropdown of accounts under a field: not yet. |
| `ApplePasswords`, `ApplePasswordsOffer`, `ApplePasswordsProtocol`, `ApplePasswordsSettings`, `AppleKeeper` | Not possible: Apple's Passwords app. |
| `Passkeys` | Not possible in WebKitGTK 2.42. |
| `Cards`, `CardsUI`, `MeCard`, `EmailTypo` | Not yet. |

## Extensions

| Mac | Linux |
|---|---|
| `Extensions`, `ExtensionsUI`, `ExtensionShims`, `ExtensionPopup`, `ExtensionNative`, `ExtensionOffscreen`, `ExtensionOptionalGrants`, `ExtensionSiteAccess`, `ExtensionWatch`, `ExtensionSandbox`, `ExtensionPageScript`, `SidePanel`, `Crx`, `StoreRelay` | Here, in Search's own extension host (`extensions.rs`, `ext_api.js`, `crx.rs`): Web Store install with the signature checked, popups, background pages and service workers, content scripts, the chrome.* calls, side panels, offscreen documents, native messaging, `declarativeNetRequest` blocks. |
| `ExtensionDevtools`, `ExtensionCapture`, `RecordingIndicator`, `ExtensionProxy`, `ExtensionExternal`, `ExtensionFetch`, `ExtensionSocket` | Not yet, or not possible where WebKitGTK has no hook (`webRequest`, `devtools` panels, redirect rules). |
| `SafariApps` | Not possible: Safari extensions inside Mac apps. |

## The program

| Mac | Linux |
|---|---|
| `Settings` | Here: engine, tabs, downloads, ad blocker, cookies, passwords, JavaScript, auto-play, zoom, bookmarks and extensions (`prefs.rs`). The rest of the Mac app's settings follow the features above. |
| `Shortcuts`, `ShortcutsPage` | Here, differently: the Mac app's shortcuts with Ctrl; editing them: not yet. |
| `Links`, `AppSites`, `Webmail` | Here, differently: Search can be the default browser; links to other apps go to the desktop. `mailto:` links open in Gmail, Outlook or Fastmail when chosen in Settings. |
| `Sharing`, `Scripting` | Not possible as such (macOS Share sheet, AppleScript). |
| `Updater`, `UpdateNotice`, `WhatsNew`, `Welcome`, `About`, `OptIn`, `IPhoneAsk` | Here, differently: About; updates come from the package. |
| `AI`, `AIAssist`, `AIClient`, `AIEngine`, `AIPage`, `AISignIn` | Not yet. |
