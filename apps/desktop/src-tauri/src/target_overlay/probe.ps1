$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName Accessibility
Add-Type -ReferencedAssemblies Accessibility -TypeDefinition @'
__ADAPTER__
'@

# The parent supplies only validated HWNDs. EOF also stops us if it quits.
while ($null -ne ($line = [Console]::ReadLine())) {
    try {
        $result = [__CLIENT__]::Locate([IntPtr][long]$line)
        [Console]::WriteLine([string]$result)
    } catch {
        [Console]::WriteLine('')
    }
}
