/* Lists the signed-in account's Store items (default), signs in ("signin"), signs out ("signout"), or asks for its Xbox profile ("profile"), through wine-uwp's winexboxauth. */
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

__declspec(dllimport) void *__stdcall CreateFileW( const unsigned short *, unsigned, unsigned, void *, unsigned, unsigned, void * );
__declspec(dllimport) int __stdcall ReadFile( void *, void *, unsigned, unsigned *, void * );
__declspec(dllimport) int __stdcall WriteFile( void *, const void *, unsigned, unsigned *, void * );
__declspec(dllimport) int __stdcall CloseHandle( void * );
__declspec(dllimport) unsigned __stdcall GetEnvironmentVariableW( const unsigned short *, unsigned short *, unsigned );
__declspec(dllimport) int __stdcall MoveFileExW( const unsigned short *, const unsigned short *, unsigned );

struct blob { unsigned size; char *data; };

/* winexboxauth's sign-out keeps the sign-ins some games made for themselves (refresh_token_<client>=...). They are the
 * old account's too: take their lines out of the store, whose device keys stay. */
static int forget_games( void )
{
    static unsigned short path[1024], part[1032];
    static char data[1 << 20];
    int (__stdcall *unprotect)( struct blob *, void *, void *, void *, void *, unsigned, struct blob * );
    int (__stdcall *protect)( struct blob *, const unsigned short *, void *, void *, void *, unsigned, struct blob * );
    HMODULE crypt = LoadLibraryA( "crypt32.dll" );
    struct blob in = { 0, data }, out = { 0, 0 };
    unsigned n = GetEnvironmentVariableW( L"WINE_UWP_XBOXAUTH_STORE", path, 1024 ), i, to = 0, done = 0;
    void *file;
    int ok;

    if (!crypt || !n || n >= 1024) return 0;
    unprotect = GetProcAddress( crypt, "CryptUnprotectData" );
    protect = GetProcAddress( crypt, "CryptProtectData" );
    file = CreateFileW( path, 0x80000000 /* read */, 7, 0, 3 /* existing */, 0, 0 );
    if (file == (void *)-1) return 1; /* nothing left */
    ok = ReadFile( file, data, sizeof(data), &in.size, 0 );
    CloseHandle( file );
    if (!ok || in.size == sizeof(data) || !unprotect || !protect || !unprotect( &in, 0, 0, 0, 0, 0, &out )) return 0;
    for (i = 0; i < out.size;)
    {
        static const char name[] = "refresh_token_";
        unsigned end = i, same = 0;
        while (end < out.size && out.data[end] != '\n') end++;
        if (end < out.size) end++;
        while (name[same] && i + same < end && out.data[i + same] == name[same]) same++;
        if (name[same]) while (i < end) ((volatile char *)out.data)[to++] = out.data[i++];
        i = end;
    }
    if (to == out.size) return 1;
    in.data = out.data;
    in.size = to;
    if (!protect( &in, L"wine-uwp Xbox sign-in", 0, 0, 0, 0, &out )) return 0;
    for (i = 0; path[i]; i++) ((volatile unsigned short *)part)[i] = path[i];
    part[i] = '.'; part[i + 1] = 't'; part[i + 2] = 'm'; part[i + 3] = 'p'; part[i + 4] = 0;
    file = CreateFileW( part, 0x40000000 /* write */, 0, 0, 2 /* new */, 0x80, 0 );
    if (file == (void *)-1) return 0;
    ok = WriteFile( file, out.data, out.size, &done, 0 ) && done == out.size;
    CloseHandle( file );
    return ok && MoveFileExW( part, path, 1 /* replace */ );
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
    else if (ends_with( GetCommandLineA(), "signout" ))
    {
        void (__stdcall *sign_out)( void ) = GetProcAddress( auth, "XboxAuthSignOut" );
        if (!sign_out) ExitProcess( 9 );
        sign_out();
        ExitProcess( forget_games() ? 0 : 1 );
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
