$ErrorActionPreference = 'Stop'
$file = $env:CCA_PORTAL_LOCATOR
$dir = [IO.Path]::GetDirectoryName($file)
$base = [IO.Path]::GetDirectoryName($dir)
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$trusted = @($user, 'S-1-5-18', 'S-1-5-32-544')

function Test-PrivatePath([string]$path, [bool]$directory) {
    $attrs = [IO.File]::GetAttributes($path)
    if (($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0) { return $false }
    if ((($attrs -band [IO.FileAttributes]::Directory) -ne 0) -ne $directory) { return $false }
    $acl = if ($directory) { [IO.Directory]::GetAccessControl($path) } else { [IO.File]::GetAccessControl($path) }
    $sd = [Security.AccessControl.RawSecurityDescriptor]::new($acl.GetSecurityDescriptorBinaryForm(), 0)
    if ($sd.Owner.Value -ne $user -or $null -eq $sd.DiscretionaryAcl) { return $false }
    foreach ($ace in $sd.DiscretionaryAcl) {
        if ($ace.AceType -eq [Security.AccessControl.AceType]::AccessDenied) { continue }
        if ($ace.AceType -ne [Security.AccessControl.AceType]::AccessAllowed -or $trusted -notcontains $ace.SecurityIdentifier.Value) {
            return $false
        }
    }
    return $true
}
while ($null -ne ($request = [Console]::ReadLine())) {
    try {
        $ok = $request -ceq 'CHECK' -and (Test-PrivatePath $base $true) -and
              (Test-PrivatePath $dir $true) -and (Test-PrivatePath $file $false)
    } catch { $ok = $false }
    [Console]::Out.Write(([int]$ok).ToString() + [char]10)
    [Console]::Out.Flush()
}
