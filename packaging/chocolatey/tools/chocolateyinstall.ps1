$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/TargetZero1/paperbat/releases/download/v1.1.4/Paperbat_1.1.4_x64-setup.exe'
  checksum64     = '578a1676c2f00442767ed8b6850cc9352ab4d2767d7c63852ad729a03f668677'
  checksumType64 = 'sha256'
  silentArgs     = '/S'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
