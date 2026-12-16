<#
.SYNOPSIS
TodoVice 67: builds FSR 4 for every GPU (AMD's INT8 / DOT4 model, the one the
Demon's Souls port runs) as AMD's own D3D12 upscaler library, and puts it in
-Out beside AMD's signed loader and frame generation of the same SDK.

The source is AMD's FidelityFX SDK with FSR 4 (MIT), as published at
WinLinux1028/FidelityFX-SDK_WithFSR4, pinned to one commit. Two changes:
  - the FSR 4 provider is offered on any device with Shader Model 6.6 and
    native 16-bit shader operations (AMD's check only takes the RDNA 4 cards);
  - RDNA 4 keeps AMD's FP8 (WMMA) model; every other card runs the INT8 model.
The INT8 shaders are compiled here with AMD's FidelityFX_SC (in the SDK), the
same way AMD's project compiles the FP8 ones, then the upscaler project is
built with FSR4_ENABLE_DOT4=1.

Needs Git and Visual Studio 2022 (or its Build Tools) with C++. Skips the
whole build when -Out already holds this exact version.
#>
param(
    [Parameter(Mandatory)][string]$Work,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
# git escribe su progreso en stderr: con la salida redirigida, PowerShell 5.1 lo tomaria por error.
function Invoke-Git { $old = $ErrorActionPreference; $ErrorActionPreference = 'Continue'; & git @args 2>&1 | ForEach-Object { "$_" }; $code = $LASTEXITCODE; $ErrorActionPreference = $old; $global:LASTEXITCODE = $code }
trap { Write-Host "FSR 4 ERROR: $($_.Exception.Message)"; Write-Host $_.InvocationInfo.PositionMessage; break }
# Los .bat de AMD no aguantan espacios en la ruta (p. ej. "E:\GTA VI"): el SDK se compila en
# una carpeta sin espacios.
if ($Work -match ' ') { $Work = Join-Path $env:LOCALAPPDATA 'TodoVice67\fsr4-sdk' }
$commit = '01446e6a74888bf349652fcf2cbf5f642d30c2bf'
$stamp = "todovice-fsr4-int8+mfg v3 $commit"
$stampFile = Join-Path $Out 'TODOVICE-FSR4.txt'

if ((Test-Path -LiteralPath (Join-Path $Out 'amd_fidelityfx_upscaler_dx12.dll')) -and
    (Test-Path -LiteralPath $stampFile) -and ((Get-Content -LiteralPath $stampFile -Raw).Trim() -eq $stamp)) {
    Write-Host "FSR 4 (INT8, todas las graficas): ya compilado en $Out"
    exit 0
}

# --- Source ---------------------------------------------------------------
$sdk = Join-Path $Work 'sdk'
# Las claves que el resto necesita: si falta alguna (descarga cortada), se clona de nuevo.
$clave = @('Kits\FidelityFX\upscalers\fsr4\include\gpu\fsr4\pre_common.hlsli',
           'Kits\FidelityFX\upscalers\fsr4\dx12\ml2code_runtime\operators\int8_NHWC\Fused\FasterNetBlock.hlsli',
           'Kits\FidelityFX\upscalers\dx12\amd_fidelityfx_upscaler_dx12_2022.sln',
           'Kits\FidelityFX\framegeneration\dx12\amd_fidelityfx_framegeneration_dx12_2022.sln',
           'Kits\FidelityFX\tools\ffx_sc\bin\FidelityFX_SC.exe')
function Test-Sdk { foreach ($f in $clave) { if (-not (Test-Path -LiteralPath (Join-Path $sdk $f))) { return $false } }; return $true }
for ($intento = 1; $intento -le 2; $intento++) {
    if (-not (Test-Path -LiteralPath (Join-Path $sdk '.git'))) {
        New-Item -ItemType Directory -Force -Path $Work | Out-Null
        # Sin --filter: todo en una descarga (la parcial pedia miles de archivos sueltos y se cortaba); solo la ultima version.
        Invoke-Git clone --depth 1 --no-checkout https://github.com/WinLinux1028/FidelityFX-SDK_WithFSR4 $sdk
        if ($LASTEXITCODE) { throw 'git clone del SDK de AMD fallo' }
        # Los archivos tal cual estan en GitHub (sin pasar a CRLF): asi el parche de frame generation entra.
        Invoke-Git -C $sdk config core.autocrlf false
        Invoke-Git -C $sdk sparse-checkout set Kits/FidelityFX
        if ($LASTEXITCODE) { throw 'git sparse-checkout fallo' }
    }
    Invoke-Git -C $sdk config core.autocrlf false
    Invoke-Git -C $sdk fetch --depth 1 origin $commit
    if ($LASTEXITCODE) { throw 'git fetch del SDK de AMD fallo' }
    Invoke-Git -C $sdk checkout -f $commit
    if ($LASTEXITCODE) { throw "git checkout $commit fallo" }
    Invoke-Git -C $sdk clean -fdx -q
    if (Test-Sdk) { break }
    Write-Host "FSR 4: faltan archivos del SDK de AMD; se descarga de nuevo (intento $intento)"
    Remove-Item -LiteralPath $sdk -Recurse -Force
}
if (-not (Test-Sdk)) { throw 'FSR 4: el SDK de AMD no se descargo completo' }

$fx = Join-Path $sdk 'Kits\FidelityFX'

# --- Patch: AMD frame generation x2/x3/x4 (the Demon's Souls port's multi frame generation) ---
$mfgPatch = Join-Path $PSScriptRoot 'fsr-mfg.patch'
Invoke-Git -C $sdk apply --ignore-whitespace --whitespace=nowarn $mfgPatch
if ($LASTEXITCODE) { throw 'parche de frame generation x4 (fsr-mfg.patch) no se pudo aplicar' }
$fsr4 = Join-Path $fx 'upscalers\fsr4'

# --- Patch: FSR 4 on every card that can run the INT8 model -----------------
$provider = Join-Path $fsr4 'dx12\ffx_provider_fsr4_dx12.cpp'
$src = [IO.File]::ReadAllText($provider)
$oldSupported = "    if (!device) return false;`n    return EnableAMDExtensions(device);"
$src = $src.Replace("`r`n", "`n")
if (-not $src.Contains($oldSupported)) { throw 'parche FSR 4: IsSupported no encontrado' }
$helper = @'
// TodoVice 67: the INT8 / DOT4 model runs on any device with Shader Model 6.6
// and native 16-bit shader operations (NVIDIA, Intel, older AMD).
#include <d3d12.h>
static bool TodoViceRunsInt8(void* pvDevice)
{
    ID3D12Device* device = reinterpret_cast<ID3D12Device*>(pvDevice);
    D3D12_FEATURE_DATA_SHADER_MODEL model = { D3D_SHADER_MODEL_6_6 };
    if (FAILED(device->CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, &model, sizeof(model))) ||
        model.HighestShaderModel < D3D_SHADER_MODEL_6_6)
        return false;
    D3D12_FEATURE_DATA_D3D12_OPTIONS4 options4 = {};
    if (FAILED(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, &options4, sizeof(options4))))
        return false;
    return options4.Native16BitShaderOpsSupported != FALSE;
}

'@
$src = $src.Replace('bool ffxProvider_FSR4::IsSupported(void* device) const', ($helper.Replace("`r`n", "`n") + 'bool ffxProvider_FSR4::IsSupported(void* device) const'))
$src = $src.Replace($oldSupported, "    if (!device) return false;`n    return EnableAMDExtensions(device) || TodoViceRunsInt8(device);")
$oldWmma = '        internal_context->supportsWmma &= std::getenv("MLSR-WMMA") != nullptr;'
if (-not $src.Contains($oldWmma)) { throw 'parche FSR 4: linea MLSR-WMMA no encontrada' }
$src = $src.Replace($oldWmma, '        // TodoVice 67: RDNA 4 keeps the FP8 (WMMA) model.')
[IO.File]::WriteAllText($provider, $src.Replace("`n", "`r`n"))

# --- INT8 shaders ------------------------------------------------------------
$sc = Join-Path $fx 'tools\ffx_sc\bin\FidelityFX_SC.exe'
$scOut = Join-Path $fsr4 'dx12\x64\Release\ffx_sc_output'
New-Item -ItemType Directory -Force -Path $scOut | Out-Null
$inc = @('-I', (Join-Path $fx 'api\internal\dx12'), '-I', (Join-Path $fsr4 'dx12'), '-I', (Join-Path $fsr4 'include\gpu\fsr4'))
$common = @('-print-arguments', '-deps=gcc', '-enable-16bit-types', '-HV', '2021', '-O3', '-T', 'cs_6_6', '-no-warnings', '-embed-arguments', '-reflection')
$model = @('-DNUM_MODEL_CHANNELS=7', '-DRFM_CHANNELS=4', '-DFILTER_CHANNELS=4', '-DRFM_ACTIVATION=RfmActivation_Sigmoid', '-DNETWORK_DATA_TYPE=float16_t', '-DCHANNEL_ORDER=1', '-DWMMA_ENABLED=0')
$presets = 'native', 'quality', 'balanced', 'performance', 'drs', 'ultraperf'
# Los includes junto a cada shader (el compilador de AMD no siempre toma las carpetas -I en esta maquina):
# pre/post_common y compania, y ml2code_runtime\..., copiados al lado de pre.hlsl / passes_*.hlsl.
foreach ($q in $presets) {
    $dir = Join-Path $fsr4 "internal\shaders\fsr4_model_v07_i8_$q"
    Copy-Item -Path (Join-Path $fsr4 'include\gpu\fsr4\*') -Destination $dir -Force
    Copy-Item -LiteralPath (Join-Path $fsr4 'dx12\ml2code_runtime') -Destination $dir -Recurse -Force
}
$jobs = @()
foreach ($q in $presets) {
    $dir = Join-Path $fsr4 "internal\shaders\fsr4_model_v07_i8_$q"
    $jobs += ,(@("-name=fsr4_model_v07_i8_${q}_0", "-output=$scOut", '-E', 'main') + $model +
        @('-DFFX_MLSR_DEPTH_INVERTED={0,1}', '-DFFX_MLSR_LOW_RES_MV={0,1}', '-DFFX_MLSR_AUTOEXPOSURE_ENABLED={0,1}',
          '-DFFX_MLSR_COLORSPACE={0,1,2,3}', '-DFFX_MLSR_JITTERED_MOTION_VECTORS={0,1}', '-DFFX_MLSR_RESOLUTION={0,1,2}') +
        $common + $inc + @((Join-Path $dir 'pre.hlsl')))
    $jobs += ,(@("-name=fsr4_model_v07_i8_${q}_13", "-output=$scOut", '-E', 'main') + $model +
        @('-DFFX_MLSR_COLORSPACE={0,1,2,3}', '-DFFX_MLSR_AUTOEXPOSURE_ENABLED={0,1}', '-DFFX_MLSR_RESOLUTION={0,1,2}', '-DFFX_DEBUG_VISUALIZE={0,1}') +
        $common + $inc + @((Join-Path $dir 'post.hlsl')))
    foreach ($res in 1080, 2160, 4320) {
        foreach ($pass in 1..12) {
            $jobs += ,(@("-name=fsr4_model_v07_i8_${q}_${res}_$pass", "-output=$scOut", "-DMLSR_PASS_$pass=1",
                '-E', "fsr4_model_v07_i8_pass$pass") + $common + $inc + @((Join-Path $dir "passes_$res.hlsl")))
        }
    }
}
$quote = { param($a) if ($a -match '[\s"\\:]') { '"' + $a.Replace('"', '\"') + '"' } else { $a } }
$width = [Math]::Min(12, [Math]::Max(2, [Environment]::ProcessorCount))
Write-Host "FSR 4: compilando $($jobs.Count) shaders INT8 con $width procesos a la vez..."
$running = @()
$failed = 0
$i = 0
foreach ($job in $jobs) {
    while ($running.Count -ge $width) {
        Start-Sleep -Milliseconds 200
        $still = @()
        foreach ($p in $running) { if ($p.HasExited) { if ($p.ExitCode -ne 0) { $failed++ } } else { $still += $p } }
        $running = $still
    }
    $i++
    $argLine = (@($job) | ForEach-Object { & $quote ([string]$_) }) -join ' '
    $log = Join-Path $Work "sc-$i.log"
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $env:ComSpec
    $psi.Arguments = '/d /c "' + '"' + $sc + '" ' + $argLine + ' > "' + $log + '" 2>&1"'
    # El compilador de AMD resuelve los includes respecto a la carpeta actual (fs::relative):
    # si esta en otra unidad (E:) y el SDK en C:, no encuentra nada. Se lanza desde la carpeta del shader.
    $psi.WorkingDirectory = Split-Path -Parent ([string]$job[-1])
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    $running += $proc
}
foreach ($p in $running) { $p.WaitForExit(); if ($p.ExitCode -ne 0) { $failed++ } }
if ($failed) {
    Get-ChildItem -LiteralPath $Work -Filter 'sc-*.log' | Where-Object { (Get-Content -LiteralPath $_.FullName -Raw) -match 'error' } | Select-Object -First 3 | ForEach-Object { Get-Content -LiteralPath $_.FullName -TotalCount 20 }
    throw "FSR 4: $failed shaders INT8 no compilaron"
}

# INT8 weights, as AMD's project writes the FP8 ones.
$bat = Join-Path $fsr4 'dx12\BuildFSR4Initializers.bat'
foreach ($q in $presets) {
    cmd /c "call `"$bat`" `"$(Join-Path $fsr4 'dx12')\`" `"x64\Release\`" `"fsr4_model_v07_i8_$q`"" | Out-Null
    if (-not (Test-Path -LiteralPath (Join-Path $scOut "fsr4_model_v07_i8_$q.cpp"))) { throw "FSR 4: pesos INT8 de $q no generados" }
}

# --- Library -----------------------------------------------------------------
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere)) { throw 'FSR 4: no se encuentra Visual Studio (vswhere.exe)' }
$msbuild = & $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1
if (-not $msbuild) { throw 'FSR 4: no se encuentra MSBuild de Visual Studio' }
$sln = Join-Path $fx 'upscalers\dx12\amd_fidelityfx_upscaler_dx12_2022.sln'
# pix3.h (WinPixEventRuntime, de vcpkg) solo se incluye: las funciones se cargan en marcha. Un pix3.h vacio basta.
$stub = Join-Path $Work 'stub'
New-Item -ItemType Directory -Force -Path $stub | Out-Null
Set-Content -LiteralPath (Join-Path $stub 'pix3.h') -Value '#pragma once'
$env:CL = "/DFSR4_ENABLE_DOT4=1 /I$stub"
& $msbuild $sln /m /nologo /v:minimal /p:Configuration=Release /p:Platform=x64 /p:VcpkgEnableManifest=false
$code = $LASTEXITCODE
Remove-Item Env:CL
if ($code) { throw "FSR 4: MSBuild fallo ($code)" }
$dll = Join-Path $fx 'upscalers\dx12\x64\Release\amd_fidelityfx_upscaler_dx12.dll'
if (-not (Test-Path -LiteralPath $dll)) { throw "FSR 4: no aparece $dll" }

$fgSln = Join-Path $fx 'framegeneration\dx12\amd_fidelityfx_framegeneration_dx12_2022.sln'
$env:CL = "/I$stub"
& $msbuild $fgSln /m /nologo /v:minimal /p:Configuration=Release /p:Platform=x64 /p:VcpkgEnableManifest=false
$code = $LASTEXITCODE
Remove-Item Env:CL
if ($code) { throw "Frame generation x4: MSBuild fallo ($code)" }
$fgDll = Join-Path $fx 'framegeneration\dx12\x64\Release\amd_fidelityfx_framegeneration_dx12.dll'
if (-not (Test-Path -LiteralPath $fgDll)) { throw "Frame generation x4: no aparece $fgDll" }

# El cargador firmado de AMD rechaza DLL que no firmo AMD ("upscaler versions none"):
# se compila el cargador abierto del SDK, que carga las nuestras.
$ldSln = Join-Path $fx 'api\dx12\amd_fidelityfx_loader_dx12_2022.sln'
& $msbuild $ldSln /m /nologo /v:minimal /p:Configuration=Release /p:Platform=x64 /p:VcpkgEnableManifest=false
if ($LASTEXITCODE) { throw "FSR 4: MSBuild del cargador fallo ($LASTEXITCODE)" }
$ldDll = Join-Path $fx 'api\dx12\x64\Release\amd_fidelityfx_loader_dx12.dll'
if (-not (Test-Path -LiteralPath $ldDll)) { throw "FSR 4: no aparece $ldDll" }

# --- Install -----------------------------------------------------------------
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Copy-Item -LiteralPath $dll -Destination $Out -Force
Copy-Item -LiteralPath $fgDll -Destination $Out -Force
Copy-Item -LiteralPath $ldDll -Destination $Out -Force
Set-Content -LiteralPath (Join-Path $Out 'TODOVICE-MFG.txt') -Value 'AMD frame generation x2/x3/x4 (TodoVice 67)'
$license = Join-Path $fx 'license.txt'
if (Test-Path -LiteralPath $license) { Copy-Item -LiteralPath $license -Destination (Join-Path $Out 'LICENSE-AMD.txt') -Force }
Set-Content -LiteralPath $stampFile -Value $stamp
Write-Host "FSR 4 (INT8, todas las graficas) y frame generation AMD x4: listo en $Out"
