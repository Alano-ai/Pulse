param([Parameter(Mandatory=$true)][string] $Destination)
$ErrorActionPreference = 'Stop'
foreach ($asset in 'index.html','app.js','ui.css','mark.svg') {
    $inputFile = [IO.File]::OpenRead((Join-Path $PSScriptRoot "web\$asset"))
    $outputFile = [IO.File]::Create((Join-Path $Destination "$asset.br"))
    $compressor = [IO.Compression.BrotliStream]::new($outputFile, [IO.Compression.CompressionLevel]::SmallestSize)
    try { $inputFile.CopyTo($compressor) }
    finally { $compressor.Dispose(); $inputFile.Dispose(); $outputFile.Dispose() }
}
