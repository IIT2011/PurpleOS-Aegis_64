param(
    [Parameter(Mandatory = $true)] [string] $FirmwareCode,
    [Parameter(Mandatory = $true)] [string] $FirmwareVars,
    [string] $Disk = 'build/aegis64-uefi.img',
    [switch] $Headless,
    [switch] $WritableDisk
)

& "$PSScriptRoot/run-uefi.ps1" @PSBoundParameters
exit $LASTEXITCODE
