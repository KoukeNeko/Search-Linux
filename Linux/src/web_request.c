/* Search's web process extension, for chrome.webRequest (extensions/web_request.rs). WebKitGTK
 * tells only a page's own web process of the requests the page makes, in its send-request
 * signal. Each http(s) request is said to the tab's view while an extension listens; while one
 * may block (webRequestBlocking), the request waits here for the answer, two seconds at most,
 * and is let go, cancelled, sent elsewhere or sent with the headers the extension gave. */
#include <webkit/webkit-web-process-extension.h>

/* Told by Search (search-webrequest): whether anyone listens, whether a listener may block, and
 * whether requests carry Global Privacy Control's Sec-GPC header. */
static gboolean watching, blocking, gpc;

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

static gboolean too_long(gpointer data)
{
  g_main_loop_quit(((Wait *)data)->loop);
  return G_SOURCE_REMOVE;
}

static gboolean send_request(WebKitWebPage *page, WebKitURIRequest *request, WebKitURIResponse *redirected, gpointer data)
{
  const char *uri = webkit_uri_request_get_uri(request);
  if (!uri || !(g_str_has_prefix(uri, "http://") || g_str_has_prefix(uri, "https://")))
    return FALSE;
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
  g_source_set_callback(timer, too_long, wait, NULL);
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

static void page_created(WebKitWebProcessExtension *extension, WebKitWebPage *page, gpointer data)
{
  g_signal_connect(page, "send-request", G_CALLBACK(send_request), NULL);
}

static void told(GVariant *state)
{
  if (state && g_variant_is_of_type(state, G_VARIANT_TYPE("(bbb)")))
    g_variant_get(state, "(bbb)", &watching, &blocking, &gpc);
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
