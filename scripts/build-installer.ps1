param(
    [string] $Iscc = 'ISCC.exe'
)

$ErrorActionPreference = 'Stop'
$compiler = Get-Command $Iscc -CommandType Application -ErrorAction SilentlyContinue |
    Select-Object -First 1
if (!$compiler) {
    throw 'Inno Setup 6.6 or later is required. Pass the path to ISCC.exe with -Iscc.'
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    $metadataJson = cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $metadata = $metadataJson | ConvertFrom-Json
    $package = $metadata.packages | Where-Object { $_.name -eq 'ferroline' }

    $artifacts = cargo build --locked --release --bin ferroline --message-format=json-render-diagnostics
    if ($LASTEXITCODE -ne 0) { throw 'Ferroline release build failed.' }
    $build = $artifacts | ForEach-Object { ConvertFrom-Json -InputObject $_ } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.package_id -eq $package.id -and $_.executable }
    $appExe = $build.executable

    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($appExe))
    try {
        # The PE header offset is stored at 0x3c. The machine field follows the PE signature.
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Build Ferroline with the x86_64-pc-windows-msvc Rust toolchain.'
        }
    } finally {
        $reader.Dispose()
    }

    $outputDir = Join-Path $metadata.target_directory 'installer'
    New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
    & $compiler.Source "/DAppVersion=$($package.version)" "/DAppExe=$appExe" "/O$outputDir" (Join-Path $PSScriptRoot 'ferroline.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Inno Setup compilation failed.' }
} finally {
    Pop-Location
}
