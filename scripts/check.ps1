#requires -Version 7.2
<#
.SYNOPSIS
Runs the same Windows checks locally and on the hosted runner.
#>
[CmdletBinding()]
param(
    [string] $Branch,
    [string] $PullRequestTitle,
    [switch] $PolicyOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

function Invoke-CheckedCargo([string[]] $CargoArgs) {
    Write-Host "cargo $CargoArgs"
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo $CargoArgs failed (exit $LASTEXITCODE)" }
}

function Test-RepositoryFiles {
    $files = git -c core.quotepath=false ls-files --cached --others --exclude-standard
    if ($LASTEXITCODE -ne 0) { throw 'Could not enumerate repository files.' }
    $paths = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($path in $files) {
        if ($path -match '(^|/)(target|\.artifacts|\.tools)/|(^|/)\.env(\.local)?$|\.(exe|dll|pdb|dmp|stackdump|evtx|log|etl)$') {
            throw "Keep local artifacts out of Git ($path)"
        }
        [void] $paths.Add($path)
    }
    foreach ($path in $paths) {
        if ($path -notmatch '\.(rs|slint|toml|ps1|md|ya?ml)$') { continue }
        $full = Join-Path $root $path
        $text = [IO.File]::ReadAllText($full, [Text.UTF8Encoding]::new($false, $true))
        if (!$text.EndsWith("`n") -or $text -match '(?m)[\t ]+\r?$') {
            throw "Check final newline and trailing spaces in $path"
        }
        if ($path.EndsWith('.slint')) {
            foreach ($line in $text.Split("`n")) {
                if ($line.Contains("`t") -or ($line.Length - $line.TrimStart(' ').Length) % 4) {
                    throw "Use four-space indentation in $path ($line)"
                }
            }
        }
        if ($path.EndsWith('.ps1')) {
            $errors = $null
            [void] [Management.Automation.Language.Parser]::ParseFile($full, [ref] $null, [ref] $errors)
            if ($errors.Count) { throw "$path contains a syntax error. $($errors[0])" }
        }
        if (!$path.EndsWith('.md')) { continue }
        # Check the repository's inline Markdown links, including image targets.
        foreach ($match in [regex]::Matches($text, '\]\(([^)\s]+)\)')) {
            $link = $match.Groups[1].Value
            if ($link -match '^(https?://|mailto:|#)') { continue }
            $relative = [Uri]::UnescapeDataString(($link -split '[#?]')[0])
            $target = [IO.Path]::GetFullPath($relative, [IO.Path]::GetDirectoryName($full))
            $key = [IO.Path]::GetRelativePath($root, $target).Replace('\','/')
            if (!$paths.Contains($key) -and !($paths.Where({ $_.StartsWith("$key/", [StringComparison]::Ordinal) }, 'First'))) {
                throw "Broken local link in $path ($link)"
            }
        }
    }
}

Push-Location -LiteralPath $root
try {
    $types = 'feat|fix|refactor|perf|test|docs|build|ci|chore'
    if ($Branch -and $Branch -cne 'main' -and $Branch -cnotmatch "^($types)/[a-z0-9]+(-[a-z0-9]+)*$") {
        throw "Invalid branch name ($Branch). See CONTRIBUTING.md."
    }
    if ($PullRequestTitle -and $PullRequestTitle -cnotmatch "^($types)(\([a-z0-9-]+\))?!?: \S.*$") {
        throw 'Use a Conventional Commit title for the pull request.'
    }
    Test-RepositoryFiles
    if (!$PolicyOnly) {
        & "$PSScriptRoot/inspect-mode.ps1" -SelfTest
        Invoke-CheckedCargo @('fmt', '--all', '--', '--check')
        Invoke-CheckedCargo @('clippy', '--locked', '--release', '--workspace', '--all-targets', '--', '-D', 'warnings')
        Invoke-CheckedCargo @('test', '--locked', '--release', '--workspace', '--all-targets')
        Invoke-CheckedCargo @('build', '--locked', '--release', '-p', 'symply')
    }
} finally {
    Pop-Location
}
