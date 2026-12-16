#requires -Version 7
<#
.SYNOPSIS
  Builds the Bukkit bridge (bridge/target/composter-bridge.jar + bridge/target/libs/) and the test plugin
  (bridge/test-plugin/target/composter-test-plugin.jar) with the repository-local JDK and Maven.

.DESCRIPTION
  Needs .tools/jdk-25 (a JDK 25). Apache Maven is downloaded to .tools/maven on first use and its
  SHA-512 is verified against the checksum published by Apache. Nothing is installed system-wide;
  Maven's artifact cache lives in the user's ~/.m2. Set COMPOSTER_TOOLS_DIR to use another .tools
  directory (for example the main checkout's from a git worktree).
#>
[CmdletBinding()]
param(
    [switch]$SkipTestPlugin,
    [switch]$SkipTests,
    [switch]$Clean
)
$ErrorActionPreference = 'Stop'

$bridge = $PSScriptRoot
$root = Split-Path $bridge -Parent
$tools = if ($env:COMPOSTER_TOOLS_DIR) { $env:COMPOSTER_TOOLS_DIR } else { Join-Path $root '.tools' }
$jdk = Join-Path $tools 'jdk-25'
$mavenVersion = '3.9.16'
$mavenHome = Join-Path $tools 'maven'

$javac = Join-Path $jdk 'bin/javac.exe'
if (-not (Test-Path $javac)) { throw "JDK 25 not found at $jdk (expected bin/javac.exe)" }

if (-not (Test-Path (Join-Path $mavenHome 'bin/mvn.cmd'))) {
    $base = "https://archive.apache.org/dist/maven/maven-3/$mavenVersion/binaries"
    $zipName = "apache-maven-$mavenVersion-bin.zip"
    $work = Join-Path $tools 'dl'
    New-Item -ItemType Directory -Force $work | Out-Null
    $zip = Join-Path $work $zipName
    Write-Host "Downloading Maven $mavenVersion ..."
    Invoke-WebRequest "$base/$zipName" -OutFile $zip
    $expected = ((Invoke-WebRequest "$base/$zipName.sha512").Content.Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash $zip -Algorithm SHA512).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { Remove-Item $zip; throw "Maven checksum mismatch (expected $expected, got $actual)" }
    $unpack = Join-Path $work "maven-$mavenVersion"
    if (Test-Path $unpack) { Remove-Item -Recurse -Force $unpack }
    Expand-Archive $zip -DestinationPath $unpack
    Move-Item (Join-Path $unpack "apache-maven-$mavenVersion") $mavenHome
}

$env:JAVA_HOME = $jdk
# English compiler messages and UTF-8 regardless of the machine locale.
$env:JAVA_TOOL_OPTIONS = '-Duser.language=en -Duser.country=US -Dfile.encoding=UTF-8 -Dstdout.encoding=UTF-8 -Dstderr.encoding=UTF-8'
$mvn = Join-Path $mavenHome 'bin/mvn.cmd'
[string[]]$goals = if ($Clean) { @('clean', 'package') } else { @('package') }
if ($SkipTests) { $goals += '-DskipTests' }

function Invoke-Maven([string]$pom) {
    & $mvn -B -q -f $pom @goals
    if ($LASTEXITCODE -ne 0) { throw "Maven failed for $pom" }
}

Invoke-Maven (Join-Path $bridge 'pom.xml')
Write-Host "Built $(Join-Path $bridge 'target/composter-bridge.jar') and $(Join-Path $bridge 'target/libs')"
if (-not $SkipTestPlugin) {
    Invoke-Maven (Join-Path $bridge 'test-plugin/pom.xml')
    Write-Host "Built $(Join-Path $bridge 'test-plugin/target/composter-test-plugin.jar')"
}
