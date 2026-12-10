/* Search's web process extension, for chrome.webRequest (extensions/web_request.rs). WebKitGTK
 * tells only a page's own web process of the requests the page makes, in its send-request
 * signal. Each http(s) request is said to the tab's view while an extension listens; while one
 * may block (webRequestBlocking), the request waits here for the answer, two seconds at most,
 * and is let go, cancelled, sent elsewhere or sent with the headers the extension gave.
 * It takes your filter lists' $removeparam parameters off an address before it goes. It also says which process a page is in (search-pid, for a tab's memory), and holds or fails the
 * requests of a page the device toolbar throttles. A tab's next site may be in a new process,
 * whose page can't ask its view (WebKit drops a provisional page's messages), so Search tells
 * every process where each throttled tab is going, and a new page whose first request goes there
 * takes that tab's throttling; it is told again whenever the throttling changes. */
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <webkit/webkit-web-process-extension.h>

/* Told by Search (search-webrequest): whether anyone listens, whether a listener may block,
 * whether requests carry Global Privacy Control's Sec-GPC header, and each throttled tab's
 * navigation: its address (no fragment), the latency its requests are held (ms), offline. */
static gboolean watching, blocking, gpc;
static GVariant *navigations;

/* Your filter lists' $removeparam filters (filters.rs): the parameters taken off an address before
 * it is asked for, on no page of a site the block list is off for. None, nothing is looked at. */
typedef struct {
  gboolean exception, invert;
  GRegex *url;                /* NULL: any address */
  char **sites, **not_sites;  /* the page's site is one of, is none of */
  char **types;               /* Sec-Fetch-Dest values; none: documents and frames */
  char *name;                 /* a parameter's name, */
  GRegex *pair;               /* or a pattern over name=value; neither, every parameter */
} Strip;
static GPtrArray *strips;
static char **paused;

static void strip_free(gpointer data)
{
  Strip *s = data;
  if (s->url)
    g_regex_unref(s->url);
  if (s->pair)
    g_regex_unref(s->pair);
  g_strfreev(s->sites);
  g_strfreev(s->not_sites);
  g_strfreev(s->types);
  g_free(s->name);
  g_free(s);
}

static void strips_told(GVariant *list)
{
  g_clear_pointer(&strips, g_ptr_array_unref);
  if (!list || !g_variant_n_children(list))
    return;
  strips = g_ptr_array_new_with_free_func(strip_free);
  GVariantIter each;
  gboolean exception, invert;
  const char *url, *name, *pair;
  char **sites, **not_sites, **types;
  g_variant_iter_init(&each, list);
  while (g_variant_iter_next(&each, "(bb&s^as^as^as&s&s)", &exception, &invert, &url, &sites, &not_sites, &types, &name, &pair)) {
    Strip *s = g_new0(Strip, 1);
    s->exception = exception;
    s->invert = invert;
    s->sites = sites;
    s->not_sites = not_sites;
    s->types = types;
    s->name = *name ? g_strdup(name) : NULL;
    /* A pattern GLib can't read: the filter is left out. */
    if ((*url && !(s->url = g_regex_new(url, G_REGEX_OPTIMIZE, 0, NULL))) || (*pair && !(s->pair = g_regex_new(pair, G_REGEX_OPTIMIZE, 0, NULL)))) {
      strip_free(s);
      continue;
    }
    g_ptr_array_add(strips, s);
  }
}

/* A host that is `site` or a name under it. */
static gboolean on_site(const char *host, char **list)
{
  size_t length = strlen(host);
  for (char **site = list; site && *site; site++) {
    size_t n = strlen(*site);
    if (!g_ascii_strcasecmp(host, *site) || (length > n && host[length - n - 1] == '.' && !g_ascii_strcasecmp(host + length - n, *site)))
      return TRUE;
  }
  return FALSE;
}

static gboolean takes(Strip *s, const char *pair, size_t name_length)
{
  gboolean hit = s->name ? strlen(s->name) == name_length && !strncmp(pair, s->name, name_length) : s->pair ? g_regex_match(s->pair, pair, 0, NULL) : TRUE;
  return s->invert ? !hit : hit;
}

/* The request's address with the parameters your filters take off it, or NULL for none taken. The
 * page's site is the document's own for a document, else the page's. */
static char *stripped(WebKitWebPage *page, const char *uri, SoupMessageHeaders *headers)
{
  const char *query = strchr(uri, '?');
  if (!strips || !query)
    return NULL;
  const char *dest = headers ? soup_message_headers_get_one(headers, "Sec-Fetch-Dest") : NULL;
  dest = dest ? dest : "";
  gboolean document = !strcmp(dest, "document");
  GUri *at = g_uri_parse(document ? uri : webkit_web_page_get_uri(page), G_URI_FLAGS_NONE, NULL);
  char *host = at && g_uri_get_host(at) ? g_ascii_strdown(g_uri_get_host(at), -1) : g_strdup("");
  g_clear_pointer(&at, g_uri_unref);
  GPtrArray *apply = NULL;
  if (!on_site(host, paused)) {
    for (guint i = 0; i < strips->len; i++) {
      Strip *s = strips->pdata[i];
      gboolean typed = s->types && *s->types ? g_strv_contains((const char *const *)s->types, dest) : document || !strcmp(dest, "iframe") || !strcmp(dest, "frame");
      if (!typed || (s->sites && *s->sites && !on_site(host, s->sites)) || on_site(host, s->not_sites) || (s->url && !g_regex_match(s->url, uri, 0, NULL)))
        continue;
      if (!apply)
        apply = g_ptr_array_new();
      g_ptr_array_add(apply, s);
    }
  }
  g_free(host);
  if (!apply)
    return NULL;
  size_t end = strcspn(query, "#");
  char *params = g_strndup(query + 1, end - 1);
  char **pairs = g_strsplit(params, "&", -1);
  GString *kept = g_string_new_len(uri, query - uri);
  gboolean changed = FALSE, first = TRUE;
  for (char **p = pairs; *p; p++) {
    size_t name_length = strcspn(*p, "=");
    gboolean gone = FALSE, spared = FALSE;
    for (guint i = 0; i < apply->len && !spared; i++) {
      Strip *s = apply->pdata[i];
      if (takes(s, *p, name_length))
        *(s->exception ? &spared : &gone) = TRUE;
    }
    if (gone && !spared && **p) {
      changed = TRUE;
      continue;
    }
    g_string_append_c(kept, first ? '?' : '&');
    g_string_append(kept, *p);
    first = FALSE;
  }
  g_string_append(kept, query + end);
  g_strfreev(pairs);
  g_free(params);
  g_ptr_array_unref(apply);
  return g_string_free(kept, !changed);
}
/* The pages this process holds now. */
static guint32 pages;

/* A page's throttling, and whether its first request has been seen. */
typedef struct {
  guint32 ms;
  gboolean offline, known;
} Throttle;

typedef struct {
  int refs;
  GMainLoop *loop;
  GVariant *answer;
  gboolean done;
} Wait;

static void wait_unref(Wait *wait)
{
  if (--wait->refs)
    return;
  if (wait->answer)
    g_variant_unref(wait->answer);
  g_main_loop_unref(wait->loop);
  g_free(wait);
}

static void replied(GObject *page, GAsyncResult *result, gpointer data)
{
  Wait *wait = data;
  WebKitUserMessage *reply = webkit_web_page_send_message_to_view_finish(WEBKIT_WEB_PAGE(page), result, NULL);
  if (reply) {
    GVariant *answer = webkit_user_message_get_parameters(reply);
    if (answer && g_variant_is_of_type(answer, G_VARIANT_TYPE("(bsba(ss))")))
      wait->answer = g_variant_ref(answer);
    g_object_unref(reply);
  }
  wait->done = TRUE;
  g_main_loop_quit(wait->loop);
  wait_unref(wait);
}

static gboolean too_long(gpointer loop)
{
  g_main_loop_quit(loop);
  return G_SOURCE_REMOVE;
}

/* Set when a held request is let go, until the main loop next runs: WebKit sends a page's waiting
 * requests one after another in one go, each only once the one before is let go, so those it
 * sends right after have waited the latency already and go at once, as they would together. */
static gboolean batch;

static gboolean batch_over(gpointer data)
{
  batch = FALSE;
  return G_SOURCE_REMOVE;
}

/* A throttled page's request held for its latency, the page's other work going on meanwhile;
 * whether the page is still there after. */
static gboolean held(WebKitWebPage *page, guint32 ms)
{
  gpointer alive = page;
  g_object_add_weak_pointer(G_OBJECT(page), &alive);
  GMainLoop *loop = g_main_loop_new(NULL, FALSE);
  GSource *timer = g_timeout_source_new(ms);
  g_source_set_callback(timer, too_long, loop, NULL);
  g_source_attach(timer, NULL);
  g_main_loop_run(loop);
  g_source_destroy(timer);
  g_source_unref(timer);
  g_main_loop_unref(loop);
  if (alive)
    g_object_remove_weak_pointer(G_OBJECT(page), &alive);
  return alive != NULL;
}

/* A page's first request: the throttling of the tab going to that address, if any. */
static void first_request(Throttle *t, const char *uri)
{
  t->known = TRUE;
  if (!navigations)
    return;
  size_t length = strcspn(uri, "#");
  GVariantIter each;
  const char *to;
  guint32 ms;
  gboolean offline;
  g_variant_iter_init(&each, navigations);
  while (g_variant_iter_next(&each, "(&sub)", &to, &ms, &offline)) {
    if (strlen(to) == length && !strncmp(to, uri, length)) {
      t->ms = ms;
      t->offline = offline;
      return;
    }
  }
}

static gboolean send_request(WebKitWebPage *page, WebKitURIRequest *request, WebKitURIResponse *redirected, gpointer data)
{
  const char *uri = webkit_uri_request_get_uri(request);
  if (!uri || !(g_str_has_prefix(uri, "http://") || g_str_has_prefix(uri, "https://")))
    return FALSE;
  Throttle *t = g_object_get_data(G_OBJECT(page), "search-throttle");
  if (t && !t->known)
    first_request(t, uri);
  if (t && t->offline)
    return TRUE;
  if (t && t->ms && !batch) {
    if (!held(page, t->ms))
      return TRUE;
    batch = TRUE;
    g_idle_add_full(G_PRIORITY_HIGH, batch_over, NULL, NULL);
  }
  SoupMessageHeaders *headers = webkit_uri_request_get_http_headers(request);
  /* Taken off too when the setting is off: a reload sends the request it first sent, with the
   * header it was given then (and a page can't set a Sec- header itself). */
  if (gpc && headers)
    soup_message_headers_replace(headers, "Sec-GPC", "1");
  else if (headers)
    soup_message_headers_remove(headers, "Sec-GPC");
  char *clean = stripped(page, uri, headers);
  if (clean) {
    webkit_uri_request_set_uri(request, clean);
    g_free(clean);
    uri = webkit_uri_request_get_uri(request);
  }
  if (!watching)
    return FALSE;
  GVariantBuilder list;
  g_variant_builder_init(&list, G_VARIANT_TYPE("a(ss)"));
  if (headers) {
    SoupMessageHeadersIter each;
    const char *name, *value;
    soup_message_headers_iter_init(&each, headers);
    while (soup_message_headers_iter_next(&each, &name, &value))
      g_variant_builder_add(&list, "(ss)", name, value);
  }
  const char *method = webkit_uri_request_get_http_method(request);
  const char *from = redirected ? webkit_uri_response_get_uri(redirected) : NULL;
  GVariant *said = g_variant_new("(ssa(ss)su)", uri, method ? method : "GET", &list, from ? from : "",
                                 redirected ? webkit_uri_response_get_status_code(redirected) : 0);
  Wait *wait = g_new0(Wait, 1);
  wait->refs = 2;
  wait->loop = g_main_loop_new(NULL, FALSE);
  webkit_web_page_send_message_to_view(page, webkit_user_message_new("search-request", said), NULL, replied, wait);
  if (!blocking) {
    wait_unref(wait);
    return FALSE;
  }
  /* The answer comes from another process (the extension's background), so waiting here holds
   * nothing it needs; a listener that never answers lets the request go. */
  GSource *timer = g_timeout_source_new(2000);
  g_source_set_callback(timer, too_long, wait->loop, NULL);
  g_source_attach(timer, NULL);
  if (!wait->done)
    g_main_loop_run(wait->loop);
  g_source_destroy(timer);
  g_source_unref(timer);
  gboolean cancel = FALSE;
  if (wait->answer) {
    const char *redirect;
    gboolean set;
    GVariantIter *given;
    g_variant_get(wait->answer, "(b&sba(ss))", &cancel, &redirect, &set, &given);
    if (!cancel && *redirect)
      webkit_uri_request_set_uri(request, redirect);
    if (!cancel && set && headers) {
      const char *name, *value;
      soup_message_headers_clear(headers);
      while (g_variant_iter_next(given, "(&s&s)", &name, &value))
        soup_message_headers_append(headers, name, value);
    }
    g_variant_iter_free(given);
  }
  wait_unref(wait);
  return cancel;
}

/* Search asks which process the page is in and how many pages that process holds, or tells the
 * page's throttling, (latency, offline), when it changes. */
static gboolean page_message(WebKitWebPage *page, WebKitUserMessage *message, gpointer data)
{
  const char *name = webkit_user_message_get_name(message);
  GVariant *said = webkit_user_message_get_parameters(message);
  Throttle *t = g_object_get_data(G_OBJECT(page), "search-throttle");
  if (!g_strcmp0(name, "search-throttle") && t && said && g_variant_is_of_type(said, G_VARIANT_TYPE("(ub)"))) {
    g_variant_get(said, "(ub)", &t->ms, &t->offline);
    t->known = TRUE;
    webkit_user_message_send_reply(message, webkit_user_message_new("search-throttle", NULL));
    return TRUE;
  }
  if (g_strcmp0(name, "search-pid"))
    return FALSE;
  /* The pid is the sandbox's (bubblewrap's pid namespace); Search finds the process by it and
   * by that namespace, the same inode seen from outside. */
  struct stat ns = { 0 };
  stat("/proc/self/ns/pid", &ns);
  webkit_user_message_send_reply(message, webkit_user_message_new("search-pid", g_variant_new("(utu)", (guint32)getpid(), (guint64)ns.st_ino, pages)));
  return TRUE;
}

static void page_gone(gpointer data, GObject *page)
{
  pages--;
}

static void page_created(WebKitWebProcessExtension *extension, WebKitWebPage *page, gpointer data)
{
  pages++;
  g_object_weak_ref(G_OBJECT(page), page_gone, NULL);
  g_object_set_data_full(G_OBJECT(page), "search-throttle", g_new0(Throttle, 1), g_free);
  g_signal_connect(page, "send-request", G_CALLBACK(send_request), NULL);
  g_signal_connect(page, "user-message-received", G_CALLBACK(page_message), NULL);
}

static void told(GVariant *state)
{
  if (!state || !g_variant_is_of_type(state, G_VARIANT_TYPE("(bbba(sub)a(bbsasasasss)as)")))
    return;
  g_clear_pointer(&navigations, g_variant_unref);
  g_clear_pointer(&paused, g_strfreev);
  GVariant *list;
  g_variant_get(state, "(bbb@a(sub)@a(bbsasasasss)^as)", &watching, &blocking, &gpc, &navigations, &list, &paused);
  strips_told(list);
  g_variant_unref(list);
}

static void message_received(WebKitWebProcessExtension *extension, WebKitUserMessage *message, gpointer data)
{
  if (!g_strcmp0(webkit_user_message_get_name(message), "search-webrequest"))
    told(webkit_user_message_get_parameters(message));
}

G_MODULE_EXPORT void webkit_web_process_extension_initialize_with_user_data(WebKitWebProcessExtension *extension, GVariant *data)
{
  told(data);
  g_signal_connect(extension, "page-created", G_CALLBACK(page_created), NULL);
  g_signal_connect(extension, "user-message-received", G_CALLBACK(message_received), NULL);
}
