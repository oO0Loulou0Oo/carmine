/* Lists the signed-in account's Store items (default), signs in ("signin"), or asks for its Xbox profile ("profile"), through wine-uwp's winexboxauth. */
typedef void *HMODULE;
__declspec(dllimport) HMODULE __stdcall LoadLibraryA( const char * );
__declspec(dllimport) void *__stdcall GetProcAddress( HMODULE, const char * );
__declspec(dllimport) char *__stdcall GetCommandLineA( void );
__declspec(dllimport) void __stdcall ExitProcess( unsigned );

static int ends_with( const char *s, const char *word )
{
    const char *end = s, *w = word;
    while (*end) end++;
    while (end > s && (end[-1] == ' ' || end[-1] == '"')) end--;
    while (*w) w++;
    while (w > word)
        if (end == s || *--end != *--w) return 0;
    return 1;
}

void start( void )
{
    HMODULE auth = LoadLibraryA( "winexboxauth.dll" );
    if (!auth) ExitProcess( 9 );
    if (ends_with( GetCommandLineA(), "signin" ))
    {
        int (__stdcall *sign_in)( void ) = GetProcAddress( auth, "XboxAuthSignIn" );
        ExitProcess( sign_in && sign_in() >= 0 ? 0 : 1 );
    }
    else
    {
        int (__stdcall *query)( const char *, const char * ) = GetProcAddress( auth, "XboxAuthSelfTest" );
        if (!query) ExitProcess( 9 );
        if (ends_with( GetCommandLineA(), "profile" ))
            ExitProcess( query( "get", "https://profile.xboxlive.com/users/me/profile/settings?settings=Gamertag,GameDisplayPicRaw" ) );
        ExitProcess( query( "addons", "" ) );
    }
}
