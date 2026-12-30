<#
.SYNOPSIS
  Windows PowerShell 5.1 wrapper for examples/benchmark_hole_eval/run_eval.py.

.EXAMPLE
  .\examples\benchmark_hole_eval\run_eval.ps1 -ValidateSuite

.EXAMPLE
  .\examples\benchmark_hole_eval\run_eval.ps1 -Mode ab -Arms "rust-monolith,rust-micro,axiom-hole" -Engine ollama -Model qwen2.5-coder:7b -MaxSteps 3 -MaxTokensBudget 20000 -OutJson eval_ollama.json -OutMd eval_ollama.md
#>
[CmdletBinding()]
param(
    [string]$AxiomBin,
    [string]$RustcBin,
    [string]$TasksJson,
    [switch]$ValidateSuite,
    [int]$MaxMutants,
    [ValidateSet("ab")]
    [string]$Mode,
    [string]$Arms,
    [string]$Engine,
    [string]$Model,
    [string]$BaseUrl,
    [string]$ApiKeyEnv,
    [string]$Proxy,
    [double]$Temperature,
    [int]$MaxSteps = 3,
    [int]$MaxTokensBudget,
    [int]$TimeoutSecs = 90,
    [double]$PriceInputPer1M,
    [double]$PriceOutputPer1M,
    [string]$Suite,
    [string]$Task,
    [string]$OutJson,
    [string]$OutMd,
    [switch]$DryRunMock
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$runnerPy = Join-Path $scriptDir "run_eval.py"

if (-not (Test-Path $runnerPy)) {
    Write-Error "Runner script not found: $runnerPy"
    exit 1
}

$pyArgs = @($runnerPy)

if ($AxiomBin) { $pyArgs += @("--axiom-bin", $AxiomBin) }
if ($RustcBin) { $pyArgs += @("--rustc-bin", $RustcBin) }
if ($TasksJson) { $pyArgs += @("--tasks-json", $TasksJson) }
if ($ValidateSuite) { $pyArgs += "--validate-suite" }
if ($PSBoundParameters.ContainsKey("MaxMutants")) { $pyArgs += @("--max-mutants", "$MaxMutants") }
if ($Mode) { $pyArgs += @("--mode", $Mode) }
if ($Arms) { $pyArgs += @("--arms", $Arms) }
if ($Engine) { $pyArgs += @("--engine", $Engine) }
if ($Model) { $pyArgs += @("--model", $Model) }
if ($BaseUrl) { $pyArgs += @("--base-url", $BaseUrl) }
if ($ApiKeyEnv) { $pyArgs += @("--api-key-env", $ApiKeyEnv) }
if ($Proxy) { $pyArgs += @("--proxy", $Proxy) }
if ($PSBoundParameters.ContainsKey("Temperature")) { $pyArgs += @("--temperature", "$Temperature") }
if ($PSBoundParameters.ContainsKey("MaxSteps")) { $pyArgs += @("--max-steps", "$MaxSteps") }
if ($PSBoundParameters.ContainsKey("MaxTokensBudget")) { $pyArgs += @("--max-tokens-budget", "$MaxTokensBudget") }
if ($PSBoundParameters.ContainsKey("TimeoutSecs")) { $pyArgs += @("--timeout-secs", "$TimeoutSecs") }
if ($PSBoundParameters.ContainsKey("PriceInputPer1M")) { $pyArgs += @("--price-input-per-1m", "$PriceInputPer1M") }
if ($PSBoundParameters.ContainsKey("PriceOutputPer1M")) { $pyArgs += @("--price-output-per-1m", "$PriceOutputPer1M") }
if ($Suite) { $pyArgs += @("--suite", $Suite) }
if ($Task) { $pyArgs += @("--task", $Task) }
if ($OutJson) { $pyArgs += @("--out-json", $OutJson) }
if ($OutMd) { $pyArgs += @("--out-md", $OutMd) }
if ($DryRunMock) { $pyArgs += "--dry-run-mock" }

& python @pyArgs
exit $LASTEXITCODE
