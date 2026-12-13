# Run from the trusted, versioned Traction release.
param(
    [Parameter(Mandatory = $true)]
    [string] $Tag
)

$ErrorActionPreference = 'Stop'
if ($Tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$') {
    throw 'Expected a release tag such as v0.1.0.'
}
$architecture = $env:PROCESSOR_ARCHITECTURE
if ($env:PROCESSOR_ARCHITEW6432) { $architecture = $env:PROCESSOR_ARCHITEW6432 }
if ($env:OS -ne 'Windows_NT' -or $architecture -ne 'AMD64') {
    throw 'This installer requires Windows x64.'
}

$base = $env:TRACTION_RELEASE_BASE_URL
if (-not $base) { $base = 'https://github.com/rubixnet/bounty/releases/download' }
$origin = [Uri] $base
if (-not $origin.IsAbsoluteUri -or $origin.UserInfo -or $origin.Query -or $origin.Fragment) {
    throw 'Invalid release URL.'
}
$localMirror = $origin.Scheme -eq 'http' -and $origin.Host -eq '127.0.0.1'
if ($origin.Scheme -ne 'https' -and -not $localMirror) {
    throw 'The release URL must use HTTPS or a loopback test mirror.'
}

function Save-ReleaseAsset([string] $Name) {
    $uri = [Uri] ($base.TrimEnd('/') + '/' + [Uri]::EscapeDataString($Tag) + '/' + $Name)
    for ($redirect = 0; $redirect -le 5; $redirect++) {
        $sameMirror = $localMirror -and $uri.Scheme -eq 'http' -and $uri.Authority -eq $origin.Authority
        if (($uri.Scheme -ne 'https' -and -not $sameMirror) -or $uri.UserInfo) {
            throw 'Refused an insecure release download redirect.'
        }
        $response = $client.GetAsync($uri).GetAwaiter().GetResult()
        try {
            if ([int] $response.StatusCode -in 301, 302, 303, 307, 308) {
                if (-not $response.Headers.Location) { throw 'Missing release redirect location.' }
                $uri = [Uri]::new($uri, $response.Headers.Location)
                continue
            }
            [void] $response.EnsureSuccessStatusCode()
            $output = [IO.File]::Create((Join-Path $stage $Name))
            try { [void] $response.Content.CopyToAsync($output).GetAwaiter().GetResult() }
            finally { $output.Dispose() }
            return
        } finally { $response.Dispose() }
    }
    throw 'Too many redirects for the release download.'
}

Add-Type -AssemblyName System.Net.Http
Add-Type -AssemblyName System.IO.Compression.FileSystem
$handler = [Net.Http.HttpClientHandler]::new()
$handler.AllowAutoRedirect = $false
if ($localMirror) { $handler.UseProxy = $false }
$client = [Net.Http.HttpClient]::new($handler)
$client.Timeout = [TimeSpan]::FromSeconds(120)
$stage = Join-Path ([IO.Path]::GetTempPath()) ('traction-' + [Guid]::NewGuid().ToString('N'))
$tls = [Net.ServicePointManager]::SecurityProtocol
try {
    [Net.ServicePointManager]::SecurityProtocol = $tls -bor [Net.SecurityProtocolType]::Tls12
    [void] [IO.Directory]::CreateDirectory($stage)
    $archive = "traction-$Tag-x86_64-pc-windows-msvc.zip"
    Save-ReleaseAsset 'SHA256SUMS'
    $name = [regex]::Escape($archive)
    $lines = @(Get-Content -LiteralPath (Join-Path $stage 'SHA256SUMS') -ErrorAction Stop |
        Where-Object { $_ -cmatch "\s${name}$" })
    if ($lines.Count -ne 1) { throw "Expected one SHA-256 entry for $archive." }
    $entry = [regex]::Match($lines[0], "^([A-Fa-f0-9]{64})  ${name}$")
    if (-not $entry.Success) {
        throw "Expected one SHA-256 entry for $archive."
    }
    $expected = $entry.Groups[1].Value
    Save-ReleaseAsset $archive
    $zip = Join-Path $stage $archive
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) {
        throw 'Archive checksum did not match.'
    }

    $unpacked = Join-Path $stage 'unpacked'
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $unpacked)
    $cli = Join-Path $unpacked 'traction.exe'
    $packagedVersion = & $cli --version
    if ($LASTEXITCODE -ne 0 -or $packagedVersion -cne ('traction ' + $Tag.Substring(1))) {
        throw 'Packaged version does not match the release tag.'
    }
    & $cli install windows-release
    if ($LASTEXITCODE -ne 0) { throw "Traction installer exited with code $LASTEXITCODE." }
} finally {
    [Net.ServicePointManager]::SecurityProtocol = $tls
    $client.Dispose()
    if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage, $true) }
}
