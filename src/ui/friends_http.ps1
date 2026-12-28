# Runs only on a user's request. Input comes from stdin, never the command line.
# Output is a small data protocol on a private pipe; do not log either stream.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Read-OfficialResource([Uri]$Uri, [string]$Key, [int]$Cap) {
    $request = [Net.HttpWebRequest]::Create($Uri)
    $request.AllowAutoRedirect = $false
    $request.Timeout = 6500
    $request.ReadWriteTimeout = 6500
    $request.UserAgent = 'RustSteam/0.1'
    if ($Key) {
        if ($Uri.Scheme -ne 'https' -or $Uri.Host -ne 'api.steampowered.com') { throw 'target' }
        $request.Headers['x-webapi-key'] = $Key
    }
    $resp = $null
    $stream = $null
    $mem = $null
    try {
        $resp = $request.GetResponse()
        if ([int]$resp.StatusCode -ne 200) {throw 'http'}
        if ($resp.ContentLength -gt $Cap) {throw 'size'}
        $stream = $resp.GetResponseStream()
        $mem = New-Object IO.MemoryStream
        $buf = New-Object byte[] 8192
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while (($n = $stream.Read($buf, 0, $buf.Length)) -gt 0) {
            if ($mem.Length + $n -gt $Cap -or $timer.ElapsedMilliseconds -gt 10000) { throw 'size/time' }
            $mem.Write($buf, 0, $n)
        }
        return ,$mem.ToArray()
    } finally {
        if ($stream) {$stream.Dispose()}
        if ($resp) {$resp.Dispose()}
        if ($mem) {$mem.Dispose()}
    }
}

function Convert-FriendList([byte[]]$bytes) {
    $doc = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json -ErrorAction Stop
    if ($null -eq $doc.friendslist -or -not ($doc.friendslist.friends -is [Array])) {throw 'format'}
    $seen = @{}
    foreach ($entry in $doc.friendslist.friends) {
        $n = [string]$entry.steamid
        if ($entry.relationship -ne 'friend' -or $n -cnotmatch '^[0-9]{17}$' -or $seen.ContainsKey($n)) { continue }
        if ($seen.Count -ge 10000) {throw 'size'}
        $seen[$n] = $true
        [Console]::WriteLine($n)
    }
}

function Test-AvatarUri([string]$link) {
    $uri = $null
    if (-not [Uri]::TryCreate($link, [UriKind]::Absolute, [ref]$uri)) {return $false}
    return $uri.Scheme -eq 'https' -and $uri.IsDefaultPort -and -not $uri.UserInfo -and
        $uri.DnsSafeHost -in @('avatars.steamstatic.com','avatars.fastly.steamstatic.com','avatars.akamai.steamstatic.com','avatars.cloudflare.steamstatic.com') -and
        $uri.AbsolutePath -cmatch '^/[0-9a-fA-F]{40,64}(?:_medium)?\.jpg$' -and -not $uri.Query -and -not $uri.Fragment
}

function Write-Profile([byte[]]$bytes, [string]$id) {
    $settings = New-Object Xml.XmlReaderSettings
    $settings.DtdProcessing = [Xml.DtdProcessing]::Prohibit
    $settings.XmlResolver = $null
    $settings.MaxCharactersInDocument = 262144
    $mem = [IO.MemoryStream]::new($bytes, $false)
    $reader = [Xml.XmlReader]::Create($mem, $settings)
    try {
        $doc = [Xml.XmlDocument]::new()
        $doc.XmlResolver = $null
        $doc.Load($reader)
    } finally { $reader.Dispose(); $mem.Dispose() }
    if (-not $doc.profile -or [string]$doc.profile.steamID64 -ne $id) {throw 'profile'}
    if ([string]$doc.profile.privacyState -ne 'public') {return 'PRIVATE'}
    $n = $doc.SelectSingleNode('/profile/steamID')
    if (-not $n) {throw 'name'}
    $name = $n.InnerText -replace '[\p{C}]',''
    if ($name.Length -gt 128) {$name = $name.Substring(0,128)}
    $status = [string]$doc.profile.onlineState
    if ($status -notin @('online','offline','in-game','busy','away','snooze','looking to play','looking to trade')) {$status='unknown'}
    $avatar = ''
    $a = $doc.SelectSingleNode('/profile/avatarIcon')
    if ($a -and (Test-AvatarUri $a.InnerText)) {
        try {$avatar = [BitConverter]::ToString((Read-OfficialResource $a.InnerText '' 65536)).Replace('-','')} catch {}
    }
    $hex = [BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($name)).Replace('-','')
    return "P|$hex|$status|$avatar"
}

function Invoke-FriendsTask {
    $action = [Console]::ReadLine()
    $id = [Console]::ReadLine()
    if ($id -cnotmatch '^[0-9]{17}$') {exit 14}
    try {
        if ($action -eq 'LIST') {
            $key = [Console]::ReadLine()
            if ($key -cnotmatch '^[0-9a-fA-F]{32}$') {exit 14}
            $uri = 'https://api.steampowered.com/ISteamUser/GetFriendList/v1/?relationship=friend&format=json&steamid=' + $id
            Convert-FriendList (Read-OfficialResource $uri $key 2097152)
            return
        }
        if ($action -eq 'PROFILE') {
            $uri = 'https://steamcommunity.com/profiles/' + $id + '/?xml=1'
            [Console]::WriteLine((Write-Profile (Read-OfficialResource $uri '' 262144) $id))
            return
        }
        exit 14
    } catch {
        $e = $_.Exception
        while ($e -ne $null) {
            if ($e -is [Net.WebException] -and $null -ne $e.Response) {
                $status = [int]$e.Response.StatusCode
                $e.Response.Dispose()
                switch ($status) {401 {exit 11} 403 {exit 12} 429 {exit 13}}
            }
            $e = $e.InnerException
        }
        exit 15
    }
}
