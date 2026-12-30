$ErrorActionPreference = 'SilentlyContinue'
$clsid = '{B5C3E2D1-7A4F-4E6B-9D2C-1F8A3B6C9D0E}'
$profileGuid = '{C4D5E6F7-8A9B-4C1D-A2E3-F4B5C6D7E8F9}'
$entry = "0x0804:$clsid$profileGuid"
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ZimInstallerInputRemove {
    [DllImport("input.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern bool InstallLayoutOrTip(string psz, uint flags);
}
'@
[void][ZimInstallerInputRemove]::InstallLayoutOrTip($entry, 1)
exit 0
