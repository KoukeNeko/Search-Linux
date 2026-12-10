/* Search's web process extension, for chrome.webRequest (extensions/web_request.rs). WebKitGTK
 * tells only a page's own web process of the requests the page makes, in its send-request
 * signal. Each http(s) request is said to the tab's view while an extension listens; while one
 * may block (webRequestBlocking), the request waits here for the answer, two seconds at most,
 * and is let go, cancelled, sent elsewhere or sent with the headers the extension gave.
 * It also says which process a page is in (search-pid, for a tab's memory), and holds or fails the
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
  if (!state || !g_variant_is_of_type(state, G_VARIANT_TYPE("(bbba(sub))")))
    return;
  g_clear_pointer(&navigations, g_variant_unref);
  g_variant_get(state, "(bbb@a(sub))", &watching, &blocking, &gpc, &navigations);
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
