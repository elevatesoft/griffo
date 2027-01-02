$ErrorActionPreference = 'Stop'
$exe = (Get-Item -LiteralPath (Join-Path $PSScriptRoot 'Griffo.exe')).FullName
$command = '"{0}" "%1"' -f $exe
$classes = 'HKCU:\Software\Classes'
$application = Join-Path $classes 'Applications\Griffo.exe'
$progId = 'Griffo.Document'
$program = Join-Path $classes $progId

function Ensure-Key($path) {
    if (-not (Test-Path -LiteralPath $path)) {
        $null = New-Item -Path $path -Force
    }
}

foreach ($key in @($application, $program)) {
    $open = Join-Path $key 'shell\open\command'
    Ensure-Key $open
    Set-Item -LiteralPath $open -Value $command
}
Set-Item -LiteralPath $program -Value 'Griffo document'
$types = Join-Path $application 'SupportedTypes'
Ensure-Key $types
foreach ($extension in '.pdf', '.docx', '.rtf', '.txt', '.md', '.markdown', '.html', '.htm', '.xhtml', '.epub', '.odt') {
    $openWith = Join-Path $classes "$extension\OpenWithProgids"
    Ensure-Key $openWith
    $null = New-ItemProperty -LiteralPath $openWith -Name $progId -PropertyType String -Value '' -Force
    $null = New-ItemProperty -LiteralPath $types -Name $extension -PropertyType String -Value '' -Force
}
Write-Output 'Griffo is available under Open with. Existing default apps were not changed.'
