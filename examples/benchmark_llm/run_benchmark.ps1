<#
.SYNOPSIS
  Windows PowerShell 5.1 wrapper for examples/benchmark_llm/run_benchmark.py.

.EXAMPLE
  .\examples\benchmark_llm\run_benchmark.ps1 -ValidateSuite

.EXAMPLE
  .\examples\benchmark_llm\run_benchmark.ps1 -Engine ollama -Model qwen2.5-coder:7b -MaxSteps 3 -OutJson bench_ollama.json -OutMd bench_ollama.md
#>
[CmdletBinding()]
param(
    [string]$AxiomBin,
    [switch]$ValidateSuite,
    [int]$MaxMutants,
    [string]$Engine,
    [string]$Model,
    [string]$BaseUrl,
    [string]$ApiKeyEnv,
    [double]$Temperature,
    [int]$MaxSteps = 3,
    [int]$TimeoutSecs = 60,
    [ValidateSet(1, 2, 3)]
    [int]$Tier,
    [string]$Task,
    [string]$OutJson,
    [string]$OutMd,
    [switch]$DryRunMock
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$runnerPy = Join-Path $scriptDir "run_benchmark.py"

if (-not (Test-Path $runnerPy)) {
    Write-Error "Runner script not found: $runnerPy"
    exit 1
}

$pyArgs = @($runnerPy)

if ($AxiomBin) { $pyArgs += @("--axiom-bin", $AxiomBin) }
if ($ValidateSuite) { $pyArgs += "--validate-suite" }
if ($PSBoundParameters.ContainsKey("MaxMutants")) { $pyArgs += @("--max-mutants", "$MaxMutants") }
if ($Engine) { $pyArgs += @("--engine", $Engine) }
if ($Model) { $pyArgs += @("--model", $Model) }
if ($BaseUrl) { $pyArgs += @("--base-url", $BaseUrl) }
if ($ApiKeyEnv) { $pyArgs += @("--api-key-env", $ApiKeyEnv) }
if ($PSBoundParameters.ContainsKey("Temperature")) { $pyArgs += @("--temperature", "$Temperature") }
if ($PSBoundParameters.ContainsKey("MaxSteps")) { $pyArgs += @("--max-steps", "$MaxSteps") }
if ($PSBoundParameters.ContainsKey("TimeoutSecs")) { $pyArgs += @("--timeout-secs", "$TimeoutSecs") }
if ($PSBoundParameters.ContainsKey("Tier")) { $pyArgs += @("--tier", "$Tier") }
if ($Task) { $pyArgs += @("--task", $Task) }
if ($OutJson) { $pyArgs += @("--out-json", $OutJson) }
if ($OutMd) { $pyArgs += @("--out-md", $OutMd) }
if ($DryRunMock) { $pyArgs += "--dry-run-mock" }

& python @pyArgs
exit $LASTEXITCODE
