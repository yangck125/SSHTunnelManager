$ErrorActionPreference = 'Stop'
$target = $env:SSH_TUNNEL_MANAGER_SHORTCUT_TARGET
$programs = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs, [Environment+SpecialFolderOption]::Create)
$linkPath = Join-Path $programs 'SSH Tunnel Manager.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($linkPath)
if ($shortcut.TargetPath -ne $target) {
    $shortcut.TargetPath = $target
    $shortcut.WorkingDirectory = [IO.Path]::GetDirectoryName($target)
    $shortcut.IconLocation = "$target,0"
    $shortcut.Description = 'SSH Tunnel Manager'
    $shortcut.Save()
}
