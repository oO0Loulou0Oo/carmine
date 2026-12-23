/* Shows Microsoft's own cart, with a game in it, in a window: signing in, prices and payment are all Microsoft's.
 * Carmine reads nothing from it. Usage: shop URL TITLE DATADIR
 * A separate program, so that Carmine still starts where WebKitGTK is not installed. */
#include <webkit2/webkit2.h>

static GtkWidget *open_window( WebKitWebView *view, const char *title );

/* the site on show is always readable, as in a browser */
static void show_site( WebKitWebView *view, GParamSpec *spec, GtkHeaderBar *bar )
{
    const char *uri = webkit_web_view_get_uri( view );
    GUri *parsed = uri ? g_uri_parse( uri, G_URI_FLAGS_NONE, NULL ) : NULL;
    const char *host = parsed ? g_uri_get_host( parsed ) : NULL;
    char *text = host && *host ? g_strdup_printf( "%s://%s", g_uri_get_scheme( parsed ), host ) : g_strdup( "Chargement…" );

    gtk_header_bar_set_subtitle( bar, text );
    g_free( text );
    if (parsed) g_uri_unref( parsed );
}

/* https only, so that nothing typed here can leave in the clear */
static gboolean decide( WebKitWebView *view, WebKitPolicyDecision *decision, WebKitPolicyDecisionType type, gpointer data )
{
    WebKitNavigationAction *action;
    const char *uri;

    if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) return FALSE;
    action = webkit_navigation_policy_decision_get_navigation_action( WEBKIT_NAVIGATION_POLICY_DECISION( decision ) );
    uri = webkit_uri_request_get_uri( webkit_navigation_action_get_request( action ) );
    if (g_str_has_prefix( uri, "https://" ) || g_str_has_prefix( uri, "about:" ) || g_str_has_prefix( uri, "blob:" )
        || g_str_has_prefix( uri, "data:" )) return FALSE;
    webkit_policy_decision_ignore( decision );
    return TRUE;
}

/* sign-in, PayPal or a bank may open their own window */
static GtkWidget *popup( WebKitWebView *view, WebKitNavigationAction *action, gpointer title )
{
    GtkWidget *child = webkit_web_view_new_with_related_view( view );
    GtkWidget *window = open_window( WEBKIT_WEB_VIEW( child ), title );
    g_signal_connect_swapped( child, "close", G_CALLBACK( gtk_widget_destroy ), window );
    return child;
}

static void go_back( GtkButton *button, WebKitWebView *view ) { webkit_web_view_go_back( view ); }

static void closed( GtkWidget *window, int *count ) { if (!--*count) gtk_main_quit(); }

static GtkWidget *open_window( WebKitWebView *view, const char *title )
{
    static int count;
    GtkWidget *window = gtk_window_new( GTK_WINDOW_TOPLEVEL ), *bar = gtk_header_bar_new();
    GtkWidget *back = gtk_button_new_from_icon_name( "go-previous-symbolic", GTK_ICON_SIZE_BUTTON );

    count++;
    gtk_header_bar_set_title( GTK_HEADER_BAR( bar ), title );
    gtk_header_bar_set_show_close_button( GTK_HEADER_BAR( bar ), TRUE );
    gtk_widget_set_tooltip_text( back, "Page précédente" );
    gtk_header_bar_pack_start( GTK_HEADER_BAR( bar ), back );
    gtk_window_set_titlebar( GTK_WINDOW( window ), bar );
    gtk_window_set_title( GTK_WINDOW( window ), title );
    gtk_window_set_default_size( GTK_WINDOW( window ), 1100, 820 );
    gtk_container_add( GTK_CONTAINER( window ), GTK_WIDGET( view ) );
    g_signal_connect( back, "clicked", G_CALLBACK( go_back ), view );
    g_signal_connect( view, "notify::uri", G_CALLBACK( show_site ), bar );
    g_signal_connect( view, "decide-policy", G_CALLBACK( decide ), NULL );
    g_signal_connect( view, "create", G_CALLBACK( popup ), (gpointer)title );
    g_signal_connect( window, "destroy", G_CALLBACK( closed ), &count );
    show_site( view, NULL, GTK_HEADER_BAR( bar ) );
    gtk_widget_show_all( window );
    return window;
}

int main( int argc, char **argv )
{
    WebKitWebsiteDataManager *data;
    WebKitWebContext *context;
    GtkWidget *view;
    char *cookies, *bwrap, *proxy;

    if (argc != 4 || !g_str_has_prefix( argv[1], "https://www.microsoft.com/" )) return 2;
    /* WebKit's faster renderer shows a blank page with NVIDIA's driver */
    g_setenv( "WEBKIT_DISABLE_DMABUF_RENDERER", "1", FALSE );
    g_set_prgname( "carmine" ); /* the same taskbar icon */
    if (!gtk_init_check( &argc, &argv )) return 3;
    g_object_set( gtk_settings_get_default(), "gtk-application-prefer-dark-theme", TRUE, NULL );
    gtk_window_set_default_icon_name( "carmine" );

    /* the sign-in is kept for next time, readable by this user only */
    g_mkdir_with_parents( argv[3], 0700 );
    data = webkit_website_data_manager_new( "base-data-directory", argv[3], "base-cache-directory", argv[3], NULL );
    context = webkit_web_context_new_with_website_data_manager( data );
    bwrap = g_find_program_in_path( "bwrap" );
    proxy = g_find_program_in_path( "xdg-dbus-proxy" );
    if (bwrap && proxy) webkit_web_context_set_sandbox_enabled( context, TRUE );
    g_free( bwrap );
    g_free( proxy );
    cookies = g_build_filename( argv[3], "cookies.sqlite", NULL );
    webkit_cookie_manager_set_persistent_storage( webkit_web_context_get_cookie_manager( context ), cookies,
                                                  WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE );
    g_free( cookies );
    view = webkit_web_view_new_with_context( context );
    open_window( WEBKIT_WEB_VIEW( view ), argv[2] );
    webkit_web_view_load_uri( WEBKIT_WEB_VIEW( view ), argv[1] );
    gtk_main();
    return 0;
}
