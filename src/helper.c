/* Lists the signed-in account's Store items (default), or signs in ("signin"), through wine-uwp's winexboxauth. */
typedef void *HMODULE;
__declspec(dllimport) HMODULE __stdcall LoadLibraryA( const char * );
__declspec(dllimport) void *__stdcall GetProcAddress( HMODULE, const char * );
__declspec(dllimport) char *__stdcall GetCommandLineA( void );
__declspec(dllimport) void __stdcall ExitProcess( unsigned );

static int ends_with_signin( const char *s )
{
    static const char word[] = "signin";
    int n = 0, i;
    while (s[n]) n++;
    while (n && (s[n - 1] == ' ' || s[n - 1] == '"')) n--;
    if (n < 6) return 0;
    for (i = 0; i < 6; i++) if (s[n - 6 + i] != word[i]) return 0;
    return 1;
}

void start( void )
{
    HMODULE auth = LoadLibraryA( "winexboxauth.dll" );
    if (!auth) ExitProcess( 9 );
    if (ends_with_signin( GetCommandLineA() ))
    {
        int (__stdcall *sign_in)( void ) = GetProcAddress( auth, "XboxAuthSignIn" );
        ExitProcess( sign_in && sign_in() >= 0 ? 0 : 1 );
    }
    else
    {
        int (__stdcall *query)( const char *, const char * ) = GetProcAddress( auth, "XboxAuthSelfTest" );
        ExitProcess( query ? query( "addons", "" ) : 9 );
    }
}
